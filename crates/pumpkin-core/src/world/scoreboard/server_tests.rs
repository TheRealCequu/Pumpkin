use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use pumpkin_data::{entity::EntityType, packet::CURRENT_MC_VERSION, translation};
use pumpkin_protocol::packet::MultiVersionJavaPacket;
use pumpkin_protocol::ser::NetworkReadExt;
use pumpkin_protocol::{ConnectionState, RawPacket, java::packet_decoder::TCPNetworkDecoder};
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_world::chunk::ChunkData;
use rustc_hash::FxHashSet;
use tokio::io::DuplexStream;
use uuid::Uuid;

use super::*;
use crate::command::CommandSender;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::data::VanillaData;
use crate::entity::{
    Entity, EntityBase, ai::test_support, passive::cow::CowEntity, player::CustomScoreboard,
};
use crate::net::java::JavaClient;
use crate::net::java::pending::PendingConnection;
use crate::net::{ClientPlatform, GameProfile, PacketRateLimiter, PlayerConfig};
use crate::server::Server;
use crate::world::chunker;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Ends a read of everything queued so far. No real packet has this id.
const MARKER: i32 = i32::MAX;

/// A server with an overworld and a nether.
async fn server(folder: &tempfile::TempDir) -> Result<Arc<Server>, Box<dyn std::error::Error>> {
    let basic = BasicConfiguration {
        default_level_name: folder.path().to_string_lossy().into_owned(),
        allow_end: false,
        ..Default::default()
    };
    let mut advanced = AdvancedConfiguration::default();
    advanced.networking.bedrock.online_mode = false;
    Ok(Server::new(
        basic,
        advanced,
        TelemetryConfig::default(),
        VanillaData::default(),
        Vec::new(),
    )
    .await?)
}

async fn shutdown(server: &Server) {
    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
}

fn scoreboard(world: &World) -> ScoreboardGuard<'_> {
    world.scoreboard.lock_ignore_poison()
}

/// Runs a command as the console from `world`, like `/execute in` does.
fn run(server: &Arc<Server>, world: &Arc<World>, input: &str) -> Result<i32, CommandSyntaxError> {
    let source = CommandSender::Console
        .into_source(server)
        .with_world(world.clone());
    server
        .command_dispatcher
        .load()
        .execute_input(input, &source)
}

fn objective(name: &str) -> ScoreboardObjective {
    ScoreboardObjective::new(
        name,
        TextComponent::text(name.to_string()),
        RenderType::Integer,
        None,
        "dummy",
    )
}

fn team(name: &str, players: &[&str]) -> Team {
    Team {
        name: name.to_string(),
        display_name: TextComponent::text(name.to_string()),
        options: 0,
        nametag_visibility: NameTagVisibility::Always,
        death_message_visibility: NameTagVisibility::Always,
        collision_rule: CollisionRule::Always,
        color: None,
        player_prefix: TextComponent::empty(),
        player_suffix: TextComponent::empty(),
        players: players.iter().map(ToString::to_string).collect(),
    }
}

/// A Java player `player<id>` that joined a world, and what its client receives.
struct Client {
    player: Arc<Player>,
    packets: TCPNetworkDecoder<DuplexStream>,
}

impl Client {
    fn join(server: &Arc<Server>, world: &Arc<World>, id: u8) -> Result<Self, String> {
        let client = Self::admit(server, world, id)?;
        server.initialize_scoreboard(&client.player);
        Ok(client)
    }

    fn admit(server: &Arc<Server>, world: &Arc<World>, id: u8) -> Result<Self, String> {
        let (transport, peer) = tokio::io::duplex(1 << 16);
        let (read, write) = tokio::io::split(transport);
        let pending = PendingConnection::from_transport(
            Box::new(read),
            Box::new(write),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            id.into(),
            PacketRateLimiter::new(false, 0.0, 0.0),
            Arc::downgrade(server),
        );
        let profile = GameProfile {
            id: Uuid::from_u128(id.into()),
            name: format!("player{id}"),
            properties: arc_swap::ArcSwap::default(),
            profile_actions: None,
        };
        let mut client =
            JavaClient::from_pending(pending, profile.clone(), PlayerConfig::default());
        client.connection_state.store(ConnectionState::Play);
        client.start_outgoing_packet_task();
        let player = Arc::new(Player::new(
            Arc::new(ClientPlatform::Java(client)),
            profile,
            PlayerConfig::default(),
            world,
            GameMode::Survival,
        ));
        // The login packet did that.
        let distances = (world.view_distances().0, world.simulation_distance());
        player.known_distances.store(Some(distances));
        if !server.admit_player(world, &player) {
            return Err("the server did not admit the player".to_string());
        }
        Ok(Self {
            player,
            packets: TCPNetworkDecoder::new(peer),
        })
    }

    /// The packets queued for the client since the last call.
    async fn received(&mut self) -> Result<Vec<RawPacket>, Box<dyn std::error::Error>> {
        let java = self.player.client.java().ok_or("a Java client")?;
        assert!(java.try_enqueue_raw_packet_direct(MARKER, &[]));
        java.flush_channel();
        let mut packets = Vec::new();
        loop {
            let next = self.packets.get_raw_packet();
            let packet = tokio::time::timeout(Duration::from_secs(10), next).await??;
            if packet.id == MARKER {
                return Ok(packets);
            }
            packets.push(packet);
        }
    }

    /// The teams the client was told about since the last call: the name and the method.
    async fn team_changes(&mut self) -> Result<Vec<(String, u8)>, Box<dyn std::error::Error>> {
        let mut changes = Vec::new();
        for packet in self.received().await? {
            if packet.id == CSetPlayerTeam::to_id(CURRENT_MC_VERSION) {
                let mut payload = &packet.payload[..];
                changes.push((payload.get_str()?.into(), payload.get_u8()?));
            }
        }
        Ok(changes)
    }
}

/// The objectives and teams a vanilla client holds, from the packets it got. A second
/// objective of a name makes the client throw and disconnect, and it drops a change to an
/// objective or a team it does not know.
#[derive(Default)]
struct ClientScoreboard {
    objectives: FxHashSet<String>,
    teams: FxHashSet<String>,
}

impl ClientScoreboard {
    fn apply(&mut self, packets: &[RawPacket]) -> TestResult {
        const ADD_OBJECTIVE: u8 = Mode::Add as u8;
        const REMOVE_OBJECTIVE: u8 = Mode::Remove as u8;
        const CREATE_TEAM: u8 = TeamMethod::Create as u8;
        const REMOVE_TEAM: u8 = TeamMethod::Remove as u8;
        for packet in packets {
            let mut payload = &packet.payload[..];
            let conflict = if packet.id == CUpdateObjectives::to_id(CURRENT_MC_VERSION) {
                let name = payload.get_str()?.into_string();
                match payload.get_u8()? {
                    ADD_OBJECTIVE => !self.objectives.insert(name.clone()),
                    REMOVE_OBJECTIVE => !self.objectives.remove(&name),
                    _ => !self.objectives.contains(&name),
                }
                .then(|| format!("objective {name}"))
            } else if packet.id == CSetPlayerTeam::to_id(CURRENT_MC_VERSION) {
                let name = payload.get_str()?.into_string();
                match payload.get_u8()? {
                    CREATE_TEAM => !self.teams.insert(name.clone()),
                    REMOVE_TEAM => !self.teams.remove(&name),
                    _ => !self.teams.contains(&name),
                }
                .then(|| format!("team {name}"))
            } else if packet.id == CUpdateScore::to_id(CURRENT_MC_VERSION) {
                payload.get_str()?;
                let name = payload.get_str()?.into_string();
                (!self.objectives.contains(&name)).then(|| format!("score of objective {name}"))
            } else {
                None
            };
            if let Some(conflict) = conflict {
                return Err(format!("the client does not fit a packet for {conflict}").into());
            }
        }
        Ok(())
    }
}

#[tokio::test]
async fn scoreboard_snapshot_precedes_live_updates_during_login() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let mut client = Client::admit(&server, overworld, 1)?;

    scoreboard(nether).add_team(nether, team("red", &[]));
    assert!(client.team_changes().await?.is_empty());

    server.initialize_scoreboard(&client.player);
    scoreboard(nether).add_player_to_team(nether, "red", "player1".to_string());
    assert_eq!(
        client.team_changes().await?,
        [
            ("red".to_string(), TeamMethod::Create as u8),
            ("red".to_string(), TeamMethod::AddPlayers as u8),
        ]
    );
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_team_made_in_the_overworld_holds_its_player_in_the_nether() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let traveller = Client::join(&server, overworld, 1)?;
    let mut watcher = Client::join(&server, nether, 2)?;
    watcher.team_changes().await?;

    for input in [
        "team add red",
        "team modify red color red",
        "team join red player1",
    ] {
        run(&server, overworld, input).map_err(|error| error.message.get_text())?;
    }
    // A player in the nether learns the team too, so it shows player1 in red.
    let red = |method: TeamMethod| ("red".to_string(), method as u8);
    assert_eq!(
        watcher.team_changes().await?,
        [
            red(TeamMethod::Create),
            red(TeamMethod::Update),
            red(TeamMethod::AddPlayers),
        ]
    );

    travel_to_nether(&traveller.player, nether).await;
    let team = traveller
        .player
        .get_team()
        .ok_or("player1 has no team in the nether")?;
    assert_eq!(
        (team.name.as_str(), team.color),
        ("red", Some(NamedColor::Red))
    );
    shutdown(&server).await;
    Ok(())
}

async fn travel_to_nether(player: &Arc<Player>, nether: &Arc<World>) {
    let position = Vector3::new(0.5, 100.0, 0.5);
    let chunk = BlockPos::floored_v(position).chunk_position();
    nether
        .level
        .loaded_chunks
        .insert(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
    player
        .teleport_world(nether.clone(), position, None, None)
        .await;
    assert!(Arc::ptr_eq(&player.world(), nether));
}

#[tokio::test]
async fn a_slow_world_change_does_not_undo_a_later_teleport() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let player = Client::join(&server, overworld, 1)?.player;
    let position = Vector3::new(0.5, 100.0, 0.5);
    let chunk = BlockPos::floored_v(position).chunk_position();
    nether
        .level
        .loaded_chunks
        .insert(chunk, ChunkData::empty_sync(chunk.x, chunk.y));

    let waits_for_its_chunk = player.teleport_world(nether.clone(), position, None, None);
    player.request_teleport(position, 0.0, 0.0);
    assert!(!waits_for_its_chunk.await);
    assert!(Arc::ptr_eq(&player.world(), overworld));

    travel_to_nether(&player, nether).await;
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_player_who_leaves_does_not_wait_for_another_world() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let player = Client::join(&server, overworld, 1)?.player;
    // Nothing loads the destination chunk any more.
    nether.level.shutdown().await;

    let change = player.teleport_world(nether.clone(), Vector3::new(0.5, 100.0, 0.5), None, None);
    player.client.java().ok_or("a Java player")?.close();
    assert!(!tokio::time::timeout(Duration::from_secs(5), change).await?);
    overworld.level.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn nobody_waits_for_a_save_of_the_world_they_leave() -> TestResult {
    const LIMIT: Duration = Duration::from_secs(5);

    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let client = Client::join(&server, overworld, 1)?;
    let player = &client.player;
    let watches = |world: &World| {
        let chunk = player.living_entity.entity.chunk_pos.load();
        world.level.is_chunk_watched(&chunk)
    };

    chunker::update_position(player);
    assert!(watches(overworld));
    let saving = overworld.dimension_data_save_lock.lock().await;
    tokio::time::timeout(LIMIT, travel_to_nether(player, nether)).await?;
    drop(saving);
    assert!(watches(nether));

    let saving = nether.dimension_data_save_lock.lock().await;
    tokio::time::timeout(LIMIT, player.remove()).await?;
    drop(saving);
    // A region was still handling a move of the player.
    chunker::update_position(player);
    shutdown(&server).await;
    assert!(!watches(overworld) && !watches(nether));
    Ok(())
}

#[tokio::test]
async fn packets_after_a_change_of_world_fit_what_the_client_holds() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let mut traveller = Client::join(&server, overworld, 1)?;
    scoreboard(overworld).add_objective(overworld, objective("kills"));
    scoreboard(overworld).add_team(overworld, team("red", &["player1"]));
    scoreboard(nether).add_team(nether, team("blue", &[]));
    let mut client = ClientScoreboard::default();
    client.apply(&traveller.received().await?)?;

    travel_to_nether(&traveller.player, nether).await;
    // As in vanilla, a change of world sends no scoreboard packet.
    let ids = [
        CUpdateObjectives::to_id(CURRENT_MC_VERSION),
        CDisplayObjective::to_id(CURRENT_MC_VERSION),
        CUpdateScore::to_id(CURRENT_MC_VERSION),
        CResetScore::to_id(CURRENT_MC_VERSION),
        CSetPlayerTeam::to_id(CURRENT_MC_VERSION),
    ];
    let on_change = traveller.received().await?;
    assert!(!on_change.iter().any(|packet| ids.contains(&packet.id)));

    scoreboard(nether).add_objective(nether, objective("kills"));
    scoreboard(nether).add_player_to_team(nether, "blue", "player1".to_string());
    scoreboard(nether).set_score_value(nether, "player1", "kills", 3);
    client.apply(&traveller.received().await?)?;
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_player_between_two_worlds_gets_the_scoreboard_packets() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let mut traveller = Client::join(&server, overworld, 1)?;
    // A change of world takes the player out of the old world's list first. A respawn in
    // another dimension unloads the old chunks before the new world's list has the player.
    let player = &traveller.player;
    overworld
        .remove_player(player, false)
        .await
        .ok_or("player1 is not in the overworld")?;
    scoreboard(nether).add_team(nether, team("red", &[]));
    let created = ("red".to_string(), TeamMethod::Create as u8);
    assert_eq!(traveller.team_changes().await?, [created]);
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn scoreboard_displays_a_staged_java_slot_after_the_objective_exists() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [world, ..] = &worlds[..] else {
        return Err("an overworld".into());
    };
    let mut client = Client::admit(&server, world, 1)?;
    if let Some(CustomScoreboard::Java(board)) =
        client.player.lock_or_create_java_scoreboard().as_mut()
    {
        board.set_display_objective(
            client.player.as_ref(),
            ScoreboardDisplaySlot::Sidebar,
            Some("kills"),
        );
    }
    server.initialize_scoreboard(&client.player);
    assert!(client.received().await?.is_empty());

    if let Some(CustomScoreboard::Java(board)) =
        client.player.lock_or_create_java_scoreboard().as_mut()
    {
        board.add_objective(client.player.as_ref(), objective("kills"));
    }
    let packets = client.received().await?;
    let [objective, display] = packets.as_slice() else {
        return Err("expected objective creation followed by the sidebar assignment".into());
    };
    assert_eq!(objective.id, CUpdateObjectives::to_id(CURRENT_MC_VERSION));
    assert_eq!(display.id, CDisplayObjective::to_id(CURRENT_MC_VERSION));
    let mut payload = display.payload.as_ref();
    assert_eq!(
        payload.get_var_int()?.0,
        ScoreboardDisplaySlot::Sidebar as i32
    );
    assert_eq!(payload.get_str()?.as_ref(), "kills");
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_plugin_scoreboard_is_isolated_from_shared_updates() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, ..] = &worlds[..] else {
        return Err("an overworld".into());
    };
    let mut private = Client::join(&server, overworld, 1)?;
    let mut shared = Client::join(&server, overworld, 2)?;
    run(&server, overworld, "scoreboard objectives add deaths dummy")
        .map_err(|error| error.message.get_text())?;
    let mut private_state = ClientScoreboard::default();
    private_state.apply(&private.received().await?)?;
    assert!(private_state.objectives.contains("deaths"));

    match private.player.lock_or_create_java_scoreboard().as_mut() {
        Some(CustomScoreboard::Java(board)) => {
            board.add_objective(private.player.as_ref(), objective("kills"));
            board.add_team(private.player.as_ref(), team("red", &[]));
        }
        _ => return Err("a plugin Java scoreboard".into()),
    }
    private_state.apply(&private.received().await?)?;
    assert!(!private_state.objectives.contains("deaths"));
    assert!(private_state.objectives.contains("kills"));
    assert!(private_state.teams.contains("red"));

    for input in [
        "execute in minecraft:the_nether run scoreboard objectives add kills dummy",
        "execute in minecraft:the_nether run scoreboard players set Steve kills 5",
        "execute in minecraft:the_nether run team add red",
    ] {
        run(&server, overworld, input).map_err(|error| error.message.get_text())?;
    }

    let packets = private.received().await?;
    private_state.apply(&packets)?;
    assert!(
        !packets
            .iter()
            .any(|packet| packet.id == CUpdateScore::to_id(CURRENT_MC_VERSION))
    );
    let mut shared_state = ClientScoreboard::default();
    shared_state.apply(&shared.received().await?)?;
    assert!(shared_state.objectives.contains("kills"));
    assert!(shared_state.teams.contains("red"));

    private.player.reset_scoreboard();
    private_state.apply(&private.received().await?)?;
    assert_eq!(private_state.objectives, shared_state.objectives);
    assert_eq!(private_state.teams, shared_state.teams);

    run(&server, overworld, "scoreboard objectives remove kills")
        .map_err(|error| error.message.get_text())?;
    private_state.apply(&private.received().await?)?;
    assert!(!private_state.objectives.contains("kills"));
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn an_objective_of_another_world_cannot_be_added_again() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let worlds = server.worlds.load();
    let [overworld, nether] = &worlds[..] else {
        return Err("an overworld and a nether".into());
    };
    let add = "scoreboard objectives add kills dummy";
    run(&server, overworld, add).map_err(|error| error.message.get_text())?;
    let Err(error) = run(&server, nether, add) else {
        return Err("the nether added a second objective kills".into());
    };
    assert_eq!(
        serde_json::to_value(error.message)?["translate"],
        translation::java::COMMANDS_SCOREBOARD_OBJECTIVES_ADD_DUPLICATE
    );
    shutdown(&server).await;
    Ok(())
}

/// The mobs of all regions ask, also while one region tells every player about a change.
#[tokio::test]
async fn entities_get_their_team_while_the_scoreboard_is_locked() -> TestResult {
    let folder = tempfile::tempdir()?;
    let world = test_support::world(&folder);
    let [member, stranger] = [(); 2].map(|()| {
        CowEntity::new(Entity::new(
            world.clone(),
            Vector3::default(),
            &EntityType::COW,
        ))
    });
    scoreboard(&world).add_team(&NoTarget, team("herd", &[&member.get_scoreboard_name()]));

    let locked = scoreboard(&world);
    let (sender, receiver) = std::sync::mpsc::channel();
    let region =
        std::thread::spawn(move || sender.send([member, stranger].map(|cow| cow.get_team_name())));
    let teams = receiver.recv_timeout(Duration::from_secs(10));
    drop(locked);
    region.join().map_err(|_| "the region panicked")??;
    assert_eq!(teams?, [Some("herd".to_string()), None]);
    world.level.shutdown().await;
    Ok(())
}

#[test]
fn every_change_of_a_team_reaches_its_members() {
    let shared = SharedScoreboard::default();
    let board = || shared.lock_ignore_poison();
    let team_of_alex = || {
        shared
            .player_team("alex")
            .map(|team| (team.name.clone(), team.color))
    };
    let red = |color| Some(("red".to_string(), color));

    board().add_team(&NoTarget, team("red", &["alex"]));
    assert_eq!(team_of_alex(), red(None));
    let mut recolored = team("red", &["alex"]);
    recolored.color = Some(NamedColor::Red);
    board().update_team(&NoTarget, recolored);
    assert_eq!(team_of_alex(), red(Some(NamedColor::Red)));
    board().remove_player_from_team(&NoTarget, "red", "alex");
    assert_eq!(team_of_alex(), None);
    board().add_player_to_team(&NoTarget, "red", "alex".to_string());
    assert_eq!(team_of_alex(), red(Some(NamedColor::Red)));
    board().clear_team_players(&NoTarget, "red");
    assert_eq!(team_of_alex(), None);
    board().add_player_to_team(&NoTarget, "red", "alex".to_string());
    board().remove_team(&NoTarget, "red");
    assert_eq!(team_of_alex(), None);
}

#[tokio::test]
async fn a_team_has_no_color_until_it_gets_one() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let world = server.worlds.load().first().cloned().ok_or("no world")?;
    let go = |command| run(&server, &world, command);
    let team = || scoreboard(&world).get_teams().get("red").cloned();
    go("team add red").map_err(|_| "add")?;
    assert!(go("team modify red color reset").is_err());
    go("team modify red color white").map_err(|_| "color")?;
    assert_eq!(team().ok_or("no team")?.color, Some(NamedColor::White));
    go("team modify red color reset").map_err(|_| "reset")?;
    assert_eq!(team().ok_or("no team")?.color, None);
    let hide = "team modify red deathMessageVisibility hideForOwnTeam";
    go(hide).map_err(|_| "hide")?;
    assert!(go(hide).is_err());
    let rule = team().ok_or("no team")?.death_message_visibility;
    assert_eq!(rule, NameTagVisibility::HideForOwnTeam);
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_team_hides_its_death_messages() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let world = server.worlds.load().first().cloned().ok_or("no world")?;
    for (id, rule, mate_sees, other_sees) in [
        (1, NameTagVisibility::Always, 1, 1),
        (2, NameTagVisibility::Never, 0, 0),
        (3, NameTagVisibility::HideForOtherTeams, 1, 0),
        (4, NameTagVisibility::HideForOwnTeam, 0, 1),
    ] {
        let victim = Client::join(&server, &world, id)?;
        let mut mate = Client::join(&server, &world, id + 10)?;
        let mut other = Client::join(&server, &world, id + 20)?;
        let names = [&victim, &mate].map(|client| client.player.gameprofile.name.as_str());
        let mut team = team(rule.to_str(), &names);
        team.death_message_visibility = rule;
        scoreboard(&world).add_team(&*world, team);
        for client in [&mut mate, &mut other] {
            client.received().await?;
        }
        let player = &victim.player;
        let cause = pumpkin_data::damage::DamageType::GENERIC;
        player.living_entity.on_death(cause, None, None);
        let message =
            pumpkin_protocol::java::client::play::CSystemChatMessage::to_id(CURRENT_MC_VERSION);
        let mut seen = [0, 0];
        for (client, seen) in [&mut mate, &mut other].into_iter().zip(&mut seen) {
            let packets = client.received().await?;
            *seen = packets.iter().filter(|packet| packet.id == message).count();
        }
        assert_eq!(seen, [mate_sees, other_sees], "{rule:?}");
    }
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_player_is_hurt_outside_of_the_border() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let world = server.worlds.load().first().cloned().ok_or("no world")?;
    world
        .worldborder
        .lock()
        .map_err(|_| "border")?
        .set_diameter(&world, 20.0, None);
    // The border is at 10, and 5 more blocks are without damage.
    for (id, x, lost) in [
        (1, 9.0, 0.0),
        (2, 14.0, 0.0),
        (3, 16.0, 1.0),
        (4, 25.0, 2.0),
    ] {
        let client = Client::join(&server, &world, id)?;
        client.player.set_client_loaded(true);
        let living = &client.player.living_entity;
        living.entity.set_pos(Vector3::new(x, 100.0, 0.0));
        let before = living.health.load();
        living.hurt_outside_border(&*client.player);
        assert_eq!(before - living.health.load(), lost, "at {x}");
    }
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn a_kill_counts_for_the_objectives_with_its_criteria() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let world = server.worlds.load().first().cloned().ok_or("no world")?;
    let killer = Client::join(&server, &world, 1)?.player;
    let victim = Client::join(&server, &world, 2)?.player;
    let names = [&killer, &victim].map(|player| player.gameprofile.name.as_str());
    let all = [
        ("deathCount", [None, Some(1)]),
        ("playerKillCount", [Some(1), None]),
        ("totalKillCount", [Some(1), None]),
        ("teamkill.blue", [Some(1), None]),
        ("teamkill.red", [None, None]),
        ("killedByTeam.red", [None, Some(1)]),
        ("minecraft.killed_by:minecraft.player", [None, Some(1)]),
        ("minecraft.custom:minecraft.player_kills", [Some(1), None]),
    ];
    {
        let mut board = scoreboard(&world);
        for (name, color) in names.iter().zip([NamedColor::Red, NamedColor::Blue]) {
            let mut team = team(color.name(), &[*name]);
            team.color = Some(color);
            board.add_team(&*world, team);
        }
        for (criterion, _) in all {
            let title = TextComponent::text(criterion);
            let render_type = default_render_type(criterion).ok_or(criterion)?;
            let objective =
                ScoreboardObjective::new(criterion, title, render_type, None, criterion);
            board.add_objective(&*world, objective);
        }
    }

    victim.living_entity.update_death_stats(
        &*victim,
        Some(&*killer),
        pumpkin_data::damage::DamageType::PLAYER_ATTACK,
        Some(&*killer),
    );

    let board = scoreboard(&world);
    for (criterion, scores) in all {
        let found = names.map(|name| board.get_score_value(name, criterion));
        assert_eq!(found, scores, "{criterion}");
    }
    drop(board);
    assert!(default_render_type("minecraft.mined:minecraft.diamond_sword").is_none());
    shutdown(&server).await;
    Ok(())
}

#[tokio::test]
async fn clients_get_the_scores_of_displayed_objectives_only() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server(&folder).await?;
    let world = server.worlds.load().first().cloned().ok_or("no world")?;
    let mut client = Client::join(&server, &world, 1)?;
    scoreboard(&world).add_objective(&*world, objective("kills"));
    client.received().await?;
    let [score, display, update] = [
        CUpdateScore::to_id(CURRENT_MC_VERSION),
        CDisplayObjective::to_id(CURRENT_MC_VERSION),
        CUpdateObjectives::to_id(CURRENT_MC_VERSION),
    ];
    let slot = ScoreboardDisplaySlot::Sidebar;
    for (step, expected) in [
        vec![],
        vec![display, score],
        vec![score],
        vec![display, update, update],
        vec![],
    ]
    .into_iter()
    .enumerate()
    {
        {
            let mut board = scoreboard(&world);
            match step {
                1 => board.set_display_objective(&*world, slot, Some("kills")),
                3 => board.set_display_objective(&*world, slot, None),
                _ => board.set_score_value(&*world, "player1", "kills", step as i32),
            }
        }
        let received: Vec<i32> = client.received().await?.iter().map(|p| p.id).collect();
        assert_eq!(received, expected, "step {step}");
    }
    shutdown(&server).await;
    Ok(())
}
