use crate::block::registry::BlockRegistry;
use crate::command::commands::default_dispatcher;
use crate::command::commands::defaultgamemode::DefaultGamemode;
use crate::containment::{self, contain_future, contain_job, uncontained};
use crate::data::VanillaData;
use crate::data::datapack::DatapackManager;
use crate::data::player_server::ServerPlayerData;
use crate::entity::NBTStorage;
use crate::entity::player::simulated_player::SimulatedPlayer;
use crate::entity::player::{CustomScoreboard, EXTRA_WORLD, PLACE_LEFT, RespawnPoint};
use crate::item::registry::ItemRegistry;
use crate::net::authentication::fetch_mojang_public_keys;
use crate::net::chunk_cache::ChunkCache;
use crate::net::{
    ClientPlatform, DisconnectReason, EncryptionError, GameProfile, PlayerConfig, full_check,
    is_kept_out,
};
use crate::plugin::PluginManager;
use crate::plugin::loader::PluginLoader;
use crate::plugin::player::player_login::PlayerLoginEvent;
use crate::plugin::server::server_broadcast::ServerBroadcastEvent;
use crate::server::scheduler::ScheduledFunctionQueue;
use crate::server::tick_rate_manager::ServerTickRateManager;
use crate::world::WorldPortal;
use crate::world::command_storage::CommandStorage;
use crate::world::custom_bossbar::{self, CustomBossbars};
use crate::world::entities::entity_limits::ExemptionScope;
use crate::world::region::{SimulationPool, threads::RegionThreads};
use crate::world::scoreboard::SharedScoreboard;
use crate::world::stopwatches::{self, Stopwatches};
use crate::{
    command::node::dispatcher::CommandDispatcher, entity::player::Player, world::World,
    world::map::MapManager,
};
use arc_swap::ArcSwap;
use connection_cache::{CachedBranding, CachedStatus};
use extra_worlds::{EXTRA_WORLDS, holds_world};
use key_store::KeyStore;
use pumpkin_config::settings::SettingsFile;
use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, Live, TelemetryConfig};
use pumpkin_data::{dimension::Dimension, translation};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{Gate, Pause, StopError, Stopped, gate};
use pumpkin_util::permission::PermissionManager;
use pumpkin_world::chunk::io::write_failed;
use pumpkin_world::generation::generator::{GeneratorInit, WorldGenerator};
use pumpkin_world::level::{Level, LevelFolder};
use pumpkin_world::world::WorldPortalExt;
use pumpkin_world::world_info::data_files::{
    adopt_dimension_rules, has_world_gen_settings, holds_a_world, read_world_gen_settings,
    write_saved_data,
};
use tracing::{debug, error, info, warn};

use pumpkin_protocol::java::client::login::CEncryptionRequest;
use pumpkin_protocol::java::client::play::{CPlayerInfoUpdate, CTabList};
use pumpkin_protocol::{BClientPacket, ClientPacket, java::client::config::CPluginMessage};
use pumpkin_util::Difficulty;
use pumpkin_util::GameMode;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::world_seed::Seed;
use pumpkin_world::world_info::anvil::{
    AnvilLevelInfo, LEVEL_DAT_BACKUP_FILE_NAME, LEVEL_DAT_FILE_NAME,
};
use pumpkin_world::world_info::directory_lock::{DirectoryLock, LOCK_FILE_NAME};
use pumpkin_world::world_info::{
    DataPacks, Generator, LevelData, WorldInfoError, WorldInfoReader, WorldInfoWriter,
};
use rand::seq::IndexedRandom;
use rayon::prelude::*;
use rsa::PublicKey as RsaPublicKey;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32};
use std::task::{Context, Poll};
use std::{
    future::Future,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::sync::{OnceCell, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub mod builtin_test_functions;
pub(crate) mod command_queue;
mod connection_cache;
pub(crate) mod debug_profiler;
pub mod enchantment;
pub(crate) mod extra_worlds;
mod key_store;
pub mod perf_profiler;
pub mod recipe;
pub mod scheduler;
pub mod seasonal_events;
pub mod server_test_manager;
pub mod session_key_exchange;
mod settings;
pub mod status;
pub mod structure_editor;
mod test_environment;
pub mod tick_rate_manager;
pub mod ticker;

pub use pumpkin_gametest::{GameTestOutcome, GameTestOutcomeStatus, GameTestReporter};
pub use recipe::RecipeManager;
pub use server_test_manager::{GameTestBatchReport, GameTestRetryOptions, GameTestRunRequest};

use crate::data::advancement_data::AdvancementManager;

/// How long [`Server::unload_world`] waits for the ticks of the world. One of them can wait for
/// the plugin call that unloads it.
const UNLOAD_GRACE: Duration = Duration::from_millis(250);

/// How long [`Server::unload_world`] waits to learn whether the chunks can be written.
const UNLOAD_SAVE_WAIT: Duration = Duration::from_secs(3);

/// How long a server that stops waits for a tick that may never end.
const HANG_PATIENCE: Duration = Duration::from_secs(10);

/// When a server that stops waits for nothing any more, counted from the wait for the last tick.
const STOP_PATIENCE: Duration = Duration::from_secs(45);

/// What a task gets at least, however late it is.
const TASK_PATIENCE: Duration = Duration::from_secs(2);

/// How long [`Server::wait_for_unload`] waits at most.
const UNLOAD_WAIT: Duration = Duration::from_secs(30);

/// Work that goes on as a task of the server if its caller stops waiting for it.
struct Unstoppable<F: Future<Output = ()> + Send + 'static> {
    server: Arc<Server>,
    work: Option<Pin<Box<F>>>,
}

impl<F: Future<Output = ()> + Send + 'static> Future for Unstoppable<F> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        if let Some(work) = &mut self.work {
            std::task::ready!(work.as_mut().poll(context));
            self.work = None;
        }
        Poll::Ready(())
    }
}

impl<F: Future<Output = ()> + Send + 'static> Drop for Unstoppable<F> {
    fn drop(&mut self) {
        if let Some(work) = self.work.take() {
            self.server.spawn_task(work);
        }
    }
}

/// Spawn options for a simulated player.
#[derive(Clone, Copy, Debug)]
pub struct SimulatedPlayerOptions {
    /// Persistent players use a stable UUID based on their name and restore saved data, subject
    /// to the server's save settings. The supplied world and position are used on each spawn.
    pub persistent: bool,
    /// Whether the player counts toward the `players_sleeping_percentage` game rule.
    pub counts_toward_sleep: bool,
}

impl Default for SimulatedPlayerOptions {
    fn default() -> Self {
        Self {
            persistent: false,
            counts_toward_sleep: true,
        }
    }
}

/// Ends the session of a player when this is dropped.
struct SessionEnd<'a> {
    server: &'a Server,
    player: &'a Player,
}

impl Drop for SessionEnd<'_> {
    fn drop(&mut self) {
        self.server.forget_player(self.player);
        // Break the Arc cycle between the player and its client.
        self.player.client.clear_player();
        self.server.sessions.send_modify(|sessions| {
            sessions.retain(|_, other| {
                other
                    .as_ref()
                    .is_none_or(|other| !std::ptr::eq(other.as_ref(), self.player))
            });
        });
    }
}

/// The data of a player that a login may load, see [`Server::claim_session`].
struct SessionClaim<'a> {
    server: &'a Server,
    id: uuid::Uuid,
}

impl Drop for SessionClaim<'_> {
    fn drop(&mut self) {
        // The session of an admitted player goes on.
        self.server.sessions.send_if_modified(|sessions| {
            let unused = sessions.get(&self.id).is_some_and(Option::is_none);
            if unused {
                sessions.remove(&self.id);
            }
            unused
        });
    }
}

/// Represents a Minecraft server instance.
#[repr(C)]
pub struct Server {
    /// Read these where they are needed instead of keeping a copy, see [`settings`].
    pub basic_config: Live<BasicConfiguration>,
    pub advanced_config: Live<AdvancedConfiguration>,
    pub telemetry_config: Live<TelemetryConfig>,
    settings_file: std::sync::OnceLock<SettingsFile>,
    /// What [`Self::keep_setting`] still has to write.
    settings_to_keep: std::sync::Mutex<Vec<(&'static str, String)>>,
    settings_writer: std::sync::Mutex<()>,
    /// Tracks active and completed player session durations for anonymous telemetry.
    pub telemetry_sessions: crate::telemetry::TelemetrySessionTracker,

    pub data: VanillaData,

    /// Plugin manager
    pub plugin_manager: Arc<PluginManager>,

    /// Permission manager for the server.
    pub permission_manager: Arc<PermissionManager>,

    /// Handles cryptographic keys for secure communication.
    key_store: OnceCell<Arc<KeyStore>>,
    /// Bedrock OIDC provider keys, fetched on startup for 1.26.10+ token validation.
    pub bedrock_oidc_keys: Arc<OnceCell<(String, pumpkin_auth::jwt::Jwks)>>,
    /// Cached Bedrock server private key (process-lifetime). Generated on first Bedrock login and reused.
    /// Manages server status information.
    listing: std::sync::Mutex<CachedStatus>,
    /// Saves server branding information.
    branding: CachedBranding,
    /// Saves and dispatches commands to appropriate handlers.
    pub command_dispatcher: ArcSwap<CommandDispatcher>,
    /// Chunk packets shared by all players.
    pub chunk_cache: Arc<ChunkCache>,
    /// Runs the plugins that have commands and permissions of their own, if there are any.
    pub plugin_runtime: std::sync::OnceLock<Arc<dyn crate::command::plugin_runtime::PluginRuntime>>,
    /// Block behaviour.
    pub block_registry: Arc<BlockRegistry>,
    /// Item behaviour.
    pub item_registry: Arc<ItemRegistry>,
    /// Manages multiple worlds within the server.
    pub worlds: ArcSwap<Vec<Arc<World>>>,
    /// Held from the loaded-world check until the new world is published.
    world_creation: std::sync::Mutex<()>,
    /// One entry for the server and one for each world it created later. Worlds in the same
    /// folder share the lock, and the last entry releases it.
    world_locks: std::sync::Mutex<Vec<Arc<DirectoryLock>>>,
    metadata_save: std::sync::Mutex<()>,
    /// All the dimensions that exist on the server.
    pub dimensions: Vec<Dimension>,
    /// Assigns unique IDs to containers.
    container_id: AtomicU32,
    pub recipe_manager: Arc<recipe::RecipeManager>,
    pub datapack_manager: Arc<crate::data::datapack::DatapackManager>,
    game_test_state: server_test_manager::GameTestServerState,
    game_test_driver: server_test_manager::GameTestDriver,
    pub enchantment_manager: Arc<enchantment::EnchantmentManager>,
    /// Mojang's public keys, used for chat session signing
    /// Pulled from Mojang API on startup
    pub mojang_public_keys: ArcSwap<Vec<RsaPublicKey>>,
    /// The server's custom bossbars
    pub bossbars: std::sync::Mutex<CustomBossbars>,
    /// The scoreboard of the whole server. Every world holds this one.
    pub scoreboard: Arc<SharedScoreboard>,
    /// Scoreboard recipients, whichever world holds them. A player that changes worlds is in
    /// neither world's list for a moment, and scoreboard packets must still reach it, as
    /// vanilla sends them to every player of its `PlayerList`.
    pub(crate) players: ArcSwap<Vec<Arc<Player>>>,
    /// The players whose data is in use, from before it is loaded until it is saved again, and
    /// `None` until they are admitted. A player who changes worlds or is leaving is in no world's
    /// list, but nobody may load their data yet.
    sessions: watch::Sender<FxHashMap<uuid::Uuid, Option<Arc<Player>>>>,
    /// Manages all maps on the server
    pub map_manager: Arc<MapManager>,
    /// The default gamemode when a player joins the server (reset every restart)
    pub defaultgamemode: std::sync::Mutex<DefaultGamemode>,
    /// Manages player data storage
    pub player_data_storage: ServerPlayerData,
    /// Command storage for `/data` command
    pub command_storage: CommandStorage,
    /// Global server stopwatches
    pub stopwatches: std::sync::Mutex<Stopwatches>,
    /// Global server random sequences
    pub random_sequences: std::sync::Mutex<crate::world::random_sequences::RandomSequences>,
    // Manages player advancement
    pub advancement_manager: Arc<AdvancementManager>,
    // Whether the server whitelist is on or off
    pub white_list: AtomicBool,
    /// Manages the server's tick rate, freezing, and sprinting
    pub tick_rate_manager: Arc<ServerTickRateManager>,
    /// Stores the duration of the last 100 ticks for performance analysis
    pub tick_times_nanos: std::sync::Mutex<[i64; 100]>,
    /// Aggregated tick times for efficient rolling average calculation
    pub aggregated_tick_times_nanos: AtomicI64,
    /// Total number of ticks processed by the server
    pub tick_count: AtomicI32,
    /// Owns the server-wide tick profiling session used by `/debug`.
    pub(crate) debug_profiler: debug_profiler::DebugProfiler,
    /// The metrics recording session driven by `/perf`
    pub perf_profiler: perf_profiler::PerfProfiler,
    /// Random unique Server ID used by Bedrock Edition
    pub server_guid: u64,
    /// Player idle timeout in minutes (0 = disabled)
    pub player_idle_timeout: AtomicI32,
    /// Manages scheduled tasks (e.g. from plugins)
    /// Manages scheduled datapack functions (`/schedule`)
    pub scheduled_functions: Arc<ScheduledFunctionQueue>,
    command_queue: command_queue::CommandQueue,
    /// Whether a tick that doesn't end holds up the functions of datapacks.
    functions_wait: AtomicBool,
    /// The last command that had to look up a player, see `GameProfileArgumentType`.
    pub(crate) last_profile_command: std::sync::Mutex<Option<JoinHandle<()>>>,
    tasks: TaskTracker,
    /// Whether the server or a region can tick.
    pub(crate) ticking: watch::Sender<bool>,
    /// Set once by [`Self::ticks_ended`].
    ticks_ended: OnceCell<Instant>,
    pub runtime: tokio::runtime::Handle,
    /// Dedicated Rayon thread pool for synchronous world and entity simulation (ticks).
    pub simulation_pool: Arc<SimulationPool>,
    /// The connections that have not joined yet.
    pub pending_slots: Arc<crate::net::PendingSlots>,
    /// Every tick passes through it, see [`Self::stop_others`].
    pub gate: Arc<Gate>,
    /// See [`Self::tick_in_order`].
    ticks_in_order: AtomicBool,
    /// Set once [`Self::start_regions`] ran.
    region_threads: std::sync::OnceLock<Arc<RegionThreads>>,
    pub status_bars: status::StatusBars,
    /// An autosave is still writing.
    pub(crate) autosaving: AtomicBool,
    /// Dedicated Rayon thread pool for background CPU computation (RSA, Bedrock crypto, compression).
    pub compute_pool: Arc<rayon::ThreadPool>,
    pub management_hub: Arc<crate::net::management::hub::ManagementHub>,
    /// Cancelled when this server should stop. A child of [`crate::STOP_INTERRUPT`], so a
    /// process-wide stop reaches it, while an integrated server can stop without ending the
    /// process.
    pub stop_token: CancellationToken,
    /// Set once shutdown closes admission, so the shutdown kick pass sees every admitted player.
    admission_closed: std::sync::RwLock<bool>,
    /// Stores the latest available Pumpkin release if the startup update checker found a newer version.
    pub available_update: std::sync::OnceLock<crate::update_checker::GitHubRelease>,

    // world stuff which maybe should be put into a struct
    pub level_info: Arc<ArcSwap<LevelData>>,
    world_info_writer: Arc<dyn WorldInfoWriter>,
}

impl Server {
    /// How long a new login waits for the previous session of the same UUID to be saved.
    const SESSION_END_TIMEOUT: Duration = Duration::from_secs(10);

    #[expect(clippy::too_many_lines)]
    pub async fn new(
        basic_config: BasicConfiguration,
        advanced_config: AdvancedConfiguration,
        telemetry_config: TelemetryConfig,
        mut vanilla_data: VanillaData,
        plugin_loaders: Vec<Arc<dyn PluginLoader>>,
    ) -> Result<Arc<Self>, WorldInfoError> {
        let permission_manager = Arc::new(PermissionManager::new());
        // First register the default commands. After that, plugins can put in their own.
        let command_dispatcher = ArcSwap::from_pointee(default_dispatcher(
            &permission_manager,
            &advanced_config.commands,
        ));

        crate::net::set_hidden_in_log(basic_config.scrub_ips);
        crate::command::set_broadcast_console_to_ops(
            advanced_config.commands.broadcast_console_to_ops,
        );

        let world_path = basic_config.get_world_path();
        let world_lock = Arc::new(DirectoryLock::create(&world_path)?);

        let block_registry = super::block::registry::default_registry();

        let level_info = match AnvilLevelInfo.read_world_info(&world_path) {
            Ok(mut level_info) => {
                DatapackManager::configure_world_packs(&world_path, &mut level_info, false);
                let dat_path = world_path.join(LEVEL_DAT_FILE_NAME);
                if dat_path.exists() {
                    let backup_path = world_path.join(LEVEL_DAT_BACKUP_FILE_NAME);
                    if let Err(err) = fs::copy(&dat_path, &backup_path) {
                        warn!("Failed to create backup {LEVEL_DAT_BACKUP_FILE_NAME}: {err}");
                    }
                }
                level_info
            }
            Err(WorldInfoError::InfoNotFound) if !holds_a_world(&world_path) => {
                warn!(
                    "No {LEVEL_DAT_FILE_NAME} in {}, creating a new world with seed {}",
                    world_path.display(),
                    basic_config.seed.0 as i64
                );
                let overworld_gen = pumpkin_world::generation::generator::VanillaGenerator::new(
                    basic_config.seed,
                    Dimension::OVERWORLD,
                );
                let mut default_data =
                    LevelData::from_world_generator(basic_config.seed, &overworld_gen);
                default_data.difficulty = basic_config.default_difficulty;
                if basic_config.hardcore {
                    default_data.difficulty = Difficulty::Hard;
                    default_data.difficulty_locked = true;
                }
                default_data.data_packs = DataPacks {
                    enabled: basic_config.initial_enabled_packs.clone(),
                    disabled: basic_config.initial_disabled_packs.clone(),
                };
                DatapackManager::configure_world_packs(&world_path, &mut default_data, true);
                AnvilLevelInfo.write_world_info(&default_data, &world_path)?;
                default_data
            }
            Err(
                error @ (WorldInfoError::UnsupportedDataVersion(_)
                | WorldInfoError::UnsupportedLevelVersion(_)),
            ) => {
                error!("Failed to load world info!");
                error!("{error}");
                error!("Unsupported world version! See the logs for more info.");
                return Err(error);
            }
            Err(error) => {
                error!("Failed to load the world data in {}!", world_path.display());
                error!("{error}");
                error!(
                    "Refusing to continue: a default world would generate different terrain on top of the existing region files. Restore the file from a copy ({LEVEL_DAT_BACKUP_FILE_NAME} is one of {LEVEL_DAT_FILE_NAME} and also has the world seed), or move the world folder aside to start a new world."
                );
                error!("Failed to load the world data! See the logs for more info.");
                return Err(error);
            }
        };

        let mut level_info = level_info;
        if basic_config.hardcore {
            level_info.difficulty = Difficulty::Hard;
            level_info.difficulty_locked = true;
            if let Err(err) = AnvilLevelInfo.write_world_info(&level_info, &world_path) {
                error!("Failed to persist hardcore difficulty fix: {err}");
            }
        }

        let seed = level_info.world_gen_settings.seed;
        let level_info = Arc::new(ArcSwap::new(Arc::new(level_info)));

        let listing = std::sync::Mutex::new(CachedStatus::new(
            &basic_config,
            &advanced_config.networking.java.motd,
            advanced_config.networking.java.max_players,
        ));
        let defaultgamemode = std::sync::Mutex::new(DefaultGamemode {
            gamemode: basic_config.default_gamemode,
        });
        let players_dir = world_path.join("players");
        let player_data_storage = ServerPlayerData::new(
            players_dir.join("data"),
            advanced_config.player_data.save_player_data,
        );
        let advancement_manager = Arc::new(AdvancementManager::new(
            players_dir.clone(),
            advanced_config.advancement.enabled,
            advanced_config.advancement.save_advancements,
        ));
        let white_list = AtomicBool::new(basic_config.white_list);
        let idle_timeout = basic_config.player_idle_timeout;

        let tick_rate_manager = Arc::new(ServerTickRateManager::new(basic_config.tps));

        let dimensions = {
            let mut dimensions = vec![Dimension::OVERWORLD];
            if basic_config.allow_nether {
                dimensions.push(Dimension::THE_NETHER);
            }
            if basic_config.allow_end {
                dimensions.push(Dimension::THE_END);
            }
            dimensions
        };
        info!(
            "Enabled dimensions: {:?}",
            dimensions
                .iter()
                .map(|d| d.minecraft_name)
                .collect::<Vec<_>>()
        );

        let management_settings = Arc::new(crate::net::management::hub::ManagementSettings::new(
            &basic_config,
            &advanced_config,
            &advanced_config.networking.management,
        ));
        let management_hub = Arc::new(crate::net::management::hub::ManagementHub::new(
            management_settings,
        ));

        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let simulation_pool = Arc::new(
            SimulationPool::new(cpus)
                .map_err(|e| WorldInfoError::IoError(std::io::Error::other(e)))?,
        );
        let compute_threads = (cpus / 2).clamp(2, 8);
        let compute_pool = Arc::new(
            rayon::ThreadPoolBuilder::new()
                .num_threads(compute_threads)
                .thread_name(|i| format!("Compute-{i}"))
                .build()
                .map_err(|e| WorldInfoError::IoError(std::io::Error::other(e)))?,
        );

        if advanced_config.networking.has_account_ids() {
            vanilla_data
                .user_cache
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .forget_offline_ids();
        }

        let server = Self {
            basic_config: basic_config.into(),
            advanced_config: advanced_config.into(),
            telemetry_config: telemetry_config.into(),
            settings_file: std::sync::OnceLock::new(),
            settings_to_keep: std::sync::Mutex::default(),
            settings_writer: std::sync::Mutex::default(),
            telemetry_sessions: crate::telemetry::TelemetrySessionTracker::default(),
            data: vanilla_data,
            plugin_manager: Arc::new(PluginManager::new(plugin_loaders)),
            permission_manager,
            container_id: 0.into(),
            recipe_manager: Arc::new(recipe::RecipeManager::new()),
            datapack_manager: Arc::new(crate::data::datapack::DatapackManager::new()),
            game_test_state: server_test_manager::GameTestServerState::default(),
            game_test_driver: server_test_manager::GameTestDriver::default(),
            enchantment_manager: Arc::new(enchantment::EnchantmentManager::new()),
            worlds: ArcSwap::from_pointee(vec![]),
            world_creation: std::sync::Mutex::default(),
            world_locks: std::sync::Mutex::new(vec![world_lock]),
            metadata_save: std::sync::Mutex::default(),
            dimensions,
            command_dispatcher,
            chunk_cache: Arc::default(),
            plugin_runtime: std::sync::OnceLock::new(),
            block_registry: block_registry.clone(),
            item_registry: super::item::items::default_registry(),
            key_store: OnceCell::new(),
            bedrock_oidc_keys: Arc::new(OnceCell::new()),
            listing,
            branding: CachedBranding::new(),
            bossbars: std::sync::Mutex::new(CustomBossbars::load(&world_path)),
            scoreboard: Arc::new(SharedScoreboard::load(&world_path)),
            players: ArcSwap::default(),
            sessions: watch::Sender::default(),
            map_manager: Arc::new(MapManager::new(
                world_path.clone(),
                level_info.load().map_id,
            )),
            defaultgamemode,
            player_data_storage,
            command_storage: CommandStorage::load(&world_path),
            stopwatches: std::sync::Mutex::new(Stopwatches::load(&world_path)),
            random_sequences: std::sync::Mutex::new(
                crate::world::random_sequences::RandomSequences::new(),
            ),
            advancement_manager,
            white_list,
            tick_rate_manager,
            tick_times_nanos: std::sync::Mutex::new([0; 100]),
            aggregated_tick_times_nanos: AtomicI64::new(0),
            tick_count: AtomicI32::new(0),
            debug_profiler: debug_profiler::DebugProfiler::new(),
            perf_profiler: perf_profiler::PerfProfiler::default(),
            tasks: TaskTracker::new(),
            ticking: watch::Sender::default(),
            ticks_ended: OnceCell::new(),
            stop_token: crate::STOP_INTERRUPT.child_token(),
            admission_closed: std::sync::RwLock::new(false),
            runtime: tokio::runtime::Handle::current(),
            simulation_pool,
            pending_slots: Arc::default(),
            gate: Arc::default(),
            ticks_in_order: AtomicBool::new(false),
            region_threads: std::sync::OnceLock::new(),
            status_bars: status::StatusBars::default(),
            autosaving: AtomicBool::new(false),
            compute_pool,
            scheduled_functions: Arc::new(ScheduledFunctionQueue::load(&world_path)),
            command_queue: command_queue::CommandQueue::default(),
            functions_wait: AtomicBool::new(false),
            last_profile_command: std::sync::Mutex::default(),
            server_guid: rand::random(),
            player_idle_timeout: AtomicI32::new(idle_timeout),
            mojang_public_keys: ArcSwap::from_pointee(Vec::new()),
            world_info_writer: Arc::new(AnvilLevelInfo),
            level_info,
            management_hub,
            available_update: std::sync::OnceLock::new(),
        };
        let server = Arc::new(server);

        // Fetch / generate keys in background tasks to avoid blocking startup
        let server_clone = server.clone();
        server.spawn_task(async move {
            server_clone.get_or_init_key_store().await;
        });

        if server.basic_config.allow_chat_reports {
            let server_clone = server.clone();
            server.spawn_expendable("the request for the chat keys", async move {
                let auth_config = server_clone
                    .advanced_config
                    .networking
                    .java
                    .authentication
                    .clone();
                let keys = fetch_mojang_public_keys(&auth_config)
                    .await
                    .unwrap_or_else(|e| {
                        error!("Failed to fetch Mojang keys: {e}");
                        Vec::new()
                    });
                server_clone.mojang_public_keys.store(Arc::new(keys));
            });
        }

        let bedrock = &server.advanced_config.networking.bedrock;
        if bedrock.enabled && bedrock.online_mode && bedrock.authentication.enabled {
            let server_clone = server.clone();
            server.spawn_expendable("the request for the login keys", async move {
                let auth = server_clone
                    .advanced_config
                    .networking
                    .bedrock
                    .authentication
                    .clone();
                let keys = match pumpkin_auth::jwt::fetch_oidc_jwks(
                    auth.url.as_deref(),
                    auth.connect_timeout,
                    auth.read_timeout,
                )
                .await
                {
                    Ok(keys) => keys,
                    Err(error) => {
                        error!("Failed to fetch Bedrock OIDC keys: {error}");
                        (String::new(), pumpkin_auth::jwt::Jwks { keys: Vec::new() })
                    }
                };
                let _ = server_clone.bedrock_oidc_keys.set(keys);
            });
        }

        let level_data = server.level_info.load_full();
        let mut dimension_definitions = std::collections::HashMap::new();
        server.datapack_manager.load_all_with_dimensions(
            &world_path,
            &level_data.data_packs.enabled,
            &server.recipe_manager,
            Some(&mut dimension_definitions),
        );
        let dimensions = DatapackManager::resolve_dimensions(
            level_data.world_gen_settings.dimensions.clone(),
            dimension_definitions,
            &server.dimensions,
        )?;

        let mut worlds_vec = Vec::new();
        for dim in &server.dimensions {
            info!("Loading {}", dim.minecraft_name);
            let config = Arc::new(server.advanced_config.world.clone());
            let dim = server
                .datapack_manager
                .with_dimension_type_attributes(dim.clone());
            let void = server
                .is_void_world(&world_path, &dim)
                .then(Generator::void);
            let generator = void.as_ref().or_else(|| {
                dimensions
                    .get(dim.minecraft_name)
                    .map(|definition| &definition.generator)
            });
            let level = Level::from_root_folder_with_generator(
                &config,
                world_path.clone(),
                seed,
                dim.clone(),
                generator,
            )
            .map_err(|err| match err {
                pumpkin_world::chunk::io::converter::ChunkConversionError::Read(
                    pumpkin_world::chunk::ChunkReadingError::ParsingError(
                        pumpkin_world::chunk::ChunkParsingError::UnsupportedDataVersion(version),
                    ),
                ) => WorldInfoError::UnsupportedDataVersion(version),
                pumpkin_world::chunk::io::converter::ChunkConversionError::Io(err) => {
                    WorldInfoError::IoError(err)
                }
                other => WorldInfoError::DeserializationError(other.to_string()),
            })?;
            let mut world = World::load(
                level.clone(),
                server.level_info.clone(),
                dim,
                block_registry.clone(),
                Arc::downgrade(&server),
            );
            world.keep_id_apart(&worlds_vec);
            let world = Arc::new(world);
            let portal: Arc<dyn WorldPortalExt> = Arc::new(WorldPortal(world.clone()));
            level.world_portal.store(Arc::new(Some(portal)));
            world.attach_level_hooks();
            worlds_vec.push(world);
        }

        // TODO: Refactor startup to share the resolved Overworld generator with these callbacks
        // while keeping world publication after them. Until then, Nether and End callbacks can
        // see the saved generator's flatness when a datapack overrides the Overworld.
        for world in &worlds_vec {
            let mut world_init_event =
                crate::plugin::api::events::world::world_init::WorldInitEvent::new(world.clone());
            world_init_event = server.plugin_manager.fire(&server, world_init_event).await;

            let mut world_load_event =
                crate::plugin::api::events::world::world_load::WorldLoadEvent::new(world.clone());
            world_load_event = server.plugin_manager.fire(&server, world_load_event).await;
        }

        server.worlds.store(Arc::new(worlds_vec));

        info!("All worlds loaded successfully.");
        Ok(server)
    }

    /// The last steps of a start, which need all worlds. The functions of the data packs come
    /// after the spawn point, as they may move it.
    pub async fn finish_loading(self: &Arc<Self>) {
        self.choose_initial_spawn().await;
        let source = crate::command::CommandSender::Console.into_source(self);
        let _ = self
            .datapack_manager
            .execute_function(self, &source, "#minecraft:load");
    }

    /// Gives a new main world its spawn point.
    async fn choose_initial_spawn(&self) {
        if !self.level_info.load().spawn_is_open {
            return;
        }
        let world = self.get_world_from_dimension(&Dimension::OVERWORLD);
        let spawn = world.find_initial_spawn().await;
        self.level_info.rcu(|current| {
            let mut info = (**current).clone();
            info.spawn_is_open = false;
            info.spawn_x = spawn.0.x;
            info.spawn_y = spawn.0.y;
            info.spawn_z = spawn.0.z;
            info
        });
        if let Err(error) = self.save_world_spawn(&world) {
            error!("Failed to save the spawn point: {error}");
        }
    }

    /// Spawns a task associated with this server. All tasks spawned with this method are awaited
    /// when the server stops. This means tasks should complete in a reasonable (no looping) amount of time.
    pub fn spawn_task<F>(&self, task: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.tasks.spawn_on(task, &self.runtime)
    }

    /// Like [`Self::spawn_task`], for work that the server can do without. A panic ends only it.
    /// Not for a save or a change of the world, which nobody would finish then.
    pub(crate) fn spawn_expendable(
        &self,
        what: &'static str,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> JoinHandle<()> {
        self.spawn_task(async move {
            let _ = contain_future(what, work).await;
        })
    }

    /// Runs the command of a player in the tick that handles the packet, as vanilla does.
    pub(crate) fn run_player_command(
        self: &Arc<Self>,
        player: &Arc<Player>,
        command: impl Future<Output = ()>,
    ) {
        let _limits = ExemptionScope::suspend();
        let command = player.contained("a command", command);
        PluginManager::block_on_dispatch(self, std::pin::pin!(command));
    }

    /// Finds the loaded dimension without falling back to the default world.
    pub fn get_loaded_world(&self, dimension: &Dimension) -> Option<Arc<World>> {
        self.loaded_world_named(dimension.minecraft_name)
    }

    /// Leaves out a world that nobody can enter now.
    pub(crate) fn loaded_world_named(&self, dimension_name: &str) -> Option<Arc<World>> {
        self.worlds
            .load()
            .iter()
            .find(|world| world.dimension.minecraft_name == dimension_name && world.is_open())
            .cloned()
    }

    pub fn get_world_from_dimension(&self, dimension: &Dimension) -> Arc<World> {
        self.world_for_dimension_name(dimension.minecraft_name)
    }

    fn world_for_dimension_name(&self, name: &str) -> Arc<World> {
        self.loaded_world_named(name)
            .or_else(|| self.worlds.load().first().cloned())
            .unwrap_or_else(|| {
                error!("No default world exists");
                std::process::exit(1);
            })
    }

    /// Returns the world of `world.spawn_world`, or else the one holding the shared world spawn,
    /// falling back to the overworld.
    pub fn find_respawn_dimension(&self) -> Arc<World> {
        self.configured_spawn_world()
            .or_else(|| self.loaded_world_named(&self.level_info.load().spawn_dimension))
            .unwrap_or_else(|| self.get_world_from_dimension(&Dimension::OVERWORLD))
    }

    /// Creates or returns the world. Fails while a world of that name is still unloading.
    pub fn create_world(
        self: &Arc<Self>,
        name: String,
        dimension: Dimension,
    ) -> Result<Arc<World>, String> {
        self.try_create_world_with_seed(name, dimension, None)
    }

    /// The info in the folder, or that of a new world and `true`.
    fn saved_or_new_info(
        &self,
        path: &Path,
        seed: Option<i64>,
    ) -> Result<(Arc<ArcSwap<LevelData>>, bool), String> {
        if let Some(info) = self.level_info_for_root(path)? {
            let saved = info.load().world_gen_settings.seed;
            if let Some(custom_seed) = seed
                && saved != custom_seed
            {
                warn!(
                    "Ignoring conflicting custom seed {custom_seed} for world at {}; keeping persisted seed {saved}",
                    path.display()
                );
            }
            return Ok((info, false));
        }
        let primary = self.level_info.load();
        let mut info = LevelData::default(Seed(primary.world_gen_settings.seed as u64));
        let is_new = !holds_a_world(path);
        info.difficulty = primary.difficulty;
        if let Some(custom_seed) = seed {
            if is_new {
                info.world_gen_settings
                    .clone_from(&primary.world_gen_settings);
                info.world_gen_settings.seed = custom_seed;
                pumpkin_world::world_info::data_files::write_world_gen_settings(
                    path,
                    &info.world_gen_settings,
                    primary.data_version,
                )
                .map_err(|err| {
                    format!(
                        "failed to persist custom seed for {}: {err}",
                        path.display()
                    )
                })?;
            } else {
                warn!(
                    "Ignoring custom seed {custom_seed} for existing world at {}; keeping server seed {}",
                    path.display(),
                    primary.world_gen_settings.seed
                );
            }
        }
        if is_new {
            // Its chunks may be saved long before the rest, and are worth nothing without the seed.
            self.world_info_writer
                .write_world_info(&info, path)
                .map_err(|err| err.to_string())?;
        }
        Ok((Arc::new(ArcSwap::from_pointee(info)), is_new))
    }

    pub fn try_create_world_with_seed(
        self: &Arc<Self>,
        name: String,
        dimension: Dimension,
        seed: Option<i64>,
    ) -> Result<Arc<World>, String> {
        let name = PathBuf::from(name);
        let world = {
            let _creating = self.lock_world_creation();
            let path = world_storage_path(&self.basic_config.get_world_path(), &name)
                .ok_or_else(|| format!("invalid world name '{}'", name.display()))?;
            if let Some(world) = self.find_world(&path, &dimension) {
                if world.is_unloading() {
                    return Err(format!("world '{}' is still unloading", name.display()));
                }
                if !world.is_open() {
                    return Err(format!("world '{}' is still being loaded", name.display()));
                }
                return Ok(world);
            }
            if self.is_listed_world(&path) {
                if !path.exists() || is_new_world(&path) {
                    return Err(format!(
                        "{EXTRA_WORLDS} has '{}' in it, but its files are missing. `/phynix worlds forget` makes room for a new one",
                        name.display()
                    ));
                }
                self.check_seed(&path, &dimension)?;
            }
            let lock = self.lock_world_folder(&path)?;
            let (info, is_new) = self.saved_or_new_info(&path, seed)?;
            let seed = info.load().world_gen_settings.seed;
            let dimension = self
                .datapack_manager
                .with_dimension_type_attributes(dimension);
            let config = &self.advanced_config.world;
            let level = if self.is_void_world(&path, &dimension) {
                let void = Generator::void();
                Level::from_root_folder_with_generator(
                    config,
                    path,
                    seed,
                    dimension.clone(),
                    Some(&void),
                )
                .map_err(std::io::Error::other)
            } else {
                Level::from_root_folder(config, path, seed, dimension.clone())
            }
            .map_err(|err| format!("failed to open world storage: {err}"))?;
            if is_new {
                let spawn = level.world_gen.load().find_spawn_position();
                info.rcu(|info| {
                    let mut info = (**info).clone();
                    dimension
                        .minecraft_name
                        .clone_into(&mut info.spawn_dimension);
                    info.spawn_x = spawn.0.x;
                    info.spawn_y = spawn.0.y;
                    info.spawn_z = spawn.0.z;
                    info
                });
                if let Err(error) = self
                    .world_info_writer
                    .write_world_info(&info.load(), &level.level_folder.root_folder)
                {
                    warn!("Failed to save the spawn of {}: {error}", name.display());
                }
            }
            self.publish_world(level, dimension, info, lock)
        };
        self.fire_world_init(&world)?;
        Ok(world)
    }

    /// Creates a world with a worker using the saved generator and seed, if present.
    ///
    /// An explicit seed overrides the saved seed. A loaded world cannot be replaced.
    pub fn create_world_with_generator(
        self: &Arc<Self>,
        name: String,
        dimension: Dimension,
        seed_override: Option<i64>,
        build_generator: impl FnOnce(&WorldGenerator) -> Result<Arc<WorldGenerator>, String>,
    ) -> Result<Arc<World>, String> {
        let name = PathBuf::from(name);
        let world = {
            let _creating = self.lock_world_creation();
            let path = world_storage_path(&self.basic_config.get_world_path(), &name)
                .ok_or_else(|| format!("invalid world name '{}'", name.display()))?;
            if self.find_world(&path, &dimension).is_some() {
                return Err(format!("world '{}' is already loaded", name.display()));
            }
            if seed_override.is_none() && self.is_listed_world(&path) {
                self.check_seed(&path, &dimension)?;
            }
            // A folder that is not there holds nothing to protect, and a failing worker creates none.
            let lock = if path.exists() {
                Some(self.lock_world_folder(&path)?)
            } else {
                None
            };
            let dimension = self
                .datapack_manager
                .with_dimension_type_attributes(dimension);
            let existing = self.level_info_for_root(&path)?;
            let saved = existing.as_ref().map(|info| info.load_full());
            let seed = seed_override
                .or_else(|| saved.as_ref().map(|info| info.world_gen_settings.seed))
                .unwrap_or_else(|| self.level_info.load().world_gen_settings.seed);
            let changing_seed = saved
                .as_ref()
                .is_some_and(|info| info.world_gen_settings.seed != seed);
            if changing_seed
                && self
                    .worlds
                    .load()
                    .iter()
                    .any(|world| same_folder(&world.level.level_folder.root_folder, &path))
            {
                return Err("cannot change the seed while another dimension is loaded".into());
            }
            let generator = saved
                .as_ref()
                .and_then(|info| {
                    info.world_gen_settings
                        .dimensions
                        .get(dimension.minecraft_name)
                })
                .map(|settings| &settings.generator);
            let default_generator =
                Level::configured_generator(Seed(seed as u64), dimension.clone(), generator);
            let world_gen = build_generator(&default_generator)?;
            if world_gen.dimension().minecraft_name != dimension.minecraft_name {
                return Err("worker generator dimension mismatch".into());
            }
            let lock = match lock {
                Some(lock) => lock,
                None => self.lock_world_folder(&path)?,
            };
            let initialize = existing.is_none() && !holds_a_world(&path);
            let folder = LevelFolder::open(path, &dimension, &self.advanced_config.world.chunk)
                .map_err(|err| format!("failed to open world storage: {err}"))?;
            let info = if let Some(info) = existing {
                if changing_seed {
                    let mut updated = (**info.load()).clone();
                    updated.world_gen_settings.seed = seed;
                    AnvilLevelInfo::write_seed(&updated, &folder.root_folder)
                        .map_err(|err| err.to_string())?;
                    info.store(Arc::new(updated));
                }
                info
            } else {
                let mut info = LevelData::default(Seed(seed as u64));
                info.difficulty = self.level_info.load().difficulty;
                if initialize {
                    let spawn = world_gen.find_spawn_position();
                    info.spawn_dimension = dimension.minecraft_name.to_string();
                    info.spawn_x = spawn.0.x;
                    info.spawn_y = spawn.0.y;
                    info.spawn_z = spawn.0.z;
                    self.world_info_writer
                        .write_world_info(&info, &folder.root_folder)
                        .map_err(|err| err.to_string())?;
                }
                Arc::new(ArcSwap::from_pointee(info))
            };
            let level = Level::from_folder_with_world_generator(
                &self.advanced_config.world,
                folder,
                world_gen,
            );
            self.publish_world(level, dimension, info, lock)
        };
        self.fire_world_init(&world)?;
        Ok(world)
    }

    fn lock_world_creation(&self) -> std::sync::MutexGuard<'_, ()> {
        self.world_creation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn world_locks(&self) -> std::sync::MutexGuard<'_, Vec<Arc<DirectoryLock>>> {
        self.world_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Locks the folder of a world, or shares the lock of the loaded worlds in it.
    fn lock_world_folder(&self, path: &Path) -> Result<Arc<DirectoryLock>, String> {
        let locks = self.world_locks();
        if let Some(lock) = locks.iter().find(|lock| same_folder(lock.folder(), path)) {
            return Ok(lock.clone());
        }
        DirectoryLock::create(path)
            .map(Arc::new)
            .map_err(|err| err.to_string())
    }

    // Dimensions share level.dat, but each has its own chunk storage.
    fn level_info_for_root(&self, path: &Path) -> Result<Option<Arc<ArcSwap<LevelData>>>, String> {
        if let Some(world) = self
            .worlds
            .load()
            .iter()
            .find(|world| same_folder(&world.level.level_folder.root_folder, path))
        {
            return Ok(Some(world.folder_info.clone()));
        }
        let info = match AnvilLevelInfo.read_world_info(path) {
            Ok(info) => info,
            Err(WorldInfoError::InfoNotFound) => {
                let Some(settings) = read_world_gen_settings(path) else {
                    if has_world_gen_settings(path) {
                        return Err(format!("the saved seed in {} is damaged", path.display()));
                    }
                    return Ok(None);
                };
                let mut info = LevelData::default(Seed(settings.seed as u64));
                info.world_gen_settings = settings;
                info.difficulty = self.level_info.load().difficulty;
                adopt_dimension_rules(path, &info).map_err(|err| err.to_string())?;
                info
            }
            Err(err) => {
                return Err(format!(
                    "failed to read level.dat in {}: {err}",
                    path.display()
                ));
            }
        };
        Ok(Some(Arc::new(ArcSwap::from_pointee(info))))
    }

    fn find_world(&self, path: &Path, dimension: &Dimension) -> Option<Arc<World>> {
        let folder = Level::dimension_folder(path, dimension);
        self.worlds
            .load()
            .iter()
            .find(|world| same_folder(&world.level.level_folder.dim_folder, &folder))
            .cloned()
    }

    /// Publishes a world under the creation lock. Fire `WorldInitEvent` after releasing it.
    fn publish_world(
        self: &Arc<Self>,
        level: Arc<Level>,
        dimension: Dimension,
        l_info: Arc<ArcSwap<LevelData>>,
        lock: Arc<DirectoryLock>,
    ) -> Arc<World> {
        let registry = self.block_registry.clone();
        let weak = Arc::downgrade(self);
        self.note_times(&l_info);
        let mut world = World::load(level, l_info, dimension, registry, weak);
        world.keep_id_apart(&self.worlds.load());
        if let Some(sibling) = self
            .worlds
            .load()
            .iter()
            .find(|other| Arc::ptr_eq(&other.folder_info, &world.folder_info))
        {
            world.metadata_save = sibling.metadata_save.clone();
        }
        if let Some(first) = self.worlds.load().first() {
            // `/save-off` is for all worlds.
            let is_held = first.level.writes_held.load(Ordering::Relaxed);
            world.level.writes_held.store(is_held, Ordering::Relaxed);
        }
        let world = Arc::new(world);
        let portal: Arc<dyn WorldPortalExt> = Arc::new(WorldPortal(world.clone()));
        world.level.world_portal.store(Arc::new(Some(portal)));
        world.attach_level_hooks();
        self.world_locks().push(lock);
        // Until `fire_world_init` is done.
        world.regions.initializing.store(true, Ordering::Release);
        // Before the server tick sees the world, which must not tick a whole one.
        if let Some(threads) = self.region_threads.get() {
            threads.attach(&world);
        }
        self.worlds.rcu(|worlds| {
            let mut new_worlds = (**worlds).clone();
            new_worlds.push(world.clone());
            new_worlds
        });
        world
    }

    /// Lets the regions of all worlds tick on their own threads, as configured. Call it before
    /// the first server tick.
    pub(crate) fn start_regions(&self) -> std::io::Result<()> {
        let config = &self.advanced_config.region_threading;
        let needs_threads = config.enabled || !config.whole_worlds.is_empty();
        if !needs_threads || self.region_threads.get().is_some() {
            return Ok(());
        }
        let threads = Arc::new(RegionThreads::new(config, self.gate.clone())?);
        if threads.splits_worlds() {
            info!("Ticking regions on {} threads", threads.thread_count());
        }
        // A world that is created meanwhile must not be missed.
        let _creating = self.lock_world_creation();
        let worlds = self.worlds.load();
        for world in worlds.iter() {
            threads.attach(world);
        }
        threads.warn_about_unknown_worlds(&worlds);
        threads.watch()?;
        let _ = self.region_threads.set(threads);
        Ok(())
    }

    /// Waits for the running region ticks and starts no new ones.
    pub(crate) fn stop_regions(&self) {
        if let Some(threads) = self.region_threads.get() {
            threads.stop();
        }
    }

    /// Keeps every region from ticking until the guard is dropped, for commands that read
    /// something and write it back later.
    ///
    /// Only for the server tick. A plugin call must not wait here: a running region tick can
    /// wait for that call. The error names the ticks that did not end in time.
    pub(crate) fn pause_regions(&self) -> Result<Pause, String> {
        self.gate
            .pause_within(gate::PAUSE_LIMIT)
            .map_err(|err| self.describe_stop_error(err))
    }

    /// Like [`Self::pause_regions`], for the functions of datapacks. They have to wait for the
    /// next tick if this is `None`.
    pub(crate) fn pause_for_functions(&self) -> Option<Pause> {
        match self.pause_regions() {
            Ok(pause) => {
                self.functions_wait.store(false, Ordering::Relaxed);
                Some(pause)
            }
            Err(err) => {
                if !self.functions_wait.swap(true, Ordering::Relaxed) {
                    warn!("The functions of datapacks have to wait, {err}");
                }
                None
            }
        }
    }

    /// Waits for a thread that may call [`Self::stop_others`]. The tick of this thread, if it has
    /// one, stands still meanwhile.
    pub fn parked<R>(&self, wait: impl FnOnce() -> R) -> R {
        self.gate.parked(wait)
    }

    /// Stops every tick except the one that waits for this thread, until the guard is dropped.
    /// A thread that ticks wait for calls it before it changes something of another region.
    ///
    /// Works only with [`Self::tick_in_order`], and never wait for the end of the server with the
    /// guard. The error names the ticks that did not stop in time. Nothing may be changed then.
    pub fn stop_others(&self) -> Result<Stopped, String> {
        self.gate
            .stop_others()
            .map_err(|err| self.describe_stop_error(err))
    }

    fn describe_stop_error(&self, err: StopError) -> String {
        match err {
            StopError::InRegion | StopError::Taken => err.to_string(),
            StopError::StillRunning(ticks) => {
                let names = ticks.into_iter().map(|id| match self.region_threads() {
                    Some(threads) if id != gate::SERVER_TICK => threads.describe(id),
                    _ => "the server tick".to_owned(),
                });
                format!("still running: {}", names.collect::<Vec<_>>().join("; "))
            }
        }
    }

    /// From now on, everything in a tick that can fire an event happens on the thread of the tick
    /// and in order. For plugins that know only one thread. Call it before they get events.
    pub fn tick_in_order(&self) {
        self.ticks_in_order.store(true, Ordering::Release);
    }

    pub(crate) fn ticks_in_order(&self) -> bool {
        self.ticks_in_order.load(Ordering::Acquire)
    }

    /// Adds the ticks that the server tick dropped to the age of the split worlds. Their regions
    /// went on in the meantime.
    pub(crate) fn age_worlds(&self, ticks: i64) {
        if self.tick_rate_manager.is_frozen() {
            return;
        }
        let worlds = self.worlds.load();
        for world in worlds.iter().filter(|world| world.regions.is_split()) {
            world
                .regions
                .dropped_ticks
                .fetch_add(ticks, Ordering::Relaxed);
        }
    }

    pub(crate) fn region_threads(&self) -> Option<&Arc<RegionThreads>> {
        self.region_threads.get()
    }

    /// Whether the worlds are split into regions. Whole worlds can have their threads without
    /// that.
    pub(crate) fn splits_worlds(&self) -> bool {
        self.region_threads()
            .is_some_and(|threads| threads.splits_worlds())
    }

    /// Opens a new world once the plugins know it, or takes it off again.
    fn fire_world_init(self: &Arc<Self>, world: &Arc<World>) -> Result<(), String> {
        let event =
            crate::plugin::api::events::world::world_init::WorldInitEvent::new(world.clone());
        if let Some(problem) = self.plugin_manager.fire_blocking(self, event).problem {
            world.unloading.store(true, Ordering::SeqCst);
            let (server, world) = (self.clone(), world.clone());
            // A plugin that waits for this call can be what the end of the world waits for.
            self.spawn_task(async move {
                world.end_ticks().await;
                server.finish_unload(&world).await;
            });
            return Err(problem);
        }
        world.regions.initializing.store(false, Ordering::Release);
        if let Some(threads) = self.region_threads() {
            threads.wake_all();
        }
        Ok(())
    }

    /// Finds loaded worlds by storage path, dimension, or an unambiguous short name.
    #[must_use]
    pub fn get_world_by_name(&self, name: &str) -> Option<Arc<World>> {
        let worlds = self.worlds.load();
        let loaded = || worlds.iter().filter(|world| !world.is_unloading());
        if let Some(world) = loaded().find(|world| world.dimension.minecraft_name == name) {
            return Some(Arc::clone(world));
        }
        if let Some(path) = world_storage_path(&self.basic_config.get_world_path(), Path::new(name))
            && let Some(world) = loaded().find(|world| world.level.level_folder.root_folder == path)
        {
            return Some(Arc::clone(world));
        }
        let mut matching = loaded().filter(|world| world.get_world_name() == name);
        let first = matching.next()?;
        matching
            .all(|world| {
                world.level.level_folder.root_folder == first.level.level_folder.root_folder
            })
            .then(|| Arc::clone(first))
    }

    /// A name for people. The dimensions of the main world are called by the dimension alone.
    #[must_use]
    pub fn name_of_world(&self, world: &Arc<World>) -> String {
        let short = world.get_world_name();
        let dimension = world.dimension.minecraft_name;
        if world.dimension == Dimension::OVERWORLD {
            short.to_string()
        } else if world.level.level_folder.root_folder == self.basic_config.get_world_path() {
            dimension.to_string()
        } else {
            format!("{short} {}", dimension.trim_start_matches("minecraft:"))
        }
    }

    /// The dimensions of a world that are saved, whether it is loaded or not. An error if no new
    /// world can be called that either.
    pub(crate) fn saved_dimensions(&self, name: &str) -> Result<Vec<Dimension>, String> {
        let path = world_storage_path(&self.basic_config.get_world_path(), Path::new(name))
            .ok_or_else(|| "A world can't be called that.".to_string())?;
        let saved = extra_worlds::dimensions_in(&path);
        if saved.is_empty() && path.exists() {
            return Err(format!("The folder {name} has something else in it."));
        }
        Ok(saved)
    }

    /// Saves a world and takes it off the server.
    ///
    /// Returns before that is done if the world does not end its tick, as that tick
    /// can wait for the plugin call this runs in, or if another call is at it already. The world
    /// cannot be found or entered any more then, and creating it again fails until it is gone.
    pub async fn unload_world(self: &Arc<Self>, name: &str) -> Result<(), String> {
        let world = self
            .get_world_by_name(name)
            .ok_or_else(|| format!("World '{name}' not found"))?;
        self.unload(world).await
    }

    /// Like [`Self::unload_world`], for a world that another one shares its name with.
    pub async fn unload(self: &Arc<Self>, world_to_unload: Arc<World>) -> Result<(), String> {
        let name = self.name_of_world(&world_to_unload);
        let worlds = self.worlds.load();

        if let Some(first_world) = worlds.first()
            && Arc::ptr_eq(first_world, &world_to_unload)
        {
            return Err("Cannot unload the primary/default world".to_string());
        }

        if world_to_unload.regions.initializing.load(Ordering::Acquire) {
            return Err(format!("World '{name}' is still being loaded"));
        }
        let check_empty = || {
            let player_count = world_to_unload.visitors();
            if player_count == 0 {
                return Ok(());
            }
            Err(format!(
                "Cannot unload world '{name}': {player_count} players are still in this world"
            ))
        };
        check_empty()?;

        // A live unload can be requested from inside an arena callback. Leave
        // the world usable if the final snapshot cannot be taken yet.
        world_to_unload
            .save_for_shutdown()
            .await
            .map_err(|err| format!("Cannot unload world '{name}': {err}"))?;
        let chunks = world_to_unload.level.request_save();
        let chunks = world_to_unload.level.finish_save(chunks);
        // The caller can be what the save waits for, so this doesn't wait for ever.
        if let Ok(Err(err)) = tokio::time::timeout(UNLOAD_SAVE_WAIT, chunks).await
            && !world_to_unload.is_unloading()
        {
            return Err(format!("Cannot unload world '{name}': {err}"));
        }
        if world_to_unload.unloading.swap(true, Ordering::SeqCst) {
            // Another call for the same world ends it.
            return Ok(());
        }
        // Somebody can have entered during the save.
        if let Err(err) = check_empty() {
            world_to_unload.unloading.store(false, Ordering::Release);
            return Err(err);
        }
        let stopped = Arc::new(AtomicBool::new(false));
        // Runs here as long as it can, so that the unload handlers of a plugin that waits for this
        // call count as part of the call.
        let unload = Unstoppable {
            server: self.clone(),
            work: Some(Box::pin({
                let (server, stopped) = (self.clone(), stopped.clone());
                async move {
                    world_to_unload.end_ticks().await;
                    stopped.store(true, Ordering::Release);
                    server.finish_unload(&world_to_unload).await;
                }
            })),
        };
        let hangs = async {
            tokio::time::sleep(UNLOAD_GRACE).await;
            if stopped.load(Ordering::Acquire) {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            () = unload => {}
            () = hangs => {}
        }
        Ok(())
    }

    /// Waits until a world that is being unloaded is gone, so that it can be created again. Gives
    /// up after a while, as the caller can be what the world waits for.
    pub async fn wait_for_unload(&self, name: &str, dimension: &Dimension) {
        let Some(path) = world_storage_path(&self.basic_config.get_world_path(), Path::new(name))
        else {
            return;
        };
        if let Some(world) = self.find_world(&path, dimension) {
            self.wait_until_gone(&world).await;
        }
    }

    /// Like [`Self::wait_for_unload`]. Returns whether the world is gone.
    pub(crate) async fn wait_until_gone(&self, world: &Arc<World>) -> bool {
        let loaded = || {
            let worlds = self.worlds.load();
            worlds.iter().any(|other| Arc::ptr_eq(other, world))
        };
        let unloading = async {
            while loaded() && world.is_unloading() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = tokio::time::timeout(UNLOAD_WAIT, unloading).await;
        !loaded()
    }

    /// Saves and closes a world that does not tick any more.
    async fn finish_unload(&self, world: &Arc<World>) {
        // What plugins change now is saved too.
        world.unload().await;
        // The last ticks came after the first save. What they moved between an entity and a block
        // would be in the files twice or not at all.
        if let Err(err) = world.save_for_shutdown().await {
            write_failed(format_args!(
                "Failed to save {} again: {err}",
                world.get_world_name()
            ));
        }
        world.close_storage().await;
        self.note_times(&world.folder_info);
        // A plugin can still read chunks and open regions again.
        world.level.flush_all_regions().await;
        if let Err(err) = Self::save_world_rules(world).and(
            if Arc::ptr_eq(&world.folder_info, &self.level_info) {
                Ok(())
            } else {
                self.save_world_spawn(world)
            },
        ) {
            write_failed(format_args!(
                "Failed to save level.dat for {}: {err}",
                world.get_world_name()
            ));
        }
        // Break the Level-to-World reference after the last unload callback.
        world.level.world_portal.store(Arc::new(None));

        self.worlds.rcu(|w_list| {
            let mut new_list = (**w_list).clone();
            new_list.retain(|w| !Arc::ptr_eq(w, world));
            new_list
        });

        // The entry of the server itself comes first and stays.
        let root = &world.level.level_folder.root_folder;
        let mut locks = self.world_locks();
        if let Some(index) = locks
            .iter()
            .skip(1)
            .position(|lock| same_folder(lock.folder(), root))
        {
            locks.remove(index + 1);
        }
    }

    pub(crate) fn save_world_spawn(&self, world: &World) -> Result<(), WorldInfoError> {
        if Arc::ptr_eq(&world.folder_info, &self.level_info) {
            return self.save_world_info();
        }
        let _save = world
            .metadata_save
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let day_time = self.note_times(&world.folder_info);
        AnvilLevelInfo::write_spawn(
            &world.folder_info.load(),
            day_time,
            &world.level.level_folder.root_folder,
        )
    }

    /// Writes the game rules and the difficulty of a world that `level.dat` doesn't have.
    fn save_world_rules(world: &World) -> Result<(), WorldInfoError> {
        if world.dimension == Dimension::OVERWORLD {
            return Ok(());
        }
        let _save = world
            .metadata_save
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        world.level_info.load().write(
            &world.folder_info.load(),
            &world.level.level_folder.dim_folder,
        )
    }

    /// What `/bossbar`, `/schedule` and `/stopwatch` have made
    fn save_command_data(&self, world_path: &Path) -> Result<(), WorldInfoError> {
        let bars = self
            .bossbars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .to_nbt();
        let functions = self.scheduled_functions.to_nbt();
        let watches = self
            .stopwatches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .to_nbt();
        write_saved_data(world_path, custom_bossbar::SAVE_FILE, bars)
            .and(write_saved_data(
                world_path,
                scheduler::SAVE_FILE,
                functions,
            ))
            .and(write_saved_data(
                world_path,
                stopwatches::SAVE_FILE,
                watches,
            ))
    }

    fn save_all_world_info(&self) -> Result<(), WorldInfoError> {
        let mut result = self.save_world_info();
        let mut saved = std::collections::HashSet::new();
        saved.insert(Arc::as_ptr(&self.level_info));
        for world in self.worlds.load().iter() {
            if saved.insert(Arc::as_ptr(&world.folder_info)) {
                result = result.and(self.save_world_spawn(world));
            }
            result = result.and(Self::save_world_rules(world));
        }
        let world_path = self.basic_config.get_world_path();
        result
            .and(self.scoreboard.save(&world_path))
            .and(self.command_storage.save(&world_path))
            .and(self.save_command_data(&world_path))
    }

    /// Takes the times of the loaded worlds of a folder over into its level data. Returns the time
    /// of the day if the Overworld is one of them.
    fn note_times(&self, folder: &Arc<ArcSwap<LevelData>>) -> Option<i64> {
        let worlds = self.worlds.load();
        let of_folder = || {
            let worlds = worlds.iter();
            worlds.filter(|world| Arc::ptr_eq(&world.folder_info, folder))
        };
        let game_time = of_folder().map(|world| world.shared_world_age()).max();
        let day_time = of_folder()
            .find(|world| world.dimension == Dimension::OVERWORLD)
            .map(|world| world.get_time_of_day());
        folder.rcu(|info| {
            let mut info = (**info).clone();
            info.game_time = game_time.unwrap_or(info.game_time);
            info.day_time = day_time.unwrap_or(info.day_time);
            info
        });
        day_time
    }

    pub fn save_world_info(&self) -> Result<(), WorldInfoError> {
        let _save = self
            .metadata_save
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.note_times(&self.level_info);
        self.world_info_writer
            .write_world_info(&self.level_info.load(), &self.basic_config.get_world_path())
    }

    pub fn reload_datapacks(&self, server: &Arc<Self>) {
        let enabled_packs = self.level_info.load().data_packs.enabled.clone();
        let world_path = self.basic_config.get_world_path();
        self.datapack_manager
            .load_all(&world_path, &enabled_packs, &self.recipe_manager);
        self.datapack_manager.warn_about_broken_functions(server);

        let source = crate::command::CommandSender::Console.into_source(server);
        let _ = self
            .datapack_manager
            .execute_function(server, &source, "#minecraft:load");

        let dynamic_recipes = self.recipe_manager.get_dynamic_recipes_internal();
        for player in self.get_all_players() {
            if let crate::net::ClientPlatform::Java(java_client) = player.client.as_ref() {
                let add_packet = pumpkin_protocol::java::client::play::CRecipeBookAdd::new(
                    true,
                    &dynamic_recipes,
                );
                if let Ok(data) = java_client.serialize_packet(&add_packet) {
                    java_client.try_enqueue_packet(data);
                }
            }
        }
    }

    #[must_use]
    pub fn get_known_packs<'a>(
        &self,
        server_version: &'a str,
        loaded_packs: &'a [crate::data::datapack::LoadedDatapack],
    ) -> Vec<pumpkin_protocol::KnownPack<'a>> {
        self.datapack_manager
            .get_known_packs(self, server_version, loaded_packs)
    }

    #[must_use]
    pub fn get_enabled_features(&self) -> Vec<&'static str> {
        DatapackManager::get_enabled_features(self)
    }

    #[must_use]
    pub fn is_feature_enabled(&self, feature: &str) -> bool {
        DatapackManager::is_feature_enabled(self, feature)
    }

    pub async fn save_all(&self) -> Result<(), String> {
        self.save_with(&self.worlds.load_full()).await
    }

    /// Saves the players and what all worlds share, and of the worlds only these.
    async fn save_with(&self, worlds: &[Arc<World>]) -> Result<(), String> {
        self.management_hub.broadcast_server_saving();

        let mut result = Ok(());
        if let Err(err) = self.save_all_world_info() {
            error!("Failed to save world info: {err}");
            result = result.and(Err(format!("Failed to save world info: {err}")));
        }

        let map_manager = self.map_manager.clone();
        match tokio::task::spawn_blocking(move || map_manager.save_all()).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                error!("Failed to save maps: {err}");
                result = result.and(Err(format!("Failed to save maps: {err}")));
            }
            Err(err) => {
                error!("Failed to join map save task: {err}");
                result = result.and(Err(format!("Failed to join map save task: {err}")));
            }
        }

        // Both take their snapshots before they wait for a file, so they fit together.
        let players = self.player_data_storage.save_in_background(self);
        let saves = worlds.iter().map(World::save);
        for saved in futures::future::join_all(saves).await {
            if let Err(err) = saved {
                error!("{err}");
                result = result.and(Err(err));
            }
        }

        match players.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                result = result.and(Err(format!("Failed to save player data: {err}")));
            }
            Err(err) => {
                error!("Failed to join player save task: {err}");
                result = result.and(Err(format!("Failed to join player save task: {err}")));
            }
        }

        if let Err(err) = self
            .advancement_manager
            .save_all_players(&self.get_all_players())
            .await
        {
            error!("Failed to save player advancements: {err}");
            result = result.and(Err(format!("Failed to save player advancements: {err}")));
        }

        if result.is_ok() {
            self.management_hub.broadcast_server_saved();
        }

        result
    }

    /// The loaded world that player data means. `extra_world` is [`World::extra_world_name`].
    pub(crate) fn world_of_player(
        &self,
        dimension: &Dimension,
        extra_world: Option<&str>,
    ) -> Option<Arc<World>> {
        self.worlds
            .load()
            .iter()
            .find(|world| {
                world.dimension == *dimension
                    && world.is_open()
                    && world.extra_world_name().as_deref() == extra_world
            })
            .cloned()
    }

    /// The world with the bed or the anchor of a player, if it is loaded.
    #[must_use]
    pub fn world_of_respawn_point(&self, point: &RespawnPoint) -> Option<Arc<World>> {
        self.world_of_player(&point.dimension, point.extra_world.as_deref())
    }

    /// Adds a new player to the server.
    ///
    /// This function takes an `Arc<Client>` representing the connected client and performs the following actions:
    ///
    /// 1. Generates a new entity ID for the player.
    /// 2. Determines the player's gamemode (defaulting to Survival if not specified in configuration).
    /// 3. **(TODO: Select default from config)** Selects the world for the player (currently uses the first world).
    /// 4. Creates a new `Player` instance using the provided information.
    /// 5. Adds the player to the chosen world.
    /// 6. **(TODO: Config if we want increase online)** Optionally updates server listing information based on the player's configuration.
    ///
    /// # Arguments
    ///
    /// * `client`: An `Arc<Client>` representing the connected client.
    ///
    /// # Returns
    ///
    /// A tuple containing:
    ///
    /// - `Arc<Player>`: A reference to the newly created player object.
    /// - `Arc<World>`: A reference to the world the player was added to.
    ///
    /// # Note
    ///
    /// You still have to spawn the `Player` in a `World` to let them join and make them visible.
    pub(crate) fn load_player_world(
        &self,
        id: &uuid::Uuid,
    ) -> Option<(Arc<World>, Option<NbtCompound>)> {
        if self.worlds.load().is_empty() {
            return None;
        }
        let respawn_world = self.find_respawn_dimension();
        let data = self
            .player_data_storage
            .load_data(id)
            .inspect_err(|error| error!("Can't read the data of player {id}: {error}"))
            .ok()?;
        let Some(mut data) = data else {
            return Some((respawn_world, None));
        };
        let mut place = data.get_compound(PLACE_LEFT);
        while let Some(left) = place {
            if let Some(world) = self.world_in(left) {
                let left = left.clone();
                take_place(&mut data);
                data.child_tags.remove(PLACE_LEFT);
                data.child_tags.extend(left.child_tags);
                return Some((world, Some(data)));
            }
            place = left.get_compound(PLACE_LEFT);
        }
        if !data.has("Dimension") {
            return Some((respawn_world, Some(data)));
        }
        if let Some(world) = self.world_in(&data) {
            return Some((world, Some(data)));
        }
        warn!("The world a player left in isn't loaded, so they join at the spawn");
        // Their coordinates mean nothing in another world, but they count again when it is back.
        let mut left = take_place(&mut data);
        // Nobody wants to come back to where they died.
        if data.get_float("Health").is_none_or(|health| health > 0.0) {
            // An older place can be from another world that is missing too.
            if let Some(older) = data.child_tags.remove(PLACE_LEFT) {
                left.put(PLACE_LEFT, older);
            }
            data.put_compound(PLACE_LEFT, left);
        }
        Some((respawn_world, Some(data)))
    }

    /// The world that player data is from, if it is loaded.
    #[must_use]
    pub fn world_in(&self, data: &NbtCompound) -> Option<Arc<World>> {
        let dimension = Dimension::from_name(data.get_string("Dimension")?)?;
        self.world_of_player(dimension, data.get_string(EXTRA_WORLD))
    }

    pub fn add_player(
        self: &Arc<Self>,
        client: Arc<ClientPlatform>,
        profile: GameProfile,
        config: Option<PlayerConfig>,
    ) -> Option<(Arc<Player>, Arc<World>)> {
        // Of several logins that waited for the same session to end, only one may go on.
        let Some(_claim) = self.claim_session(profile.id) else {
            client.try_kick(
                DisconnectReason::LoggedInOtherLocation,
                &TextComponent::translate_cross(
                    translation::java::MULTIPLAYER_DISCONNECT_DUPLICATE_LOGIN,
                    translation::bedrock::DISCONNECTIONSCREEN_LOGGEDINOTHERLOCATION,
                    [],
                ),
            );
            return None;
        };
        let gamemode = self
            .defaultgamemode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .gamemode;

        let loaded = self
            .load_player_world(&profile.id)
            .and_then(|(world, nbt)| {
                let statistics = match &nbt {
                    Some(_) => None,
                    None => self
                        .player_data_storage
                        .load_statistics(&profile.id)
                        .inspect_err(|error| {
                            error!(
                                "Can't read the statistics of player {}: {error}",
                                profile.id
                            );
                        })
                        .ok()?,
                };
                Some((world, nbt, statistics))
            });
        let Some((world, nbt, statistics)) = loaded else {
            client.try_kick(
                DisconnectReason::UnrecoverableError,
                &TextComponent::text("The server can't read your data. Please tell its owner."),
            );
            return None;
        };

        let mut player = Player::new(
            client,
            profile,
            config.clone().unwrap_or_default(),
            &world,
            gamemode,
        );

        if let Some(mut nbt_data) = nbt {
            player.read_nbt(&mut nbt_data);
            // Older Bedrock sessions could persist HasPlayedBefore as false.
            player.has_played_before.store(true, Ordering::Relaxed);
            player
                .joins_at_spawn
                .store(nbt_data.get_list("Pos").is_none(), Ordering::Relaxed);
        }
        if let Some(statistics) = statistics {
            player
                .stats
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .read_nbt(&statistics);
        }

        // Wrap in Arc after data is loaded
        let player = Arc::new(player);
        // Joining already sends play packets, which must reach `PacketSentEvent` for translation.
        player.client.set_player(player.clone());
        let player_clone = player.clone();
        let stop_token = self.stop_token.clone();
        self.spawn_task(async move {
            let properties = player_clone.gameprofile.properties.load().clone();
            let fetch = stop_token.run_until_cancelled(Player::fetch_skin(&properties));
            if let Some(mut skin) = fetch.await.flatten() {
                if skin.skin_id == "Standard_Custom" {
                    let skin_id = format!("pumpkin:{}", player_clone.gameprofile.id);
                    skin.skin_id.clone_from(&skin_id);
                    skin.full_id = skin_id;
                }
                player_clone.bedrock_skin.store(Arc::new(skin));
            }
        });
        {
            let mut advancements = player
                .advancements
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Err(e) = advancements.load() {
                warn!("Error loading player {}: {e}", player.gameprofile.id);
            }
            advancements.player = Arc::downgrade(&player);
        };

        self.admit_new_player(player, world, config)
    }

    /// [`Self::add_player`] for data that may be broken: a panic only ends this connection.
    pub(crate) async fn add_player_contained(
        self: &Arc<Self>,
        client: Arc<ClientPlatform>,
        profile: GameProfile,
        config: PlayerConfig,
    ) -> Option<(Arc<Player>, Arc<World>)> {
        let id = profile.id;
        let cause = format!("{} joining", profile.name);
        let join = || self.add_player(client.clone(), profile, Some(config));
        if let Ok(added) = containment::contain(cause, join) {
            return added;
        }
        containment::disconnect(&client);
        let admitted = self.sessions.borrow().get(&id).cloned().flatten();
        if let Some(player) = admitted.filter(|player| Arc::ptr_eq(&player.client, &client)) {
            crate::end_session(self, &player).await;
        }
        client.clear_player();
        None
    }

    fn admit_new_player(
        self: &Arc<Self>,
        player: Arc<Player>,
        world: Arc<World>,
        config: Option<PlayerConfig>,
    ) -> Option<(Arc<Player>, Arc<World>)> {
        // Bedrock Edition has a limit of its own and is asked earlier.
        let refusal = matches!(player.client.as_ref(), ClientPlatform::Java(_))
            .then(|| {
                let event = full_check(&player.gameprofile, self, self.player_limit());
                self.plugin_manager.fire_blocking(self, event)
            })
            .filter(|event| event.cancelled);
        let login = if let Some(refusal) = refusal {
            PlayerLoginEvent::server_full(player.clone(), refusal.kick_message)
        } else {
            PlayerLoginEvent::new(
                player.clone(),
                TextComponent::text("You have been kicked from the server"),
            )
        };
        send_cancellable_blocking! {{
            self;
            &mut login;
            'after: {
                player.screen_handler_sync_handler.store_player(player.clone());
                if !self.admit_player(&world, &player) {
                    player.kick(DisconnectReason::Shutdown, &TextComponent::text("Server stopped"));
                    player.client.clear_player();
                    return None;
                }
                // `/deop` may have missed them until now, too.
                let level = self
                    .data
                    .operator_config
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_entry(&player.gameprofile.id)
                    .map_or(self.advanced_config.commands.default_op_level, |op| op.level);
                player.permission_lvl.store(level);
                // They may have been banned while they waited for their last session to end. Who
                // bans somebody now finds them in the list.
                if !matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_))
                    && let Some(reason) =
                        is_kept_out(&player.gameprofile, &player.client.address(), self)
                {
                    player.client.try_kick(DisconnectReason::Kicked, &reason);
                }
                Some({
                    if player.client.should_persist_player_data() {
                        let mut user_cache = self
                            .data
                            .user_cache
                            .write()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let (id, name) = (player.gameprofile.id, player.gameprofile.name.clone());
                        if player.client.java().is_some() {
                            user_cache.upsert(id, name);
                        } else {
                            user_cache.upsert_bedrock(id, name);
                        }
                    }

                    // TODO: Config if we want increase online
                    if let Some(config) = config {
                        // TODO: Config so we can also just ignore this hehe
                        if config.server_listing {
                            self.listing
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .add_player(&player);
                        }
                    }

                    let player_dto = crate::net::management::dto::PlayerDto::new(
                        Some(player.gameprofile.id),
                        Some(player.gameprofile.name.clone()),
                    );
                    self.management_hub.broadcast_player_joined(&player_dto);
                    if self.telemetry_config.enabled
                        && !matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_))
                    {
                        self.telemetry_sessions.record_join(player.gameprofile.id);
                    }

                    (player, world)
                })
            }

            'cancelled: {
                player.kick(DisconnectReason::Kicked, &event.kick_message);
                player.client.clear_player();
                None
            }
        }}
    }

    /// Admits a simulated player whose profile and state are discarded on disconnect.
    pub async fn spawn_simulated_player(
        self: &Arc<Self>,
        world: &Arc<World>,
        name: &str,
        position: Vector3<f64>,
        gamemode: GameMode,
    ) -> Result<Arc<SimulatedPlayer>, String> {
        self.spawn_simulated_player_with_persistence(world, name, position, gamemode, false)
            .await
    }

    /// Admits a simulated player with optional persistence.
    pub async fn spawn_simulated_player_with_persistence(
        self: &Arc<Self>,
        world: &Arc<World>,
        name: &str,
        position: Vector3<f64>,
        gamemode: GameMode,
        persistent: bool,
    ) -> Result<Arc<SimulatedPlayer>, String> {
        let options = SimulatedPlayerOptions {
            persistent,
            ..SimulatedPlayerOptions::default()
        };
        self.spawn_simulated_player_with_options(world, name, position, gamemode, options)
            .await
    }

    /// Admits a simulated player with the given spawn options.
    pub async fn spawn_simulated_player_with_options(
        self: &Arc<Self>,
        world: &Arc<World>,
        name: &str,
        position: Vector3<f64>,
        gamemode: GameMode,
        options: SimulatedPlayerOptions,
    ) -> Result<Arc<SimulatedPlayer>, String> {
        let SimulatedPlayerOptions {
            persistent,
            counts_toward_sleep,
        } = options;
        if name.is_empty() || name.len() > 16 || name.chars().any(char::is_control) {
            return Err("Invalid simulated player name".to_string());
        }
        if !position.x.is_finite() || !position.y.is_finite() || !position.z.is_finite() {
            return Err("Invalid simulated player position".to_string());
        }
        if !self
            .worlds
            .load()
            .iter()
            .any(|candidate| Arc::ptr_eq(candidate, world))
        {
            return Err("Simulated player world is not loaded by this server".to_string());
        }
        let id = if persistent {
            uuid::Uuid::new_v3(
                &uuid::Uuid::NAMESPACE_OID,
                format!("pumpkin:simulated_player:{}", name.to_ascii_lowercase()).as_bytes(),
            )
        } else {
            uuid::Uuid::new_v4()
        };
        let profile = GameProfile {
            id,
            name: name.to_string(),
            properties: ArcSwap::new(Arc::new(Vec::new())),
            profile_actions: None,
        };
        let config = PlayerConfig {
            server_listing: false,
            ..PlayerConfig::default()
        };
        let Some(_claim) = self.claim_session(id) else {
            return Err(format!("Player '{name}' is already online"));
        };
        let mut player = Player::new(
            Arc::new(ClientPlatform::simulated_player(persistent)),
            profile,
            config.clone(),
            world,
            gamemode,
        );
        if persistent {
            let server = self.clone();
            player = self
                .runtime
                .spawn_blocking(move || {
                    let data = server.player_data_storage.load_data(&id);
                    if let Some(mut data) = data.map_err(|error| error.to_string())? {
                        player.read_nbt(&mut data);
                    }
                    let mut advancements = player
                        .advancements
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Err(error) = advancements.load() {
                        warn!("Error loading player {id}: {error}");
                    }
                    drop(advancements);
                    Ok::<_, String>(player)
                })
                .await
                .map_err(|error| format!("Failed to load simulated player: {error}"))??;
        }
        if self.get_player_by_name(name).is_some() {
            return Err(format!("Player '{name}' is already online"));
        }
        let player = Arc::new(player);
        player.tab_list_listed.store(false, Ordering::Relaxed);
        player
            .sleeping_ignored
            .store(!counts_toward_sleep, Ordering::Relaxed);
        player.living_entity.entity.set_pos(position);
        player.has_played_before.store(true, Ordering::Relaxed);
        player.on_screen_handler_opened(&player.player_screen_handler);
        player
            .advancements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .player = Arc::downgrade(&player);

        let Some((player, world)) = self.admit_new_player(player, world.clone(), Some(config))
        else {
            return Err("Simulated player login was cancelled".to_string());
        };
        world.announce_player_join(&player, self).await;
        Ok(Arc::new(SimulatedPlayer::new(player, Arc::downgrade(self))))
    }

    pub fn remove_player(&self, player: &Player) {
        // Also after a panic below, or this player could not join again.
        let _end = SessionEnd {
            server: self,
            player,
        };
        if self.telemetry_config.enabled {
            self.telemetry_sessions.record_leave(player);
        }
        let player_dto = crate::net::management::dto::PlayerDto::new(
            Some(player.gameprofile.id),
            Some(player.gameprofile.name.clone()),
        );
        self.management_hub.broadcast_player_left(&player_dto);

        player.increment_stat(
            pumpkin_data::statistic::StatisticCategory::Custom,
            pumpkin_data::statistic::CustomStatistic::LeaveGame as i32,
            1,
        );
        // TODO: Config if we want decrease online
        self.listing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_player(player);
    }

    /// Reserves the data of the player with this UUID for a login, until the player is admitted
    /// or the claim is dropped. `None` if it is in use.
    fn claim_session(&self, id: uuid::Uuid) -> Option<SessionClaim<'_>> {
        self.sessions
            .send_if_modified(|sessions| {
                let free = !sessions.contains_key(&id);
                if free {
                    sessions.insert(id, None);
                }
                free
            })
            .then(|| SessionClaim { server: self, id })
    }

    /// The player with this UUID, also while they change worlds or their data is being saved.
    pub(crate) fn session(&self, id: uuid::Uuid) -> Option<Arc<Player>> {
        self.sessions.borrow().get(&id).cloned().flatten()
    }

    /// Waits until the data of the player with this UUID is saved and may be loaded again.
    /// Returns `false` if their session is still there after [`Self::SESSION_END_TIMEOUT`].
    pub(crate) async fn wait_for_session_end(&self, id: uuid::Uuid) -> bool {
        let mut sessions = self.sessions.subscribe();
        let ended = sessions.wait_for(|sessions| !sessions.contains_key(&id));
        tokio::time::timeout(Self::SESSION_END_TIMEOUT, ended)
            .await
            .is_ok()
    }

    /// Adds the player to `world` unless shutdown already closed admission.
    pub(crate) fn admit_player(&self, world: &World, player: &Arc<Player>) -> bool {
        let closed = self
            .admission_closed
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *closed {
            return false;
        }
        // Before the world has them: if that panics, `add_player_contained` must find who to remove.
        let id = player.gameprofile.id;
        let mut claim = None;
        self.sessions
            .send_modify(|sessions| claim = sessions.insert(id, Some(player.clone())));
        let admitted = world.add_player(player).is_ok();
        if !admitted {
            self.sessions.send_modify(|sessions| {
                match claim {
                    Some(claim) => sessions.insert(id, claim),
                    None => sessions.remove(&id),
                };
            });
        }
        admitted
    }

    pub(crate) fn has_scoreboard_recipient(&self, player: &Player) -> bool {
        self.players
            .load()
            .iter()
            .any(|other| std::ptr::eq(other.as_ref(), player))
    }

    /// Enqueues the first scoreboard snapshot once the client can receive play packets.
    pub(crate) fn initialize_scoreboard(&self, player: &Arc<Player>) {
        let shared = self
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let custom = player
            .custom_scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if player.client.closed() || self.has_scoreboard_recipient(player) {
            return;
        }

        match (player.client.as_ref(), custom.as_ref()) {
            (ClientPlatform::Java(_), Some(CustomScoreboard::Java(board))) => {
                board.send_to_player(player);
            }
            (ClientPlatform::Bedrock(_), Some(CustomScoreboard::Bedrock(board))) => {
                board.send_to_player(player);
            }
            _ => shared.send_to_player(player),
        }
        // Subscribe before releasing either lock, so a change is in the snapshot or follows it.
        self.track_scoreboard_player(player);
    }

    fn track_scoreboard_player(&self, player: &Arc<Player>) {
        self.players.rcu(|players| {
            let mut players = (**players).clone();
            if !player.client.closed() {
                players.push(player.clone());
            }
            players
        });
    }

    /// Takes `player` out of the server's players.
    pub(crate) fn forget_player(&self, player: &Player) {
        self.players.rcu(|players| {
            players
                .iter()
                .filter(|other| !std::ptr::eq(other.as_ref(), player))
                .cloned()
                .collect::<Vec<_>>()
        });
    }

    /// Refuses all later joins. Returns once every join in progress is in a world
    pub fn close_admission(&self) {
        *self
            .admission_closed
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }

    /// Asks this server to stop: the ticker ends and a standalone server stops accepting
    /// connections and shuts down.
    pub fn stop(&self) {
        self.stop_token.cancel();
    }

    /// Waits for the last tick of a server that stops. A plugin that hangs in one must not keep
    /// the worlds from being saved, so this gives up at some point. Returns when the wait began.
    pub async fn ticks_ended(&self) -> Instant {
        let wait = async || {
            let began = Instant::now();
            let mut ticking = self.ticking.subscribe();
            let ended = ticking.wait_for(|ticking| !ticking);
            if tokio::time::timeout(HANG_PATIENCE, ended).await.is_err() {
                error!("A tick does not end. The server stops and saves without it");
                if let Some(threads) = self.region_threads.get() {
                    threads.halt();
                }
            }
            began
        };
        *self.ticks_ended.get_or_init(wait).await
    }

    /// Waits for the end of `tasks`, but not for ever: some of them can wait for a plugin that
    /// hangs.
    pub(crate) async fn wait_for_tasks(&self, tasks: &TaskTracker) {
        tasks.close();
        let end = self.ticks_ended().await + STOP_PATIENCE;
        let left = end.saturating_duration_since(Instant::now());
        let ended = tokio::time::timeout(left.max(TASK_PATIENCE), tasks.wait()).await;
        if ended.is_err() {
            error!("Something does not end. The server saves without waiting for it");
        }
    }

    pub async fn shutdown(&self) {
        self.stop();
        self.management_hub.broadcast_server_stopping();

        server_test_manager::stop_game_tests(self);
        self.game_test_driver.shutdown().await;

        debug!("Awaiting tasks for server");
        self.wait_for_tasks(&self.tasks).await;
        debug!("Done awaiting tasks for server");
        self.drop_queued_commands();

        info!("Starting worlds");
        for world in self.worlds.load().iter() {
            if let Err(err) = world.shutdown().await {
                write_failed(format_args!(
                    "Failed to save dimension during shutdown: {err}"
                ));
            }
        }
        let map_manager = self.map_manager.clone();
        match tokio::task::spawn_blocking(move || map_manager.save_all()).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                write_failed(format_args!("Failed to save maps during shutdown: {err}"));
            }
            Err(err) => {
                write_failed(format_args!(
                    "Failed to join map save task during shutdown: {err}"
                ));
            }
        }
        if let Err(err) = self.save_all_world_info() {
            write_failed(format_args!("Failed to save level.dat: {err}"));
        }
        self.world_locks().clear();
        info!("Completed worlds");
    }

    /// Broadcasts a packet to all players in all worlds.
    ///
    /// This function sends the specified packet to every connected player in every world managed by the server.
    ///
    /// # Arguments
    ///
    /// * `packet`: A reference to the packet to be broadcast. The packet must implement the `ClientPacket` trait.
    pub fn broadcast_packet_all<P: ClientPacket>(&self, packet: &P) {
        for world in self.worlds.load().iter() {
            World::broadcast_java_players(
                packet,
                world
                    .players
                    .load()
                    .iter()
                    .chain(world.players_in_credits.load().iter()),
            );
        }
    }

    pub(crate) fn broadcast_player_info(&self, packet: &CPlayerInfoUpdate<'_>) {
        World::broadcast_java_players(packet, self.player_list().iter());
    }

    pub(crate) fn broadcast_editioned<J: ClientPacket, B: BClientPacket>(
        &self,
        java: &J,
        bedrock: &B,
    ) {
        World::broadcast_editioned_to(java, bedrock, self.player_list().iter());
    }

    /// Broadcasts custom server links to all players on the server.
    pub fn broadcast_server_links(&self, links: &[pumpkin_protocol::Link<'_>]) {
        let packet = pumpkin_protocol::java::client::play::CPlayServerLinks::new(links);
        self.broadcast_packet_all(&packet);
    }

    pub fn broadcast_tab_list_header_footer(&self, header: &TextComponent, footer: &TextComponent) {
        let packet = CTabList::new(header, footer);
        self.for_each_player(|player| {
            *player
                .tab_list_header
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = header.clone();
            *player
                .tab_list_footer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = footer.clone();
        });
        self.broadcast_packet_all(&packet);
    }

    /// Broadcasts a message to all worlds.
    ///
    /// Returns the message and sender that plugins accepted, or [`None`] if a
    /// plugin cancelled the broadcast through [`ServerBroadcastEvent`].
    pub fn broadcast_message(
        self: &Arc<Self>,
        message: &TextComponent,
        sender_name: &TextComponent,
        chat_type: u8,
        target_name: Option<&TextComponent>,
    ) -> Option<(TextComponent, TextComponent)> {
        let mut event = ServerBroadcastEvent::new(message.clone(), sender_name.clone());
        event = self.plugin_manager.fire_blocking(self, event);
        if event.cancelled {
            return None;
        }
        for world in self.worlds.load().iter() {
            world.broadcast_message(&event.message, &event.sender, chat_type, target_name);
        }
        Some((event.message, event.sender))
    }

    pub fn broadcast_chat_message(
        self: &Arc<Self>,
        message: &crate::net::chat::PlayerChatMessage,
        is_filtered: impl Fn(&crate::entity::player::Player) -> bool,
        sender_player: Option<&Arc<crate::entity::player::Player>>,
        chat_type: pumpkin_protocol::codec::var_int::VarInt,
        sender_name: &TextComponent,
        target_name: Option<&TextComponent>,
    ) {
        World::send_chat_message_to(
            self.player_list().iter(),
            message,
            is_filtered,
            sender_player,
            chat_type,
            sender_name,
            target_name,
        );
    }

    /// Gets the current difficulty of the server.
    pub fn get_difficulty(&self) -> Difficulty {
        self.level_info.load().difficulty
    }

    /// Sets the difficulty of every world and tells the players there.
    ///
    /// With `force_update` also in the worlds where it is locked.
    pub fn set_difficulty(&self, difficulty: Difficulty, force_update: bool) {
        for world in self.worlds.load().iter() {
            if force_update || !world.level_info.load().difficulty_locked {
                world.set_difficulty(difficulty);
            }
        }
    }

    /// Locks the difficulty of every world, or unlocks it, and tells all players.
    pub fn set_difficulty_locked(&self, locked: bool) {
        for world in self.worlds.load().iter() {
            world.set_difficulty_locked(locked);
        }
    }

    /// Searches for a player by their username across all worlds.
    ///
    /// This function iterates through each world managed by the server and attempts to find a player with the specified username.
    /// If a player is found in any world, it returns an `Arc<Player>` reference to that player. Otherwise, it returns `None`.
    ///
    /// # Arguments
    ///
    /// * `name`: The username of the player to search for.
    ///
    /// # Returns
    ///
    /// An `Option<Arc<Player>>` containing the player if found, or `None` if not found.
    pub fn get_player_by_name(&self, name: &str) -> Option<Arc<Player>> {
        for world in self.worlds.load().iter() {
            if let Some(player) = world.get_player_by_name(name) {
                return Some(player);
            }
        }
        self.players_in_credits()
            .find(|player| player.gameprofile.name.eq_ignore_ascii_case(name))
    }

    pub fn get_players_by_ip(&self, ip: IpAddr) -> Vec<Arc<Player>> {
        let mut players = Vec::<Arc<Player>>::new();

        for world in self.worlds.load().iter() {
            for player in world.players.load().iter() {
                if player.client.remote_ip() == Some(ip) {
                    players.push(player.clone());
                }
            }
        }
        players.extend(
            self.players_in_credits()
                .filter(|player| player.client.remote_ip() == Some(ip)),
        );

        players
    }

    /// Whether the players have the ids of their Mojang accounts, not ones made from their names.
    pub fn has_account_ids(&self) -> bool {
        self.advanced_config.networking.has_account_ids()
    }

    /// Returns all players from all worlds, also those watching the end credits.
    pub fn get_all_players(&self) -> Vec<Arc<Player>> {
        let mut players = Vec::<Arc<Player>>::new();

        for world in self.worlds.load().iter() {
            players.extend(world.players.load().iter().cloned());
        }
        players.extend(self.players_in_credits());

        players
    }

    pub(crate) fn player_list(&self) -> Vec<Arc<Player>> {
        let mut players = self.get_all_players();
        let mut seen = FxHashSet::default();
        // Scoreboard recipients remain registered while a dimension change detaches them.
        players.extend(self.players.load().iter().cloned());
        players.retain(|player| !player.client.closed() && seen.insert(player.gameprofile.id));
        players
    }

    pub(crate) fn is_player_list_entry_current(&self, player: &Player) -> bool {
        !player.client.closed()
            && (self.has_scoreboard_recipient(player)
                || player
                    .world()
                    .get_online_player_by_uuid(player.gameprofile.id)
                    .is_some_and(|online| std::ptr::eq(online.as_ref(), player)))
    }

    /// Players out of every level while they watch the end credits, but still online
    /// (vanilla `PlayerList`).
    fn players_in_credits(&self) -> impl Iterator<Item = Arc<Player>> {
        let mut players = Vec::new();
        for world in self.worlds.load().iter() {
            players.extend(world.players_in_credits.load().iter().cloned());
        }
        players.into_iter()
    }

    pub fn for_each_player<F>(&self, mut f: F)
    where
        F: FnMut(&Arc<Player>),
    {
        let worlds = self.worlds.load();

        for world in worlds.iter() {
            let players = world.players.load();
            for player in players.iter() {
                f(player);
            }
        }
        for player in self.players_in_credits() {
            f(&player);
        }
    }

    /// Returns a random player from any of the worlds, or `None` if all worlds are empty.
    pub fn get_random_player(&self) -> Option<Arc<Player>> {
        let players = self.get_all_players();
        players.choose(&mut rand::rng()).map(Arc::<_>::clone)
    }

    /// Searches for a player by their UUID across all worlds.
    ///
    /// This function iterates through each world managed by the server and attempts to find a player with the specified UUID.
    /// If a player is found in any world, it returns an `Arc<Player>` reference to that player. Otherwise, it returns `None`.
    ///
    /// # Arguments
    ///
    /// * `id`: The UUID of the player to search for.
    ///
    /// # Returns
    ///
    /// An `Option<Arc<Player>>` containing the player if found, or `None` if not found.
    pub fn get_player_by_uuid(&self, id: uuid::Uuid) -> Option<Arc<Player>> {
        for world in self.worlds.load().iter() {
            if let Some(player) = world.get_online_player_by_uuid(id) {
                return Some(player);
            }
        }
        None
    }

    /// Counts connected players across all worlds, excluding simulated players.
    ///
    /// This function iterates through each world and counts connected network players.
    ///
    /// # Returns
    ///
    /// The number of connected network players.
    pub fn get_player_count(&self) -> usize {
        let mut count = 0;
        for world in self.worlds.load().iter() {
            count += world
                .players
                .load()
                .iter()
                .filter(|player| {
                    !matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_))
                })
                .count();
        }
        count + self.players_in_credits().count()
    }

    /// Similar to [`Server::get_player_count`] >= n, but may be more efficient since it stops its iteration through all worlds as soon as n players were found.
    pub fn has_n_players(&self, n: usize) -> bool {
        let mut count = 0;
        for world in self.worlds.load().iter() {
            count += world
                .players
                .load()
                .iter()
                .filter(|player| {
                    !matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_))
                })
                .count();
            if count >= n {
                return true;
            }
        }
        count + self.players_in_credits().count() >= n
    }

    /// Returns the maximum number of players allowed on the server. 0 means that there is none.
    #[must_use]
    pub fn max_players(&self) -> u32 {
        let settings = &self.management_hub.settings;
        settings.max_players.load(Ordering::Relaxed)
    }

    /// How many players may join, if there is a limit. 0 is none in the configuration, but
    /// somebody who sets it later wants to let nobody in.
    #[must_use]
    pub fn player_limit(&self) -> Option<u32> {
        let configured = self.advanced_config.networking.java.max_players;
        let max_players = self.max_players();
        (configured > 0 || max_players > 0).then_some(max_players)
    }

    /// All active plugins, also those of another runtime. That one can let the caller wait.
    #[must_use]
    pub fn active_plugins(&self) -> Vec<crate::plugin::PluginMetadata> {
        let mut plugins = self.plugin_manager.active_plugins();
        if let Some(runtime) = self.plugin_runtime.get() {
            plugins.extend(runtime.plugins());
        }
        plugins
    }

    /// Changes the maximum number of players until the next start.
    pub fn set_max_players(&self, max_players: u32) {
        let settings = &self.management_hub.settings;
        settings.max_players.store(max_players, Ordering::Relaxed);
        self.get_status()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_max_players(max_players);
    }

    /// Whether players who are not on the whitelist have to leave.
    #[must_use]
    pub fn enforces_whitelist(&self) -> bool {
        let settings = &self.management_hub.settings;
        settings.enforce_allowlist.load(Ordering::Relaxed)
    }

    /// The text in the server list, without the colors that [`CachedStatus::describe`] adds.
    #[must_use]
    pub fn motd(&self) -> TextComponent {
        let motd = self.management_hub.settings.motd.load();
        let status = self
            .get_status()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *status.description() == CachedStatus::describe(&motd) {
            TextComponent::from_legacy_string(&motd)
        } else {
            status.description().clone()
        }
    }

    /// Changes the text in the server list until the next start. `description` is the same text
    /// as `motd`, if that is not all of it.
    pub fn set_motd(&self, motd: String, description: Option<TextComponent>) {
        let description = description.unwrap_or_else(|| CachedStatus::describe(&motd));
        self.management_hub.settings.motd.store(Arc::new(motd));
        self.get_status()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_description(description);
    }

    /// Starts the background telemetry task if enabled in configuration.
    pub fn start_telemetry(self: &Arc<Self>) {
        crate::telemetry::start_telemetry(self.clone());
    }

    /// Starts the background update checker task if enabled in configuration.
    pub fn start_update_checker(self: &Arc<Self>) {
        crate::update_checker::start_update_checker(self);
    }

    /// Notifies a joining player in chat if they are an operator and a Pumpkin update is available.
    pub fn notify_update_if_op(&self, player: &Player) {
        crate::update_checker::notify_update_if_op(self, player);
    }

    /// Generates a new container id.
    pub fn new_container_id(&self) -> u32 {
        self.container_id.fetch_add(1, Ordering::SeqCst)
    }

    /// Generates a new map id.
    pub fn next_map_id(&self) -> i32 {
        self.map_manager.next_map_id()
    }

    pub const fn get_branding(&self) -> CPluginMessage<'_> {
        self.branding.get_branding()
    }

    pub const fn get_status(&self) -> &std::sync::Mutex<CachedStatus> {
        &self.listing
    }

    async fn get_or_init_key_store(&self) -> &Arc<KeyStore> {
        self.key_store
            .get_or_init(|| async {
                let (tx, rx) = tokio::sync::oneshot::channel();
                self.compute_pool.spawn(move || {
                    let _ = tx.send(Arc::new(KeyStore::new()));
                });
                rx.await.unwrap_or_else(|_| Arc::new(KeyStore::new()))
            })
            .await
    }

    pub async fn encryption_request<'a>(
        &'a self,
        verification_token: &'a [u8; 4],
        should_authenticate: bool,
    ) -> CEncryptionRequest<'a> {
        self.get_or_init_key_store().await.encryption_request(
            "",
            verification_token,
            should_authenticate,
        )
    }

    pub async fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, EncryptionError> {
        let key_store = self.get_or_init_key_store().await.clone();
        let data = data.to_vec();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.compute_pool
            .spawn(contain_job("the key of a login", move || {
                let _ = tx.send(key_store.decrypt(&data));
            }));
        rx.await.map_err(|_| EncryptionError::FailedDecrypt)?
    }

    pub fn digest_secret(&self, secret: &[u8]) -> String {
        self.key_store.get().map_or_else(
            || KeyStore::new().get_digest(secret),
            |key_store| key_store.get_digest(secret),
        )
    }

    /// Vanilla `ServerCommonPacketListenerImpl.suspendFlushing`. Returns the suspended players.
    pub(crate) fn suspend_flushes(players: &[Arc<Player>]) {
        for player in players {
            if let Some(java) = player.client.java() {
                java.suspend_flushing();
            }
        }
    }

    /// The worlds whose root region the server tick ticks. A whole world does it itself.
    fn worlds_to_tick(&self) -> Vec<Arc<World>> {
        let worlds = self.worlds.load();
        let shared = worlds.iter().filter(|world| {
            !world.regions.is_whole() && !world.regions.initializing.load(Ordering::Acquire)
        });
        shared.cloned().collect()
    }

    /// The players the server tick handles, the ones no other region owns.
    fn root_players(&self) -> Vec<Arc<Player>> {
        self.worlds_to_tick()
            .iter()
            .flat_map(|world| world.players_handled_by(&world.regions.root))
            .collect()
    }

    /// Vanilla `resumeFlushing` / `Connection.flushChannel` at tick end (~50ms).
    /// Resumes the suspended set, not a fresh world scan
    /// off-tick respawn or world change can leave a player in no world's list at tick end.
    pub(crate) fn resume_flushes(suspended: &[Arc<Player>]) {
        for player in suspended {
            if let Some(java) = player.client.java() {
                java.resume_flushing();
            }
        }
    }

    /// Main server tick method. This now handles both player/network ticking (which always runs)
    /// and world/game logic ticking (which is affected by freeze state).
    pub fn tick(self: &Arc<Self>) {
        if self.splits_worlds() || self.ticks_in_order() {
            self.run_tick();
        } else {
            let tick = gate::current_tick();
            self.simulation_pool
                .install(|| tick.run(|| self.run_tick()));
        }
    }

    fn run_tick(self: &Arc<Self>) {
        self.run_queued_commands();
        // Do not flush mid-tick; `Flush` is `flushChannel`.
        let suspended = self.root_players();
        Self::suspend_flushes(&suspended);
        let manager = &self.tick_rate_manager;
        let runs_game = if self.region_threads().is_some() {
            // The regions only run the ticks of a sprint that this one was counted for.
            manager.runs_normally() || manager.is_sprint_tick()
        } else {
            manager.runs_game_elements()
        };
        if runs_game {
            self.tick_worlds();
            // Always run player and network ticking, even when game is frozen
        } else {
            self.sync_game_time();
            self.tick_players_and_network();
        }
        self.flush_pending_block_updates();
        let tick = self.tick_count.load(Ordering::Relaxed);
        if tick % 20 == 0 {
            self.status_bars.update(self);
        }
        let autosave = self.advanced_config.world.autosave_ticks;
        if tick > 0 && (tick as u64).checked_rem(autosave) == Some(0) {
            self.autosave();
        }
        Self::resume_flushes(&suspended);
    }

    /// Vanilla `MinecraftServer.autoSave`: saves everything at once, so a crash finds players and
    /// worlds in about the same state. Not in exactly the same: the regions keep ticking while
    /// the snapshots are taken.
    fn autosave(self: &Arc<Self>) {
        let mut worlds = self.worlds.load().to_vec();
        worlds.retain(|world| world.level.has_autosave());
        if worlds.is_empty() || self.autosaving.swap(true, Ordering::AcqRel) {
            return;
        }
        let server = self.clone();
        self.spawn_task(async move {
            if let Err(error) = server.save_with(&worlds).await {
                error!("Failed to autosave: {error}");
            }
            server.autosaving.store(false, Ordering::Release);
        });
    }

    fn flush_pending_block_updates(&self) {
        for world in self.worlds_to_tick() {
            world.flush_block_updates();
        }
    }

    /// Ticks essential server functions that must run even when the game is frozen.
    /// This includes player ticking (network, keep-alives) and flushing world updates to clients.
    pub fn tick_players_and_network(self: &Arc<Self>) {
        for world in self.worlds_to_tick() {
            world.tick_players_only(self, &world.regions.root);
        }
    }

    /// Ticks the game logic for all worlds. This is the part that is affected by `/tick freeze`.
    pub fn tick_worlds(self: &Arc<Self>) {
        const TICK_FUNCTIONS: &str = "#minecraft:tick";
        if self.datapack_manager.has_commands(TICK_FUNCTIONS)
            && let Some(_pause) = self.pause_for_functions()
        {
            let source = crate::command::CommandSender::Console
                .into_source(self)
                .with_silent();
            let _ = self
                .datapack_manager
                .execute_function(self, &source, TICK_FUNCTIONS);
        }

        self.plugin_manager.tick_loaders(self);
        // Vanilla raises the time before these functions run, the worlds here do so after.
        self.scheduled_functions.tick(self, self.game_time() + 1);

        self.sync_game_time();

        let worlds = self.worlds_to_tick();
        if self.splits_worlds() || self.ticks_in_order() {
            for world in &worlds {
                world.tick(self);
            }
        } else {
            worlds
                .par_iter()
                .for_each(|world| uncontained(|| world.tick(self)));
        }

        // Global tasks
        self.player_data_storage.tick(self);
    }

    /// Vanilla `ServerLevel.getGameTime` of the Overworld, saved with the world.
    #[must_use]
    pub fn game_time(&self) -> u64 {
        let worlds = self.worlds.load();
        let overworld = worlds
            .iter()
            .find(|world| world.dimension.minecraft_name == Dimension::OVERWORLD.minecraft_name);
        overworld.map_or(0, |world| world.shared_world_age()).max(0) as u64
    }

    /// Vanilla `tickChildren` "timeSync": every 20 ticks, also while frozen.
    /// Sync before `tickTime()`. `tick_count + 1` is this vanilla tick.
    fn sync_game_time(&self) {
        if self.tick_count.load(Ordering::Relaxed).wrapping_add(1) % 20 == 0 {
            for world in self.worlds.load().iter() {
                world.force_game_time_synchronization();
            }
        }
    }

    /// Updates the tick time statistics with the duration of the last tick.
    pub fn update_tick_times(&self, tick_duration_nanos: i64) {
        let tick_count = self.tick_count.fetch_add(1, Ordering::Relaxed);
        let index = (tick_count % 100) as usize;

        let mut tick_times = self
            .tick_times_nanos
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old_time = tick_times[index];
        tick_times[index] = tick_duration_nanos;
        drop(tick_times);

        self.aggregated_tick_times_nanos
            .fetch_add(tick_duration_nanos - old_time, Ordering::Relaxed);

        let target_tick_nanos = self.tick_rate_manager.nanoseconds_per_tick();
        let idle_nanos = target_tick_nanos.saturating_sub(tick_duration_nanos);

        let sample_slice = [
            tick_duration_nanos.max(target_tick_nanos),
            tick_duration_nanos,
            0,
            idle_nanos,
        ];
        let packet = pumpkin_protocol::java::client::play::CDebugSample::new(
            &sample_slice,
            pumpkin_protocol::codec::var_int::VarInt(0),
        );
        for world in self.worlds.load().iter() {
            let players = world.players.load();
            let recipients = players
                .iter()
                .filter(|player| {
                    player.subscribed_debug_sample.load(Ordering::Relaxed)
                        && player.permission_lvl.load() >= pumpkin_util::PermissionLvl::Two
                })
                .filter_map(|player| player.client.java());
            World::broadcast_java_clients(&packet, recipients);
        }
    }

    /// Gets the rolling average tick time over the last 100 ticks, in nanoseconds.
    pub fn get_average_tick_time_nanos(&self) -> i64 {
        let tick_count = self.tick_count.load(Ordering::Relaxed);
        let sample_size = (tick_count as usize).min(100);
        if sample_size == 0 {
            return 0;
        }
        self.aggregated_tick_times_nanos.load(Ordering::Relaxed) / sample_size as i64
    }

    /// Returns the average Milliseconds Per Tick (MSPT).
    pub fn get_mspt(&self) -> f64 {
        let avg_nanos = self.get_average_tick_time_nanos();
        // Convert nanoseconds to decimal milliseconds
        avg_nanos as f64 / 1_000_000.0
    }

    /// Returns the Ticks Per Second (TPS).
    pub fn get_tps(&self) -> f64 {
        let mspt = self.get_mspt();
        if mspt <= 0.0 {
            return 0.0;
        }
        1000.0 / mspt
    }

    /// Returns a copy of the last 100 tick times.
    pub fn get_tick_times_nanos_copy(&self) -> [i64; 100] {
        *self
            .tick_times_nanos
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub async fn register_service(self: &Arc<Self>, service_name: String) {
        let service_event =
            crate::plugin::api::events::server::service_register::ServiceRegisterEvent::new(
                service_name,
            );
        self.plugin_manager.fire(self, service_event).await;
    }

    pub async fn unregister_service(self: &Arc<Self>, service_name: String) {
        let service_event =
            crate::plugin::api::events::server::service_unregister::ServiceUnregisterEvent::new(
                service_name,
            );
        self.plugin_manager.fire(self, service_event).await;
    }

    pub async fn tab_complete(self: &Arc<Self>, buffer: String, completions: Vec<String>) {
        let tab_event = crate::plugin::api::events::server::tab_complete::TabCompleteEvent::new(
            buffer,
            completions,
        );
        self.plugin_manager.fire(self, tab_event).await;
    }

    pub async fn enable_plugin(self: &Arc<Self>, plugin_name: String) {
        let enable_event =
            crate::plugin::api::events::server::plugin_enable::PluginEnableEvent::new(plugin_name);
        self.plugin_manager.fire(self, enable_event).await;
    }

    pub async fn disable_plugin(self: &Arc<Self>, plugin_name: String) {
        let disable_event =
            crate::plugin::api::events::server::plugin_disable::PluginDisableEvent::new(
                plugin_name,
            );
        self.plugin_manager.fire(self, disable_event).await;
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Whether nothing was saved in this folder yet.
fn is_new_world(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == LOCK_FILE_NAME))
    })
}

/// What only counts in the world a player left in, and which world that is.
const PLACE_OF_PLAYER: [&str; 7] = [
    "Dimension",
    EXTRA_WORLD,
    "Pos",
    "Rotation",
    "Motion",
    "fall_distance",
    "RootVehicle",
];

/// Takes the place of a player out of their data.
fn take_place(data: &mut NbtCompound) -> NbtCompound {
    let mut place = NbtCompound::new();
    for key in PLACE_OF_PLAYER {
        if let Some(value) = data.child_tags.remove(key) {
            place.put(key, value);
        }
    }
    place
}

/// Resolves a portable world name below `root`. The primary world also accepts its own name, and
/// a world in a folder next to it counts if there is nothing of that name below.
/// Returns `None` for empty or dot-only names (e.g. `""`, `"."`, `".."`).
fn world_storage_path(root: &Path, name: &Path) -> Option<PathBuf> {
    let folder = world_folder(name);
    if folder.as_os_str().is_empty() {
        return None;
    }
    if root
        .file_name()
        .is_some_and(|name| folder == Path::new(name))
    {
        return Some(root.to_path_buf());
    }
    let below = root.join(&folder);
    let beside = root.with_file_name(folder);
    if !below.exists() && holds_world(&beside) {
        Some(beside)
    } else {
        Some(below)
    }
}

/// `name` as a folder below the world path. `.` and `..` are resolved so every spelling of a
/// folder gives the same path, and the result can't leave the world path.
fn world_folder(name: &Path) -> PathBuf {
    let mut folder = PathBuf::new();
    for component in name.components() {
        match component {
            Component::Normal(part) => folder.push(part),
            Component::ParentDir => {
                folder.pop();
            }
            _ => {}
        }
    }
    folder
}

#[cfg(test)]
mod worldgen_tests {
    use super::{DirectoryLock, Path, WorldInfoError, world_folder};

    #[tokio::test]
    async fn worker_world_creation_uses_storage_identity_and_saved_generator()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support;
        use pumpkin_data::{dimension::Dimension, noise_settings::NoiseSettings};
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::world_info::{
            GeneratorSettings, MAXIMUM_SUPPORTED_WORLD_DATA_VERSION, WorldGenSettings,
            data_files::write_world_gen_settings,
        };
        use std::sync::Arc;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let dimension = Dimension::OVERWORLD;
        let seed = Seed(125);
        let mut settings = WorldGenSettings::new(seed);
        settings
            .dimensions
            .get_mut(dimension.minecraft_name)
            .ok_or("missing saved Overworld generator")?
            .generator
            .settings = Some(GeneratorSettings::Reference(
            "minecraft:floating_islands".into(),
        ));
        let nested_path = folder.path().join("maps/arena");
        write_world_gen_settings(
            &nested_path,
            &settings,
            MAXIMUM_SUPPORTED_WORLD_DATA_VERSION,
        )?;

        let (nested, top) = tokio::task::spawn_blocking({
            let server = server.clone();
            move || {
                assert!(
                    server
                        .create_world_with_generator("bad".into(), dimension.clone(), None, |_| {
                            Err("worker failed to compile".to_string())
                        })
                        .is_err()
                );

                let nested = server.create_world_with_generator(
                    "maps/arena".into(),
                    dimension.clone(),
                    None,
                    |generator| {
                        let noise = generator.vanilla().ok_or("missing saved noise generator")?;
                        assert_eq!(noise.settings, &NoiseSettings::FLOATING_ISLANDS);
                        assert_eq!(generator.seed(), seed.0);
                        Ok(Arc::new(
                            pumpkin_world::generation::generator::WorldGenerator::Noise(
                                noise.clone(),
                            ),
                        ))
                    },
                )?;
                let alias = "maps/arena/dimensions/minecraft/overworld";
                let existing = server.create_world(alias.into(), dimension.clone())?;
                assert!(Arc::ptr_eq(&existing, &nested));
                let mut built = false;
                assert!(
                    server
                        .create_world_with_generator(alias.into(), dimension.clone(), None, |_| {
                            built = true;
                            Err("unexpected generator construction".into())
                        })
                        .is_err()
                );
                assert!(!built);
                let top = server.create_world("./arena".into(), dimension.clone())?;
                let same = server.create_world("maps/../maps/arena".into(), dimension)?;
                assert!(Arc::ptr_eq(&same, &nested));
                Ok::<_, String>((nested, top))
            }
        })
        .await??;

        assert_eq!(nested.level.level_folder.root_folder, nested_path);
        assert_eq!(
            top.level.level_folder.root_folder,
            folder.path().join("arena")
        );
        assert_eq!(nested.level.seed.0, seed.0);
        let found = server
            .get_world_by_name("maps/arena")
            .ok_or("missing nested world")?;
        assert!(Arc::ptr_eq(&found, &nested));
        let found = server
            .get_world_by_name("arena")
            .ok_or("missing top-level world")?;
        assert!(Arc::ptr_eq(&found, &top));
        assert!(!folder.path().join("bad").exists());
        server.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn two_servers_never_open_the_same_world() -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support;
        use pumpkin_data::dimension::Dimension;

        let folder = tempfile::tempdir()?;
        let level_dat = folder.path().join("level.dat");
        let first = test_support::server(&folder).await?;
        let saved = std::fs::metadata(&level_dat)?.modified()?;
        let refused = test_support::server(&folder).await;
        assert!(matches!(refused, Err(WorldInfoError::InUse(_))));
        assert_eq!(std::fs::metadata(&level_dat)?.modified()?, saved);

        // A world that is loaded later. Its dimensions share the lock.
        let arena = first.create_world("arena".into(), Dimension::OVERWORLD)?;
        let arena = arena.level.level_folder.root_folder.clone();
        first.create_world("arena".into(), Dimension::THE_NETHER)?;
        first.unload_world("arena").await?;
        assert!(DirectoryLock::create(&arena).is_err());
        first.unload_world("arena").await?;
        let other = DirectoryLock::create(&arena)?;
        let refused = first.create_world("arena".into(), Dimension::OVERWORLD);
        assert!(refused.is_err_and(|err| err.contains("used by another server")));
        drop(other);

        first.shutdown().await;
        test_support::server(&folder).await?.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_new_world_never_starts_over_the_rest_of_another()
    -> Result<(), Box<dyn std::error::Error>> {
        for (file, is_world) in [
            ("data/minecraft/world_gen_settings.dat", true),
            ("region/r.0.0.mca", true),
            ("DIM-1/region/r.0.0.mca", true),
            ("dimensions/minecraft/overworld/region/r.0.0.mca", true),
            ("dimensions/pack/deep/world/region/r.0.0.mca", true),
            ("datapacks/pack/pack.mcmeta", false),
            ("region/lost+found/x", false),
        ] {
            let folder = tempfile::tempdir()?;
            let path = folder.path().join(file);
            std::fs::create_dir_all(folder.path().join("region"))?;
            std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
            std::fs::write(&path, b"cut off")?;
            let server = crate::entity::ai::test_support::server(&folder).await;
            assert_eq!(server.is_err(), is_world, "{file}");
            assert_eq!(std::fs::read(&path)?, b"cut off");
            let has_level = folder.path().join("level.dat").exists();
            assert_eq!(has_level, !is_world, "{file}");
            if let Ok(server) = server {
                server.shutdown().await;
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_world_waits_for_the_disk_with_the_chunks()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        std::os::unix::fs::symlink("/not/there", folder.path().join("region"))?;
        let server = crate::entity::ai::test_support::server(&folder).await;
        assert!(server.is_err());
        assert!(!folder.path().join("level.dat").exists());
        Ok(())
    }

    #[tokio::test]
    async fn worker_seed_override_preserves_imported_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::generator::WorldGenerator;
        use pumpkin_world::world_info::{
            MAXIMUM_SUPPORTED_WORLD_DATA_VERSION, WorldGenSettings,
            data_files::{read_world_gen_settings, write_world_gen_settings},
        };
        use std::sync::Arc;

        let folder = tempfile::tempdir()?;
        let server = crate::entity::ai::test_support::server(&folder).await?;
        let path = folder.path().join("imported");
        let original = WorldGenSettings::new(Seed(125));
        write_world_gen_settings(&path, &original, MAXIMUM_SUPPORTED_WORLD_DATA_VERSION)?;
        let reopened = tokio::task::spawn_blocking({
            let server = server.clone();
            move || {
                server.create_world_with_generator(
                    "imported".into(),
                    Dimension::OVERWORLD,
                    Some(1234),
                    |generator| {
                        let noise = generator.vanilla().ok_or("missing saved noise generator")?;
                        Ok(Arc::new(WorldGenerator::Noise(noise.clone())))
                    },
                )
            }
        })
        .await??;
        assert_eq!(reopened.level.seed.0, 1234);
        assert_eq!(reopened.folder_info.load().world_gen_settings.seed, 1234);
        let settings = read_world_gen_settings(&path).ok_or("missing settings")?;
        assert_eq!(settings.seed, 1234);
        assert_eq!(settings.dimensions, original.dimensions);
        let blocked_root = folder.path().join("blocked");
        write_world_gen_settings(
            &blocked_root,
            &original,
            MAXIMUM_SUPPORTED_WORLD_DATA_VERSION,
        )?;
        let blocked = blocked_root.join("dimensions/minecraft/overworld");
        std::fs::create_dir_all(&blocked)?;
        std::fs::write(blocked.join("poi"), b"not a directory")?;
        assert!(
            server
                .try_create_world_with_seed("blocked".into(), Dimension::OVERWORLD, None)
                .is_err()
        );
        assert!(
            server
                .create_world_with_generator(
                    "blocked".into(),
                    Dimension::OVERWORLD,
                    Some(1234),
                    |generator| {
                        let noise = generator.vanilla().ok_or("missing saved noise generator")?;
                        Ok(Arc::new(WorldGenerator::Noise(noise.clone())))
                    },
                )
                .is_err()
        );
        assert_eq!(
            read_world_gen_settings(&blocked_root)
                .ok_or("missing settings")?
                .seed,
            125
        );
        assert!(server.get_world_by_name("blocked").is_none());
        server.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn worker_world_has_its_own_saved_seed_and_spawn()
    -> Result<(), Box<dyn std::error::Error>> {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::math::position::BlockPos;
        use pumpkin_world::generation::generator::{CustomChunkGenerator, WorldGenerator};
        use pumpkin_world::world_info::{
            WorldInfoReader, anvil::AnvilLevelInfo, data_files::read_world_gen_settings,
        };
        use std::sync::Arc;

        struct Worker;
        impl CustomChunkGenerator for Worker {
            fn dimension(&self) -> &Dimension {
                &Dimension::THE_NETHER
            }
            fn seed(&self) -> u64 {
                1234
            }
            fn find_spawn_position(&self) -> Option<BlockPos> {
                Some(BlockPos::new(42, 80, -10))
            }
        }
        let folder = tempfile::tempdir()?;
        let server = crate::entity::ai::test_support::server(&folder).await?;
        server.level_info.rcu(|info| {
            let mut info = (**info).clone();
            info.difficulty = pumpkin_util::Difficulty::Hard;
            info
        });
        let primary = server.level_info.load_full();
        let world = tokio::task::spawn_blocking({
            let server = server.clone();
            move || {
                server.create_world_with_generator(
                    "worker".into(),
                    Dimension::THE_NETHER,
                    Some(1234),
                    |_| Ok(Arc::new(WorldGenerator::Custom(Arc::new(Worker)))),
                )
            }
        })
        .await??;
        assert_eq!(world.get_spawn_location().0, BlockPos::new(42, 80, -10));
        assert_eq!(
            world.level_info.load().difficulty,
            pumpkin_util::Difficulty::Hard
        );
        assert!(Arc::ptr_eq(&primary, &server.level_info.load_full()));
        let path = folder.path().join("worker");
        assert_eq!(
            read_world_gen_settings(&path).ok_or("missing seed")?.seed,
            1234
        );
        let saved = AnvilLevelInfo.read_world_info(&path)?;
        assert_eq!((saved.spawn_x, saved.spawn_y, saved.spawn_z), (42, 80, -10));
        assert_eq!(saved.spawn_dimension, Dimension::THE_NETHER.minecraft_name);
        let overworld = tokio::task::spawn_blocking({
            let server = server.clone();
            move || server.create_world("worker".into(), Dimension::OVERWORLD)
        })
        .await??;
        assert!(Arc::ptr_eq(&overworld.folder_info, &world.folder_info));
        let conflict = server.create_world_with_generator(
            "worker".into(),
            Dimension::THE_END,
            Some(125),
            |_| Err("unexpected generator construction".into()),
        );
        assert_eq!(
            conflict.err().as_deref(),
            Some("cannot change the seed while another dimension is loaded")
        );
        assert_eq!(
            AnvilLevelInfo
                .read_world_info(&path)?
                .world_gen_settings
                .seed,
            1234
        );
        let mut changed = (*world.folder_info.load_full()).clone();
        changed.spawn_x = 100;
        changed.game_rules.mob_griefing = false;
        world.folder_info.store(Arc::new(changed));
        server.save_all_world_info()?;
        assert_eq!(AnvilLevelInfo.read_world_info(&path)?.spawn_x, 100);
        let mut changed = (*world.folder_info.load_full()).clone();
        changed.spawn_x = 101;
        changed.spawn_dimension = Dimension::OVERWORLD.minecraft_name.to_string();
        world.folder_info.store(Arc::new(changed));
        server.unload_world("worker").await?;
        let saved = AnvilLevelInfo.read_world_info(&path)?;
        assert_eq!(saved.spawn_x, 101);
        assert_eq!(saved.spawn_dimension, Dimension::OVERWORLD.minecraft_name);
        assert!(!saved.game_rules.mob_griefing);
        assert_eq!(server.level_info.load().spawn_x, primary.spawn_x);
        server.shutdown().await;
        Ok(())
    }

    #[test]
    fn aliases_resolve_to_one_folder_inside_the_world_path() {
        assert_eq!(
            world_folder(Path::new("maps/../maps/arena")),
            world_folder(Path::new("maps/arena"))
        );
        assert_eq!(
            world_folder(Path::new("./maps//arena/")),
            world_folder(Path::new("maps/arena"))
        );
        assert_eq!(
            world_folder(Path::new("../../etc")),
            world_folder(Path::new("etc"))
        );
        assert_eq!(
            world_folder(Path::new("/abs/arena")),
            world_folder(Path::new("abs/arena"))
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{
        AdvancedConfiguration, BasicConfiguration, Dimension, Server, TelemetryConfig, VanillaData,
    };
    use crate::plugin::{
        BoxFuture, EventRoHandler,
        api::events::{
            EventPriority,
            world::{weather_change::WeatherCause, world_load::WorldUnloadEvent},
        },
    };
    use crate::world::environment::weather;
    use pumpkin_config::chunk::{AnvilChunkConfig, ChunkConfig};
    use pumpkin_util::math::vector2::Vector2;
    use pumpkin_world::{
        chunk::{ChunkData, io::Dirtiable},
        world_info::data_files::take_saved_data,
    };
    use std::{
        fs,
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[tokio::test]
    async fn disconnect_releases_player_and_inventory() -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support::{java_sound_recipient, server};

        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server
            .worlds
            .load()
            .first()
            .cloned()
            .ok_or("missing overworld")?;
        let (player, _peer) = java_sound_recipient(&server, &world, "disconnect")?;
        player
            .screen_handler_sync_handler
            .store_player(player.clone());
        let weak = Arc::downgrade(&player);
        let client = player.client.java().ok_or("expected Java client")?;
        client.close();
        client.await_tasks().await;
        player.remove().await;
        server.remove_player(&player);
        drop(player);
        assert!(weak.upgrade().is_none());
        for world in server.worlds.load().iter() {
            world.shutdown().await?;
        }
        Ok(())
    }

    struct ReopenRegionOnUnload {
        pos: Vector2<i32>,
        ran: AtomicBool,
    }

    impl EventRoHandler<WorldUnloadEvent> for ReopenRegionOnUnload {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<Server>,
            event: &'a WorldUnloadEvent,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                let level = &event.world.level;
                assert!(level.is_chunk_generated(self.pos).await);
                assert_ne!(open_regions(&level.level_folder.root_folder), 0);
                assert!(event.world.change_rain(true, WeatherCause::Plugin));
                self.ran.store(true, Ordering::Relaxed);
            })
        }
    }

    fn open_regions(world: &Path) -> usize {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .filter(|path| {
                path.starts_with(world) && path.extension().is_some_and(|ext| ext == "mca")
            })
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_world_whose_chunks_cannot_be_written_stays_loaded() {
        let folder = tempfile::tempdir().unwrap();
        let server = crate::entity::ai::test_support::server(&folder)
            .await
            .unwrap();
        let world = server
            .create_world("arena".to_owned(), Dimension::OVERWORLD)
            .unwrap();
        let pos = Vector2::new(64, 64);
        let chunk = world.level.get_or_fetch_chunk(pos, Arc::clone).await;
        let region = world.level.level_folder.region_folder.join("r.2.2.pump");
        let _ = fs::remove_file(&region);
        fs::create_dir_all(&region).unwrap();
        chunk.mark_dirty(true);
        assert!(server.unload_world("arena").await.is_err());
        assert!(server.get_world_by_name("arena").is_some());

        fs::remove_dir(&region).unwrap();
        chunk.mark_dirty(true);
        drop((chunk, world));
        server.unload_world("arena").await.unwrap();
        assert!(server.get_world_by_name("arena").is_none());
        server.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unloading_world_saves_and_closes_everything() {
        let folder = tempfile::tempdir().unwrap();
        let basic = BasicConfiguration {
            default_level_name: folder.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut advanced = AdvancedConfiguration::default();
        advanced.world.chunk = ChunkConfig::Anvil(AnvilChunkConfig::default());
        let server = Server::new(
            basic,
            advanced,
            TelemetryConfig::default(),
            VanillaData::default(),
            vec![],
        )
        .await
        .unwrap();

        let pos = Vector2::new(64, 64);
        let reopen = Arc::new(ReopenRegionOnUnload {
            pos,
            ran: AtomicBool::new(false),
        });
        server
            .plugin_manager
            .register_nonblocking::<WorldUnloadEvent, _>(
                reopen.clone(),
                EventPriority::Normal,
                None,
            );

        for retain_world in [false, true] {
            let world = server
                .create_world("arena".to_owned(), Dimension::OVERWORLD)
                .unwrap();
            let files = world.level.level_folder.dim_folder.clone();
            let root = world.level.level_folder.root_folder.clone();
            let chunk = ChunkData::empty_sync(pos.x, pos.y);
            chunk.mark_dirty(true);
            world.level.write_chunks(vec![(pos, chunk)]).await;

            let entities = world.level.get_entity_chunk(pos).await;
            entities.mark_dirty(true);
            world.level.write_entity_chunks(vec![(pos, entities)]).await;

            assert_eq!(open_regions(&root), 2);
            let weak = Arc::downgrade(&world);
            let retained = retain_world.then_some(world);
            server.unload_world("arena").await.unwrap();

            assert!(reopen.ran.swap(false, Ordering::Relaxed));
            // What a plugin changes in the event is saved.
            let raining =
                take_saved_data(&files, weather::SAVE_FILE, |data| data.get_bool("raining"));
            assert_eq!(raining, Some(true));
            assert_eq!(open_regions(&root), 0);
            drop(retained);
            assert!(weak.upgrade().is_none());
            fs::remove_dir_all(&root).unwrap();
        }
        server.shutdown().await;
    }
}
