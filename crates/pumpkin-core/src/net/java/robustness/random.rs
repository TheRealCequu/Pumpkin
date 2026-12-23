//! Random input for everything that a player in the world can send.

use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

use pumpkin_data::{
    Block, BlockStateId, dimension::Dimension, entity::EntityType, item::Item,
    item_stack::ItemStack, packet::CURRENT_MC_VERSION,
};
use pumpkin_inventory::Inventory;
use pumpkin_protocol::{
    RawPacket, codec::var_int::VarInt, java::server::play::*, packet::MultiVersionJavaPacket,
    ser::NetworkWriteExt,
};
use pumpkin_util::{
    GameMode, PermissionLvl,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use uuid::Uuid;

use super::{TestResult, take_panics, watch_panics};
use crate::{
    command::node::{
        attached::NodeId,
        tree::{ROOT_NODE_ID, Tree},
    },
    entity::{EntityBase, ai::test_support, player::Player, r#type::from_type},
    server::Server,
    world::World,
};

/// What a play packet holds, one letter per field, see [`Input::field`].
fn play_packets() -> Vec<(i32, &'static str)> {
    macro_rules! packets {
        ($($packet:ident $fields:literal,)*) => {
            vec![$(($packet::to_id(CURRENT_MC_VERSION), $fields),)*]
        };
    }
    packets![
        SAttack "e", SBlockEntityTagQuery "vP", SBundleItemSelected "vv", SChangeDifficulty "v",
        SChangeGameMode "b", SChatAck "v", SChatCommand "S", SChatCommandSigned "Sll0vbbbb",
        SCookieResponse "SR", SConfigurationAcknowledged "", SCustomClickAction "SR", SChatMessage "Sll0vbbbb",
        SChunkBatch "f", SClickSlot "Ivhbvv00", SClickSlot "Ivhbvvhxx", SClientCommand "v",
        SClientInformationPlay "SbvBbvBBv", SClientTickEnd "", SCommandSuggestion "vS",
        SConfirmTeleport "vdddff", SContainerButtonClick "Iv", SContainerSlotStateChanged "vIB",
        SCustomPayload "SR", SDebugSampleSubscription "v", SDebugSubscriptionRequest "v",
        SEditBook "vvSSBS", SEntityTagQuery "ve", SInteract "evRB", SJigsawGenerate "PvB",
        SLockDifficulty "B", SMoveVehicle "dddffB", SPaddleBoat "BB", SPickItemFromBlock "PB",
        SPickItemFromEntity "eB", SPlaceRecipe "IvB", SPlayPingRequest "l", SPlayPong "R",
        SPlayResourcePack "Uv", SPlayerAbilities "b", SPlayerAction "vPbv",
        SPlayerCommand "evv", SPlayerInput "b", SPlayerLoaded "", SPlayerPosition "dddb",
        SPlayerPositionRotation "dddffb", SPlayerRotation "ffb", SPlayerSession "UlRR",
        SRecipeBookChangeSettings "vBB", SRecipeBookSeenRecipe "v", SRenameItem "S",
        SSeenAdvancement "vS", SSelectTrade "v", SSetBeacon "OvOv", SSetCommandBlock "PSvb",
        SSetCommandMinecart "eSB", SSetCreativeSlot "hK", SSetGameRule "vvS", SSetHeldItem "h",
        SSetJigsawBlock "PSSSSSvv", SSetPlayerGround "b", SSetStructureBlock "PvvSbbbbbbvvSfLb",
        SSetTestBlock "PvS", SSpectateEntity "e", SSwingArm "", STeleportToEntity "U",
        STestInstanceBlockAction "PvR", SUpdateSign "PSSSSv", SUseItem "vvff",
        SUseItemOn "vPvfffBBv", SUseItemOn "vPvfffBBv", SUseItemOn "vPvfffBBv", SCloseContainer "I",
    ]
}

/// Random input, mostly close enough to the real thing to get past the decoder.
struct Input {
    random: StdRng,
    container: u8,
    entities: Vec<i32>,
}

impl Input {
    const TEXTS: [&'static str; 10] = [
        "",
        "a",
        "ä",
        "§k\u{1F600}",
        "minecraft:stone",
        "@e[limit=1]",
        "\0\n\r",
        "../../../etc",
        "{\"text\":\"\u{10FFFF}\"}",
        "-9223372036854775808",
    ];

    fn chance(&mut self, percent: u32) -> bool {
        self.random.random_range(0..100) < percent
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.random.random_range(0..from.len())]
    }

    fn int(&mut self) -> i32 {
        if self.chance(85) {
            self.random.random_range(-1..12)
        } else if self.chance(50) {
            self.random.random_range(-300..3000)
        } else {
            self.pick(&[
                i32::MIN,
                i32::MAX,
                -2,
                127,
                128,
                255,
                256,
                32767,
                65535,
                1 << 24,
            ])
        }
    }

    fn number(&mut self) -> f64 {
        const ODD: [f64; 14] = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -0.0,
            3.0e7,
            -3.0e7,
            2_147_483_648.0,
            -2_147_483_649.0,
            1.0e19,
            319.99,
            -64.01,
        ];
        if self.chance(90) {
            self.random.random_range(-6.0..6.0)
        } else {
            self.pick(&ODD)
        }
    }

    fn text(&mut self) -> String {
        let mut text = String::new();
        for _ in 0..self.random.random_range(0..4) {
            text.push_str(self.pick(&Self::TEXTS));
        }
        if self.chance(2) {
            text = "ä".repeat(self.random.random_range(1..20_000));
        }
        text
    }

    fn position(&mut self) -> i64 {
        let (x, y, z) = if self.chance(93) {
            (
                self.random.random_range(-6..7),
                self.random.random_range(62..68),
                self.random.random_range(-6..7),
            )
        } else {
            (
                self.pick(&[0, 30_000_000, -30_000_000, 33_554_431, -33_554_432]),
                self.pick(&[-2048, -65, -64, 319, 320, 2047]),
                self.pick(&[0, 30_000_000, -30_000_000, 33_554_431, -33_554_432]),
            )
        };
        ((x & 0x3FF_FFFF) << 38) | ((z & 0x3FF_FFFF) << 12) | (y & 0xFFF)
    }

    fn var_int(out: &mut Vec<u8>, value: i32) {
        out.write_var_int(&VarInt(value)).unwrap();
    }

    /// The untrusted item of the creative inventory, with components a client made up.
    fn item(&mut self, out: &mut Vec<u8>) {
        let count = self.pick(&[0, 1, 1, 1, 64, 99, 127, 255, -1]);
        Self::var_int(out, count);
        if count == 0 {
            return;
        }
        let item = self.random.random_range(0..1600);
        Self::var_int(out, item);
        let components = self.random.random_range(0..3);
        Self::var_int(out, components);
        let removed = self.random.random_range(0..2);
        Self::var_int(out, removed);
        for _ in 0..components {
            let component = self.random.random_range(0..115);
            Self::var_int(out, component);
            let mut data = Vec::new();
            for _ in 0..self.random.random_range(0..4) {
                let field = self.pick(b"vvBbfSOR");
                self.field(char::from(field), &mut data);
            }
            Self::var_int(out, data.len() as i32);
            out.extend_from_slice(&data);
        }
        for _ in 0..removed {
            let component = self.random.random_range(0..115);
            Self::var_int(out, component);
        }
    }

    fn field(&mut self, field: char, out: &mut Vec<u8>) {
        match field {
            'v' => {
                let value = self.int();
                Self::var_int(out, value);
            }
            'e' => {
                let value = if self.chance(80) && !self.entities.is_empty() {
                    let entities = std::mem::take(&mut self.entities);
                    let entity = self.pick(&entities);
                    self.entities = entities;
                    entity
                } else {
                    self.int()
                };
                Self::var_int(out, value);
            }
            'I' => {
                let value = if self.chance(80) {
                    i32::from(self.container)
                } else {
                    self.int()
                };
                Self::var_int(out, value);
            }
            'B' | '0' | 'O' => out.push(u8::from(field != '0' && self.chance(50))),
            'b' => {
                let value = if self.chance(70) {
                    self.int() as u8
                } else {
                    self.random.random()
                };
                out.push(value);
            }
            'h' => {
                let value = if self.chance(80) {
                    self.random.random_range(-1..64)
                } else {
                    self.pick(&[i16::MIN, i16::MAX, -999, -2, 127, 128, 255])
                };
                out.extend_from_slice(&value.to_be_bytes());
            }
            'f' => out.extend_from_slice(&(self.number() as f32).to_be_bytes()),
            'd' => {
                let mut value = self.number();
                if self.chance(30) {
                    value += 64.0;
                }
                out.extend_from_slice(&value.to_be_bytes());
            }
            'l' => {
                let value = self.pick(&[0, 1, -1, i64::MIN, i64::MAX]);
                out.extend_from_slice(&value.to_be_bytes());
            }
            'L' => out.push(self.random.random_range(0..128)),
            'P' => out.extend_from_slice(&self.position().to_be_bytes()),
            'U' => out.extend_from_slice(&self.random.random::<[u8; 16]>()),
            'S' => {
                let text = self.text();
                let length = if self.chance(97) {
                    text.len() as i32
                } else {
                    self.int()
                };
                Self::var_int(out, length);
                out.extend_from_slice(text.as_bytes());
            }
            'K' => self.item(out),
            // The hash of a clicked item.
            'x' => {
                let some = self.chance(50);
                out.push(u8::from(some));
                if some {
                    for _ in 0..2 {
                        let value = self.int();
                        Self::var_int(out, value);
                    }
                    out.extend_from_slice(&[0, 0]);
                }
            }
            _ => {
                for _ in 0..self.random.random_range(0..24) {
                    out.push(self.random.random());
                }
            }
        }
    }

    fn packet(&mut self, packets: &[(i32, &'static str)]) -> RawPacket {
        let (id, fields) = self.pick(packets);
        let mut payload = Vec::new();
        let garbage = self.chance(4);
        for field in if garbage { "RRR" } else { fields }.chars() {
            self.field(field, &mut payload);
        }
        if self.chance(4) && !payload.is_empty() {
            let end = self.random.random_range(0..payload.len());
            payload.truncate(end);
        }
        if self.chance(4) && !payload.is_empty() {
            let at = self.random.random_range(0..payload.len());
            payload[at] = self.random.random();
        }
        RawPacket {
            id,
            payload: payload.into(),
        }
    }
}

/// Seconds of a random test. More with `ROBUSTNESS_SECONDS`, from another `ROBUSTNESS_SEED`.
fn random_input() -> (Duration, Input) {
    let number = |name| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
    };
    let input = Input {
        random: StdRng::seed_from_u64(number("ROBUSTNESS_SEED").unwrap_or(26)),
        container: 0,
        entities: Vec::new(),
    };
    (
        Duration::from_secs(number("ROBUSTNESS_SECONDS").unwrap_or(4)),
        input,
    )
}

/// A room of everything that has a screen or reacts to a click.
fn furnish(world: &Arc<World>, input: &mut Input) {
    for x in -1..=1 {
        for z in -1..=1 {
            let chunk = Vector2::new(x, z);
            if !world.level.loaded_chunks.contains_key(&chunk) {
                world
                    .level
                    .loaded_chunks
                    .insert(chunk, ChunkData::empty_sync(x, z));
            }
        }
    }
    for x in -6..=6 {
        for z in -6..=6 {
            let floor = BlockPos::new(x, 63, z);
            world.set_block_state(&floor, Block::STONE.default_state.id, BlockFlags::empty());
            for y in 64..67 {
                let state = if input.chance(35) && (x, z) != (0, 0) {
                    BlockStateId::new_or_air(input.random.random_range(0..32_000))
                } else {
                    BlockStateId::AIR
                };
                world.set_block_state(&BlockPos::new(x, y, z), state, BlockFlags::empty());
            }
        }
    }
}

/// A player of the random test. What the server sends goes nowhere.
fn random_player(
    server: &Arc<Server>,
    world: &Arc<World>,
    input: &mut Input,
) -> TestResult<Arc<Player>> {
    let (player, mut peer) = test_support::java_sound_recipient(server, world, "Random")?;
    tokio::spawn(async move { tokio::io::copy(&mut peer, &mut tokio::io::sink()).await });
    player.client_loaded.store(true, Ordering::Relaxed);
    let mode = input.pick(&[GameMode::Survival, GameMode::Creative, GameMode::Creative]);
    player.set_gamemode(mode);
    if input.chance(50) {
        player.permission_lvl.store(PermissionLvl::Four);
    }
    Ok(player)
}

/// Gives the player random items and puts them back into the middle of the room.
fn equip(player: &Player, input: &mut Input) {
    for slot in 0..36 {
        let item = Item::from_id(input.random.random_range(0..1600)).unwrap_or(&Item::AIR);
        let count = input.random.random_range(1..65);
        player
            .inventory()
            .set_stack(slot, ItemStack::new(count, item));
    }
    player.get_entity().set_pos(Vector3::new(0.5, 64.0, 0.5));
    *player
        .awaiting_teleport
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
}

fn describe(packet: &RawPacket) -> String {
    format!("{:#x} {:02x?}", packet.id, &packet.payload[..])
}

/// Sends packets that no client would send, and ticks the world they leave behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_play_packets_do_no_harm() -> TestResult {
    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let packets = play_packets();
    let (duration, mut input) = random_input();
    let mut found = BTreeMap::new();
    let start = Instant::now();
    let mut player: Option<Arc<Player>> = None;
    let mut round = 0;
    let (mut handled, mut kicked) = (0, 0);
    let mut kinds = std::collections::BTreeSet::new();
    while start.elapsed() < duration {
        if round % 40 == 0 {
            furnish(&world, &mut input);
            for _ in 0..3 {
                let kind = input.pick(EntityType::ALL);
                if kind != &EntityType::PLAYER && world.entities.load().len() < 60 {
                    let position = Vector3::new(input.number(), 65.0, 1.5);
                    if position.x.abs() < 7.0 {
                        let entity = from_type(kind, position, &world, Uuid::new_v4());
                        world.spawn_entity(entity);
                    }
                }
            }
        }
        let current = match player.take().filter(|player| !player.client.closed()) {
            Some(player) => player,
            None => random_player(&server, &world, &mut input)?,
        };
        if round % 20 == 0 {
            equip(&current, &mut input);
        }
        round += 1;
        input.container = current
            .current_screen_handler
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sync_id();
        input.entities = world
            .entities
            .load()
            .iter()
            .map(|e| e.get_entity().entity_id)
            .collect();
        input.entities.push(current.entity_id());

        let sent: Vec<_> = (0..30).map(|_| input.packet(&packets)).collect();
        for packet in &sent {
            let _ = current.queue_inbound(RawPacket {
                id: packet.id,
                payload: packet.payload.clone(),
            });
        }
        let tick = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            tokio::task::block_in_place(|| server.tick());
        }));
        let took = tick.elapsed();
        let done = sent.len() - current.queued_packets().min(sent.len());
        handled += done;
        kicked += usize::from(current.client.closed());
        kinds.extend(sent[..done].iter().map(|packet| packet.id));
        if took > Duration::from_secs(2) {
            found.insert(
                format!("slow {round}"),
                format!(
                    "{took:?}: {:?}",
                    sent.iter().map(describe).collect::<Vec<_>>()
                ),
            );
        }
        for panic in take_panics() {
            let packet = sent.get(done.wrapping_sub(1)).map(describe);
            found
                .entry(panic)
                .or_insert_with(|| format!("round {round}, {packet:?}"));
        }
        if result.is_err() || current.client.closed() {
            crate::end_session(&server, &current).await;
        } else {
            player = Some(current);
        }
    }
    assert!(found.is_empty(), "{found:#?}");
    // Or this proved nothing.
    let ids: std::collections::BTreeSet<_> = packets.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        kinds, ids,
        "{handled} packets handled, {kicked} players kicked"
    );
    server.stop();
    Ok(())
}

/// An input that `tree` knows, with the examples of its arguments.
fn random_command(tree: &Tree, start: NodeId, input: &mut Input) -> String {
    let mut node = start;
    let mut words = vec![tree[start].name()];
    while words.len() < 12 && !input.chance(8) {
        let children = tree.get_children(node);
        if children.is_empty() {
            let Some(next) = tree[node].redirect().and_then(|to| tree.resolve(to)) else {
                break;
            };
            if next == ROOT_NODE_ID {
                words.push("say x".into());
                break;
            }
            node = next;
            continue;
        }
        node = input.pick(&children);
        let mut examples = tree[node].examples();
        examples.extend(["@s", "1", "~ ~ ~", "stone"].map(String::from));
        let known = examples.len() - 4;
        let count = if known > 0 && input.chance(85) {
            known
        } else {
            examples.len()
        };
        let example = input.random.random_range(0..count);
        words.push(examples.swap_remove(example));
    }
    words.join(" ")
}

/// Puts characters of several bytes at every position of the commands there are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_commands_do_no_harm() -> TestResult {
    /// They end the server or this test.
    const LEFT_OUT: [&str; 2] = ["stop", "restart"];
    watch_panics();
    let folder = tempfile::tempdir()?;
    // Commands look up names. Port 9 discards, so nobody else hears of this.
    let server = test_support::server_with(&folder, |config| {
        let nobody = || Some("http://127.0.0.1:9/".to_owned());
        let authentication = &mut config.networking.java.authentication;
        authentication.profile_by_name_url = nobody();
        authentication.profile_by_uuid_url = nobody();
        authentication.services_url = nobody();
        authentication.url = nobody();
    })
    .await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let (duration, mut input) = random_input();
    furnish(&world, &mut input);
    let mut found = BTreeMap::new();
    let start = Instant::now();
    while start.elapsed() < duration {
        let player = random_player(&server, &world, &mut input)?;
        player.permission_lvl.store(PermissionLvl::Four);
        equip(&player, &mut input);
        let dispatcher = server.command_dispatcher.load_full();
        for command in dispatcher.tree.get_root_children() {
            if LEFT_OUT.contains(&dispatcher.tree[NodeId(command.0)].name().as_str()) {
                continue;
            }
            let source = player.get_command_source(&server);
            let text = random_command(&dispatcher.tree, NodeId(command.0), &mut input);
            let mut run = |text: &str, execute: bool| {
                let before = Instant::now();
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    tokio::task::block_in_place(|| {
                        let _ = dispatcher.suggest(text, &source);
                        if execute {
                            dispatcher.handle_command(&source, text);
                        } else {
                            let _ = dispatcher.parse_input(text, &source);
                        }
                    });
                }));
                if before.elapsed() > Duration::from_secs(2) {
                    found.insert(format!("slow {text}"), format!("{:?}", before.elapsed()));
                }
                for panic in take_panics() {
                    found.entry(panic).or_insert_with(|| text.to_owned());
                }
            };
            run(&text, true);
            let positions: Vec<_> = text.char_indices().map(|(at, _)| at).collect();
            for at in positions.into_iter().chain([text.len()]) {
                let mut broken = text.clone();
                broken.insert_str(
                    at,
                    input.pick(&["ä", "\u{130}", "§", "\u{1F600}", "\"", "[", "{"]),
                );
                run(&broken, input.chance(5));
            }
        }
        crate::end_session(&server, &player).await;
    }
    assert!(found.is_empty(), "{found:#?}");
    server.stop();
    Ok(())
}
