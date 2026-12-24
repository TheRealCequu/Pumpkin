//! Broken input over the whole path of a connection, from the handshake to the last save.

mod random;

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use pumpkin_data::{
    dimension::Dimension, item::Item, item_stack::ItemStack, packet::CURRENT_MC_VERSION,
};
use pumpkin_inventory::{
    Inventory,
    screen_handler::{InventoryPlayer, ScreenHandler, ScreenHandlerBehaviour},
};
use pumpkin_protocol::{
    ClientPacket, RawPacket,
    codec::var_int::VarInt,
    java::{
        client::{
            config::{CFinishConfig, CKnownPacks},
            login::{CLoginSuccess, CSetCompression},
            play::{CKeepAlive, CPlayDisconnect},
        },
        packet_decoder::TCPNetworkDecoder,
        packet_encoder::TCPNetworkEncoder,
        server::{
            config::{SAcknowledgeFinishConfig, SKnownPacks},
            login::{SLoginAcknowledged, SLoginStart},
            play::{SChatCommand, SCommandSuggestion, SKeepAlive, SPlayPingRequest},
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, NetworkWriteExt},
};
use pumpkin_util::math::vector3::Vector3;
use tokio::{
    io::{DuplexStream, ReadHalf, WriteHalf, split},
    task::JoinHandle,
};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

use super::pending::PendingConnection;
use crate::data::banlist_serializer::BannedPlayerEntry;
use crate::{
    PumpkinServer,
    command::{
        CommandSender,
        argument_builder::{ArgumentBuilder, command},
        context::command_context::CommandContext,
        node::{CommandExecutor, CommandExecutorResult},
    },
    containment,
    entity::{ai::test_support, player::Player},
    net::PacketRateLimiter,
    plugin::{
        BoxFuture, EventPriority, EventRwHandler,
        player::{
            player_kick::PlayerKickEvent,
            player_login::PlayerLoginEvent,
            player_tab_complete::PlayerTabCompleteEvent,
            player_teleport::{PlayerTeleportEvent, TeleportCause},
        },
        server::{packet::PacketReceivedEvent, server_load::ServerLoadEvent},
    },
    serve_java_connection,
    server::Server,
    world::World,
};

/// A join takes long while all other tests run too.
const LIMIT: Duration = Duration::from_secs(120);

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Panics that would have stopped the server.
static FATAL: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// All others, too, for [`random`].
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The part of the server's panic hook that decides whether the server stops.
#[expect(clippy::print_stderr, reason = "the hook replaces the one that prints")]
fn watch_panics() {
    std::panic::set_hook(Box::new(|info| {
        let text = info.to_string();
        // A test that panics on purpose does so on its own thread, which has its name.
        let of_a_test = std::thread::current()
            .name()
            .is_some_and(|name| name.contains("::") && !name.contains("::random_"));
        if !of_a_test && !text.contains("broken ") {
            PANICS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(text);
        }
        if !containment::on_panic(info) {
            eprintln!("{info}");
            FATAL
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(info.to_string());
        }
    }));
}

fn take_panics() -> Vec<String> {
    std::mem::take(&mut *PANICS.lock().unwrap_or_else(PoisonError::into_inner))
}

fn fatal_panics(marker: &str) -> Vec<String> {
    let mut fatal = FATAL.lock().unwrap_or_else(PoisonError::into_inner).clone();
    fatal.retain(|panic| panic.contains(marker));
    fatal
}

/// A client that speaks the real protocol with [`serve_java_connection`].
struct Client {
    read: TCPNetworkDecoder<ReadHalf<DuplexStream>>,
    write: TCPNetworkEncoder<WriteHalf<DuplexStream>>,
    connection: JoinHandle<()>,
}

impl Client {
    fn connect(server: &Arc<Server>) -> TestResult<Self> {
        let (transport, peer) = tokio::io::duplex(1 << 20);
        let (read, write) = split(transport);
        let pending = PendingConnection::from_transport(
            Box::new(read),
            Box::new(write),
            "127.0.0.1:25565".parse()?,
            0,
            PacketRateLimiter::new(false, 0.0, 0.0),
            Arc::downgrade(server),
        );
        let (read, write) = split(peer);
        Ok(Self {
            read: TCPNetworkDecoder::new(read),
            write: TCPNetworkEncoder::new(write),
            connection: tokio::spawn(serve_java_connection(server.clone(), pending)),
        })
    }

    async fn send_raw(&mut self, id: i32, payload: &[u8]) -> TestResult {
        let mut data = Vec::new();
        data.write_var_int(&VarInt(id))?;
        data.extend_from_slice(payload);
        self.write.write_packet(Bytes::from(data)).await?;
        Ok(self.write.flush().await?)
    }

    async fn send<P: ClientPacket + MultiVersionJavaPacket>(&mut self, packet: &P) -> TestResult {
        let mut payload = Vec::new();
        packet.write_packet_data(&mut payload, &CURRENT_MC_VERSION)?;
        self.send_raw(P::to_id(CURRENT_MC_VERSION), &payload).await
    }

    /// The payload of the next packet with `id`.
    async fn wait_for(&mut self, id: i32) -> TestResult<Bytes> {
        loop {
            let next = self.read.get_raw_packet();
            let RawPacket { id: got, payload } = tokio::time::timeout(LIMIT, next)
                .await
                .map_err(|_| format!("packet {id} did not come"))??;
            if got == id {
                return Ok(payload);
            }
        }
    }

    async fn start(server: &Arc<Server>, next_state: i32) -> TestResult<Self> {
        let mut client = Self::connect(server)?;
        let mut handshake = Vec::new();
        handshake.write_var_int(&VarInt(CURRENT_MC_VERSION.protocol_version()))?;
        handshake.write_string("localhost")?;
        handshake.write_u16_be(25565)?;
        handshake.write_var_int(&VarInt(next_state))?;
        client.send_raw(0, &handshake).await?;
        Ok(client)
    }

    /// Logs in and stops at the start of the configuration.
    async fn login(server: &Arc<Server>, name: &str) -> TestResult<Self> {
        let mut client = Self::start(server, 2).await?;
        client
            .send(&SLoginStart {
                name: name.into(),
                uuid: Uuid::nil(),
            })
            .await?;
        let success = CLoginSuccess::to_id(CURRENT_MC_VERSION);
        let mut threshold = None;
        loop {
            let packet = client.read.get_raw_packet();
            let packet = tokio::time::timeout(LIMIT, packet)
                .await
                .map_err(|_| "the login did not end")??;
            if packet.id == CSetCompression::to_id(CURRENT_MC_VERSION) {
                threshold = Some(packet.payload.as_ref().get_var_int()?.0 as usize);
            } else if packet.id == success {
                break;
            }
        }
        client.send(&SLoginAcknowledged).await?;
        if let Some(threshold) = threshold {
            client.read.set_compression(threshold);
            client.write.set_compression((threshold, 1));
        }
        Ok(client)
    }

    async fn join(server: &Arc<Server>, name: &str) -> TestResult<(Self, Arc<Player>)> {
        let mut client = Self::login(server, name).await?;
        client
            .wait_for(CKnownPacks::to_id(CURRENT_MC_VERSION))
            .await?;
        client
            .send(&SKnownPacks {
                known_packs: Vec::new(),
            })
            .await?;
        client
            .wait_for(CFinishConfig::to_id(CURRENT_MC_VERSION))
            .await?;
        client.send(&SAcknowledgeFinishConfig).await?;
        for _ in 0..2000 {
            if let Some(player) = server.get_player_by_name(name)
                && player
                    .world()
                    .get_online_player_by_uuid(player.gameprofile.id)
                    .is_some()
            {
                return Ok((client, player));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Err("the player did not join".into())
    }

    /// Ticks the packets of `player` until the server ended the connection.
    async fn disconnected(mut self, player: &Player) -> TestResult<Bytes> {
        let ticks = async {
            loop {
                player.process_inbound_packets(|_| true);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let text = tokio::select! {
            text = self.wait_for(CPlayDisconnect::to_id(CURRENT_MC_VERSION)) => text?,
            () = ticks => unreachable!(),
        };
        tokio::time::timeout(LIMIT, self.connection).await??;
        Ok(text)
    }
}

struct PanicOnPing;

impl EventRwHandler<PacketReceivedEvent> for PanicOnPing {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PacketReceivedEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            assert_ne!(
                event.packet_id,
                SPlayPingRequest::to_id(CURRENT_MC_VERSION),
                "broken packet"
            );
        })
    }
}

struct PanicOnSuggestion;

impl EventRwHandler<PlayerTabCompleteEvent> for PanicOnSuggestion {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerTabCompleteEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move { assert_ne!(event.buffer, "/x", "broken suggestion") })
    }
}

struct PanicCommand;

impl CommandExecutor for PanicCommand {
    fn execute<'a>(&'a self, context: &'a CommandContext) -> CommandExecutorResult {
        assert!(
            matches!(context.source.output, CommandSender::Console),
            "broken command"
        );
        Ok(1)
    }
}

/// Breaks the first join, as broken data of the player would.
struct PanicOnLogin(AtomicBool);

impl EventRwHandler<PlayerLoginEvent> for PanicOnLogin {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a mut PlayerLoginEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            assert!(self.0.swap(true, Ordering::Relaxed), "broken join");
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_during_the_join_leaves_room_for_the_next_try() -> TestResult {
    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    server.plugin_manager.register_blocking(
        Arc::new(PanicOnLogin(AtomicBool::new(false))),
        EventPriority::Normal,
        None,
    );
    let (first, second) = (
        Client::join(&server, "Unlucky").await,
        Client::join(&server, "Unlucky").await,
    );
    assert_eq!(fatal_panics("broken join"), Vec::<String>::new());
    assert!(first.is_err());
    second?;
    server.stop();
    Ok(())
}

static MENU_BROKE: AtomicBool = AtomicBool::new(false);

struct BrokenMenu(ScreenHandlerBehaviour);

impl ScreenHandler for BrokenMenu {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn get_behaviour(&self) -> &ScreenHandlerBehaviour {
        &self.0
    }

    fn get_behaviour_mut(&mut self) -> &mut ScreenHandlerBehaviour {
        &mut self.0
    }

    fn quick_move(&mut self, _player: &dyn InventoryPlayer, _slot: i32) -> ItemStack {
        ItemStack::EMPTY.clone()
    }

    fn on_closed(&mut self, player: &dyn InventoryPlayer) {
        // It is closed more than once while the player leaves.
        MENU_BROKE.store(true, Ordering::Relaxed);
        assert!(player.is_creative(), "broken menu");
    }
}

/// The player holds diamonds, breaks something, and has to find the same diamonds after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_ends_only_the_connection_that_caused_it() -> TestResult {
    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    server
        .plugin_manager
        .register_blocking(Arc::new(PanicOnPing), EventPriority::Normal, None);
    server.plugin_manager.register_blocking(
        Arc::new(PanicOnSuggestion),
        EventPriority::Normal,
        None,
    );
    server.command_dispatcher.rcu(|dispatcher| {
        let mut dispatcher = (**dispatcher).clone();
        dispatcher.register(command("broken", "Panics").executes(PanicCommand));
        dispatcher
    });

    let diamonds = |player: &Player| {
        let stack = player.inventory().get_stack(3);
        (stack.item.id == Item::DIAMOND.id).then_some(stack.item_count)
    };
    let (_other_client, other) = Client::join(&server, "Other").await?;
    let (client, player) = Client::join(&server, "Breaker").await?;
    player
        .inventory()
        .set_stack(3, ItemStack::new(7, &Item::DIAMOND));
    let mut session = Some((client, player));

    for marker in ["broken packet", "broken command", "broken suggestion"] {
        let (mut client, player) = session.take().ok_or("no session")?;
        assert_eq!(diamonds(&player), Some(7));
        if marker == "broken packet" {
            client.send(&SPlayPingRequest { payload: 1 }).await?;
        } else if marker == "broken suggestion" {
            // Request 1 for the text `/x`.
            let id = SCommandSuggestion::to_id(CURRENT_MC_VERSION);
            client.send_raw(id, b"\x01\x02/x").await?;
        } else {
            client.send(&SChatCommand { command: "broken" }).await?;
        }
        let text = client.disconnected(&player).await?;
        let text = text.as_ref().get_component_borrowed(&CURRENT_MC_VERSION)?;
        assert_eq!(text.get_text(), "Internal server error", "{marker}");
        assert_eq!(fatal_panics(marker), Vec::<String>::new());
        assert!(server.get_player_by_name("Breaker").is_none());
        assert!(!other.client.closed());
        session = Some(Client::join(&server, "Breaker").await?);
    }
    let (client, player) = session.ok_or("no session")?;
    assert_eq!(diamonds(&player), Some(7));

    let menu = BrokenMenu(ScreenHandlerBehaviour::new(1, None));
    *player
        .current_screen_handler
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Arc::new(Mutex::new(menu));
    player
        .inventory()
        .set_stack(3, ItemStack::new(9, &Item::DIAMOND));
    let Client {
        read,
        write,
        connection,
    } = client;
    drop((read, write));
    tokio::time::timeout(LIMIT, connection).await??;
    assert_eq!(fatal_panics("broken menu"), Vec::<String>::new());
    assert!(MENU_BROKE.load(Ordering::Relaxed));
    let (_client, player) = Client::join(&server, "Breaker").await?;
    assert_eq!(diamonds(&player), Some(9));
    server.stop();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn packets_that_wait_for_a_tick_cannot_fill_the_memory() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Flood")?;
    let packet = || RawPacket {
        id: SPlayPingRequest::to_id(CURRENT_MC_VERSION),
        payload: Bytes::from(vec![0; 1 << 20]),
    };
    let queued = (0..100).take_while(|_| player.queue_inbound(packet()));
    assert!((8..=17).contains(&queued.count()));
    player.process_inbound_packets(|_| true);
    assert!(player.queue_inbound(packet()));
    server.stop();
    Ok(())
}

/// A plugin can wait for the world change of a player, and the whole server with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_reads_nothing_changes_worlds_at_once() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with_nether(&folder, true, |config| {
        config.networking.java.encryption = false;
        // Only a world change that does not wait can end in time.
        config.networking.java.keep_alive_time = 10 * LIMIT.as_secs();
    })
    .await?;
    let (_client, player) = Client::join(&server, "Deaf").await?;
    let overworld = player.world();
    let nether = server.get_world_from_dimension(&Dimension::THE_NETHER);
    assert!(!Arc::ptr_eq(&overworld, &nether));
    let place = Vector3::new(8.5, 100.0, 8.5);
    // Begins during the join, which must not put the player elsewhere afterwards.
    let change = || player.teleport_world(nether.clone(), place, None, None);
    tokio::time::timeout(LIMIT, async { while !change().await {} }).await?;
    end_of_join(&player).await?;
    enters(&player, &nether).await?;
    assert_eq!(player.position(), place);
    assert!(
        !overworld
            .entity_tracker
            .has_entity_with_id(player.entity_id()),
        "the world of the join must not keep the player"
    );

    let java = player.client.java().ok_or("a Java client")?;
    // More than the connection holds even compressed, so its writer is stuck from here on.
    let mut filler = vec![0; 1 << 20];
    rand::fill(&mut filler[..]);
    let filler = Bytes::from(filler);
    for _ in 0..4 {
        assert!(java.try_enqueue_packet_data(filler.clone()));
    }
    for world in [&overworld, &nether] {
        let teleport = player.teleport_world(world.clone(), place, None, None);
        assert!(tokio::time::timeout(LIMIT, teleport).await?);
        assert!(Arc::ptr_eq(&player.world(), world));
    }
    player.living_entity.set_health(0.0);
    tokio::time::timeout(LIMIT, player.respawn()).await?;
    assert!(Arc::ptr_eq(&player.world(), &overworld));
    assert!(!java.is_closed());
    assert!(java.pending_bytes.load(Ordering::Relaxed) > 1 << 20);
    java.close();
    server.stop();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn neither_a_slow_line_nor_a_slow_server_ends_a_connection() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
        config.networking.java.keep_alive_time = 3;
    })
    .await?;
    let (mut client, player) = Client::join(&server, "Slow").await?;
    let keep_alive = CKeepAlive::to_id(CURRENT_MC_VERSION);

    // The length, no compression, and 8 of the 9 bytes come after the next keep-alive.
    let ping = SPlayPingRequest::to_id(CURRENT_MC_VERSION) as u8;
    client.write.write_frame(&mut [10, 0]).await?;
    client.write.flush().await?;
    client.wait_for(keep_alive).await?;
    client
        .write
        .write_frame(&mut [ping, 0, 0, 0, 0, 0, 0, 0, 7])
        .await?;
    client.write.flush().await?;

    // Nothing ticks for longer than a client may be silent.
    for _ in 0..4 {
        let keep_alive_id = client.wait_for(keep_alive).await?.as_ref().get_i64_be()?;
        client.send(&SKeepAlive { keep_alive_id }).await?;
    }
    assert!(player.has_inbound());
    assert!(!player.client.closed());

    // Who says nothing still has to go.
    client
        .wait_for(CPlayDisconnect::to_id(CURRENT_MC_VERSION))
        .await?;
    server.stop();
    Ok(())
}

async fn enters(player: &Player, world: &Arc<World>) -> TestResult {
    tokio::time::timeout(LIMIT, async {
        while !Arc::ptr_eq(&player.world(), world) || player.moving.try_lock().is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    Ok(())
}

/// Sends whoever joins to another world and waits for it, instead of the place of the join.
struct SendOn(Arc<World>);

impl EventRwHandler<PlayerTeleportEvent> for SendOn {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerTeleportEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if event.cause == TeleportCause::Spawn {
                let place = Vector3::new(8.5, 100.0, 8.5);
                let change = event
                    .player
                    .teleport_world(self.0.clone(), place, None, None);
                // It took the 10 seconds that a world change waits for the one before.
                event.cancelled = tokio::time::timeout(Duration::from_secs(5), change)
                    .await
                    .unwrap_or(false);
            }
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_of_the_join_sends_the_player_to_another_world() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with_nether(&folder, true, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    let nether = server.get_world_from_dimension(&Dimension::THE_NETHER);
    server.plugin_manager.register_blocking(
        Arc::new(SendOn(nether.clone())),
        EventPriority::Normal,
        None,
    );
    let (_client, player) = Client::join(&server, "Guest").await?;
    enters(&player, &nether).await?;
    server.stop();
    Ok(())
}

async fn end_of_join(player: &Player) -> TestResult {
    tokio::time::timeout(LIMIT, async {
        while !player.has_played_before.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    Ok(())
}

/// As a command would that runs while the player waits for their last session to end.
struct BanDuringLogin;

impl EventRwHandler<PlayerLoginEvent> for BanDuringLogin {
    fn handle<'a>(
        &'a self,
        server: &'a Arc<Server>,
        event: &'a mut PlayerLoginEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            server
                .data
                .banned_player_list
                .write()
                .unwrap()
                .banned_players
                .push(BannedPlayerEntry::new(
                    &event.player.gameprofile,
                    "Console".into(),
                    None,
                    "late".into(),
                ));
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ban_during_the_login_still_counts() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    server
        .plugin_manager
        .register_blocking(Arc::new(BanDuringLogin), EventPriority::Normal, None);
    let (mut client, player) = Client::join(&server, "Banned").await?;
    let reason = client
        .wait_for(CPlayDisconnect::to_id(CURRENT_MC_VERSION))
        .await?;
    // Not the time limit for its answers.
    assert!(String::from_utf8_lossy(&reason).contains("multiplayer.disconnect.banned.reason"));
    tokio::time::timeout(LIMIT, async {
        while server.get_player_by_uuid(player.gameprofile.id).is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    server.stop();
    Ok(())
}

struct HangOnKick;

impl EventRwHandler<PlayerKickEvent> for HangOnKick {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a mut PlayerKickEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::pending())
    }
}

struct CancelKick;

impl EventRwHandler<PlayerKickEvent> for CancelKick {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerKickEvent,
    ) -> BoxFuture<'a, ()> {
        event.cancelled = true;
        Box::pin(std::future::ready(()))
    }
}

/// The player is gone after a stop, whatever the plugin does when it hears of the kick.
async fn stops_with(plugin: impl EventRwHandler<PlayerKickEvent> + 'static) -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    let (_client, player) = Client::join(&server, "Kicked").await?;
    end_of_join(&player).await?;
    server
        .plugin_manager
        .register_blocking(Arc::new(plugin), EventPriority::Normal, None);
    let stopping = PumpkinServer {
        server,
        tcp_listener: None,
        nethernet_listener: None,
        ice_socket: None,
        standalone: false,
    };
    tokio::time::timeout(LIMIT, stopping.shutdown(&TaskTracker::new())).await?;
    assert!(player.client.closed());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_that_hangs_on_a_kick_does_not_keep_the_server_from_stopping() -> TestResult {
    stops_with(HangOnKick).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_that_cancels_a_kick_does_not_keep_the_server_from_stopping() -> TestResult {
    stops_with(CancelKick).await
}

struct HangOnLoad;

impl EventRwHandler<ServerLoadEvent> for HangOnLoad {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a mut ServerLoadEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_can_be_stopped_while_a_plugin_hangs_in_its_start() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    server
        .plugin_manager
        .register_blocking(Arc::new(HangOnLoad), EventPriority::Normal, None);
    let starting = PumpkinServer {
        server: server.clone(),
        tcp_listener: None,
        nethernet_listener: None,
        ice_socket: None,
        standalone: false,
    };
    server.stop();
    tokio::time::timeout(LIMIT, starting.start()).await?;
    Ok(())
}

/// Whoever joins again and again must not leave a player behind each time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_player_who_left_is_forgotten() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.networking.java.encryption = false;
    })
    .await?;
    let mut left = Vec::new();
    for name in ["First", "Second", "Third"] {
        let (client, player) = Client::join(&server, name).await?;
        left.push(Arc::downgrade(&player));
        drop(player);
        tokio::task::block_in_place(|| server.tick());
        let Client {
            read,
            write,
            connection,
        } = client;
        drop((read, write));
        tokio::time::timeout(LIMIT, connection).await??;
    }
    for _ in 0..100 {
        tokio::task::block_in_place(|| server.tick());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let kept: Vec<_> = left.iter().map(std::sync::Weak::strong_count).collect();
    assert_eq!(kept, [0, 0, 0]);
    server.stop();
    Ok(())
}
