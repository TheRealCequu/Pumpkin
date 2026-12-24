use crate::block::blocks::beehive::BeehiveBlock;
use crate::block::blocks::infested::InfestedBlock;
use crate::block::blocks::redstone::tripwire::TripwireBlock;
use crate::block::entities::beacon::BeaconBlockEntity;
use crate::block::entities::command_block::CommandBlockEntity;
use crate::block::entities::piston::PistonBlockEntity;
use crate::block::entities::{BlockEntity, block_entity_from_nbt, is_block_entity_of};
use crate::containment::IgnorePoison;
use crate::plugin::api::events::vehicle::vehicle_create::VehicleCreateEvent;
use crate::world::entities::entity_limits::{self, Exemption, ExemptionScope};
use crate::world::redstone::moving_blocks::MovingBlocks;
use crossbeam::channel::Receiver;
use dashmap::DashMap;
use pumpkin_data::chunk::Biome;
use pumpkin_data::item::{BedrockItem, BedrockItemVersion};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_data::poi_type::PoiType;
use pumpkin_protocol::bedrock::client::item_registry::{CItemRegistry, ItemData};
use pumpkin_protocol::bedrock::client::level_event::{CLevelEvent, LevelEvent};
use pumpkin_protocol::bedrock::client::{
    CBiomeDefinitionList, CJigsawStructureData, CUpdateBlock, CVoxelShapes,
    block_actor_data::CBlockActorData,
};
use pumpkin_protocol::bedrock::network_item::NetworkItemDescriptor;
use pumpkin_protocol::codec::data_component::data_to_proto_sound;
use pumpkin_world::chunk_system::REFUSED_RETRY_DELAY;
use pumpkin_world::generation::generator::WorldGenerator;
use pumpkin_world::generation::proto_chunk::GenerationCache;
use pumpkin_world::poi::{PoiStorage, SectionPos};
use pumpkin_world::tick::OrderedTick;
use pumpkin_world::world_info::data_files::{read_forced_chunks, read_raids, take_saved_data};
use pumpkin_world::world_info::uid;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, RwLock, Weak};
use std::time::Instant;
use std::{
    cell::RefCell,
    collections::HashMap,
    num::NonZero,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tracing::{debug, error, info, trace, warn};

pub mod chunks;
pub mod command_storage;
pub use chunks::{chunker, generation_cache};
pub mod entities;
pub(crate) use entities::PlayerIndex;
pub use entities::{entity_islands, entity_store::EntityStore, entity_tracker};
mod block_update;
pub mod explosion;
pub mod game_event;
pub(crate) use game_event::vibration;
pub(crate) mod entity_consent;
mod initial_spawn;
mod limits;
pub mod load;
pub mod loot;
pub mod map;
pub(crate) mod plugin_consent;
pub mod poi;
pub use poi::poi_scan;
pub mod portal;
pub mod raid;
pub mod random_sequences;
pub mod redstone;
pub(crate) mod region;
pub use region::{RegionScope, ThreadContext, ThreadOrigin};
pub mod spawner;
pub use spawner::{
    cat_spawner, natural_spawner, patrol_spawner, phantom_spawner, village_siege,
    wandering_trader_spawner,
};
pub mod stopwatches;

use crate::block::RandomTickArgs;
use crate::net::java::chunk_data::{CChunkData, section_biomes};
use crate::world::chunker::is_within_chebyshev_distance;
use crate::{
    block::BlockEvent, entity::item::ItemEntity,
    plugin::api::events::block::block_drop_item::BlockDropItemEvent,
};
use crate::{
    block::{OnScheduledTickArgs, registry::BlockRegistry},
    command::client_suggestions,
    entity::{
        Entity, EntityBase, RemovalReason,
        player::{Player, Respawning},
        r#type::{
            init_loaded_data_tracker, load_entity_from_nbt, load_static_entity_from_nbt,
            self_and_passengers,
        },
    },
    error::PumpkinError,
    net::{ClientPlatform, bedrock::BedrockClient, java::JavaClient},
    plugin::{
        Unheard,
        block::block_break::BlockBreakEvent,
        player::{
            player_change_world::PlayerChangeWorldEvent,
            player_join::PlayerJoinEvent,
            player_leave::PlayerLeaveEvent,
            player_respawn::{PlayerRespawnEvent, RespawnPlace},
        },
    },
    server::Server,
};
use arc_swap::ArcSwap;
use border::Worldborder;
use bytes::{BufMut, Bytes};
use chunks::active_chunks::{ActiveChunkTracker, ActivePlayerArea};
pub use explosion::{
    BlockInteraction, DefaultExplosionDamageCalculator, Explosion, ExplosionDamageCalculator,
    ExplosionInteraction, SimpleExplosionDamageCalculator,
};
use pumpkin_config::{BasicConfiguration, PerformanceConfig, VanillaFixesConfig};
use pumpkin_data::block_properties::{blocks_movement, is_air};
use pumpkin_data::block_rotation::{Mirror, Rotation};
use pumpkin_data::block_state::SoundType;
use pumpkin_data::data_component_impl::EquipmentSlot;
use pumpkin_data::dimension::Dimension;
use pumpkin_data::entity::MobCategory;
use pumpkin_data::fluid::FluidState;
use pumpkin_data::game_rules::{GameRule, GameRuleValue};
use pumpkin_data::noise_settings::NoiseSettings;
use pumpkin_data::{
    Block, BlockStateId,
    entity::{EntityStatus, EntityType},
    fluid::Fluid,
    item_stack::ItemStack,
    particle::Particle,
    sound::{Sound, SoundCategory},
    world::{RAW, WorldEvent},
};
use pumpkin_data::{BlockDirection, BlockId, BlockState, HorizontalFacingExt, translation};
use pumpkin_inventory::Inventory;
use pumpkin_inventory::crafting::recipe_provider::RecipeProvider;
use pumpkin_inventory::screen_handler::InventoryPlayer;
use pumpkin_nbt::{compound::NbtCompound, nbt_compress::read_gzip_compound_tag, tag::NbtTag};
use pumpkin_protocol::bedrock::client::set_actor_data::{
    CCreakingPropertySchema, CSetActorData, PropertySyncData,
};
use pumpkin_protocol::bedrock::client::start_game::{
    BlockProperty, CStartGame, ServerTelemetryData,
};
use pumpkin_protocol::java::client::play::{
    CBlockUpdate, CDisguisedChatMessage, CExplosion, CRespawn, CSetBlockDestroyStage, CWorldEvent,
    PlayerSpawnData,
};
use pumpkin_protocol::java::client::play::{
    CPlayerSpawnPosition, CRecipeBookAdd, CRecipeBookSettings, CSystemChatMessage,
};
use pumpkin_protocol::java::client::play::{CSetEntityMetadata, Metadata};
use pumpkin_protocol::{
    BClientPacket, ClientPacket, IdOr, SoundEvent,
    bedrock::{
        client::{
            block_event::CBlockEvent as CBedrockBlockEvent,
            creative_content::{
                CCreativeContent, CreativeCategory, CreativeGroupInfoPayload,
                CreativeItemEntryPayload,
            },
            level_sound_event::CLevelSoundEvent,
            player_list::CPlayerList,
            remove_actor::CRemoveActor,
            start_game::{Experiments, GamePublishSetting, LevelSettings},
            update_attributes::{AttributeData, CUpdateAttributes},
        },
        server::{
            actor_event::{ActorEventID, SActorEvent},
            text::SText,
        },
    },
    codec::{var_int::VarInt, var_long::VarLong, var_uint::VarUInt, var_ulong::VarULong},
    java::{
        self,
        client::play::{
            CBlockEntityData, CDamageEvent, CEntityStatus, CGameEvent, CLogin, CMultiBlockUpdate,
            CPlayerInfoUpdate, CRemoveEntities, CRemovePlayerInfo, CSetSelectedSlot, CSoundEffect,
            GameEvent, InitChat, PlayerAction, PlayerInfoFlags,
        },
        server::play::SChatMessage,
    },
};
use pumpkin_protocol::{
    codec::item_stack_seralizer::ItemStackSerializer,
    java::client::play::{
        CBlockEvent, CParticle, CRemoveMobEffect, CSetEquipment, CUpdateMobEffect,
    },
};
use pumpkin_region::section_of;
use pumpkin_util::resource_location::ResourceLocation;
use pumpkin_util::text::{TextComponent, color::NamedColor};
use pumpkin_util::version::JavaMinecraftVersion;
use pumpkin_util::{
    Difficulty,
    math::{boundingbox::BoundingBox, position::BlockPos, vector3::Vector3},
};
use pumpkin_util::{
    math::{position::chunk_section_from_pos, vector2::Vector2},
    random::{RandomImpl, get_seed, legacy_rand::LegacyRand, xoroshiro128::Xoroshiro},
};
use pumpkin_world::world::{GetBlockError, WorldPortalExt};
use pumpkin_world::{
    CURRENT_BEDROCK_MC_VERSION, biome,
    chunk::{
        io::{Dirtiable, write_failed},
        palette::bedrock_water_state,
    },
};
use pumpkin_world::{chunk::ChunkData, chunk_system::ChunkPos, world::BlockAccessor};
use pumpkin_world::{
    level::{ChunkSaveHook, Level, LoadedChunkChange, UnloadHoldArea},
    tick::{TickPriority, order},
};
pub use pumpkin_world::{
    world::BlockFlags,
    world_info::{LevelData, WorldRules},
};
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{RngExt, rng};
use scoreboard::SharedScoreboard;
use time::LevelTime;

pub mod block_placer;
pub mod border;
pub mod bossbar;
pub use bossbar::custom_bossbar;
pub mod end;
pub use end::{dragon_fight, end_podium};
pub mod environment;
mod players;
pub(crate) use players::player_touch::pickup_area;
pub mod scoreboard;

pub use environment::{EnvironmentAttributes, brightness, sleep_status, time, weather};
pub use pumpkin_data::environment_attribute::{Activity, MoonPhase};

use crate::plugin::api::events::entity::{
    creature_spawn::CreatureSpawnReason, entity_spawn::EntitySpawnEvent,
};
use crate::plugin::api::events::player::player_teleport::TeleportCause;
use crate::plugin::api::events::world::{
    lightning_strike::{LightningCause, LightningStrikeEvent},
    time_skip::TimeSkipReason,
    weather_change::WeatherCause,
};
use crate::plugin::api::events::{Cancellable, Payload};
use crate::server::tick_rate_manager::RegionTurn;
use crate::world::natural_spawner::{SpawnState, SpawnableCategories, spawn_for_chunk};
use crate::world::players::player_touch::{pickup_body, touch_entities};
use crate::world::region::{Phase, PhaseTimer, RegionJobs, RegionState, RemoteEffect, TickState};
use pumpkin_config::lighting::LightingEngineConfig;
use pumpkin_data::effect::StatusEffect;
use pumpkin_world::chunk::ChunkHeightmapType::{self, MotionBlocking, WorldSurface};
use pumpkin_world::tick::TickArea;
use uuid::Uuid;
use weather::Weather;

pub(crate) const MAX_LIGHT_LEVEL: u8 = 15;
pub(crate) const POI_TYPE_TEST_INSTANCE: &str = "minecraft:test_instance";
/// How long a tick waits when the chunk next to its block is still being loaded.
const NEIGHBOR_RETRY_TICKS: i32 = 5;
/// The farthest that a flowing fluid looks for a hole.
const FLUID_REACH: i32 = 5;
/// Java: `FlatLevelSource.getSeaLevel`.
const FLAT_SEA_LEVEL: i32 = -63;

const LIGHTNING_ROD_SEARCH_RADIUS: i32 = 128;
/// Ticks between two cleanups of the chunks nobody needs.
const CLEANUP_INTERVAL: i64 = 100;
/// How far a world event reaches, in blocks.
const WORLD_EVENT_RANGE: f64 = 64.0;
/// How far from a player a global world event is placed at most, in blocks.
const GLOBAL_EVENT_DISTANCE: f64 = 32.0;
pub const MOON_BRIGHTNESS_PER_PHASE: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

const fn bedrock_dimension_id(dimension: &Dimension) -> i32 {
    match dimension.minecraft_name.as_bytes() {
        b"minecraft:the_nether" => 1,
        b"minecraft:the_end" => 2,
        _ => 0,
    }
}

fn bedrock_chest_block_actor(state_id: BlockStateId, position: BlockPos) -> Option<NbtCompound> {
    crate::block::entities::chest_like_block_entity::build_chest_actor(position, state_id, None)
}

fn tick_entity(entity: &dyn EntityBase, server: &Server) {
    let base = entity.get_entity();
    let Some(_claim) = base.claim_tick() else {
        return;
    };
    base.tick_count.fetch_add(1, Relaxed);
    // Vanilla `rideTick`: a rider starts its tick without motion.
    if base.has_vehicle() {
        base.velocity.store(Vector3::default());
    }
    entity.tick(entity, server);
}

fn tick_passengers(vehicle: &dyn EntityBase, ticking: &FxHashSet<i32>, server: &Server) {
    let base = vehicle.get_entity();
    let passengers = base
        .passengers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for passenger in passengers {
        let rider = passenger.get_entity();
        if rider.is_removed()
            || rider
                .get_vehicle()
                .is_none_or(|current| current.get_entity().entity_id != base.entity_id)
        {
            continue;
        }
        if passenger.get_player().is_some() {
            // Players already ran their gameplay tick in the player phase.
            crate::entity::position_rider(vehicle, passenger.as_ref());
        } else {
            let active = ticking.contains(&rider.entity_id);
            if active {
                tick_entity(passenger.as_ref(), server);
                if rider.is_removed() {
                    continue;
                }
            }
            crate::entity::ride_tick(passenger.as_ref());
            if !active {
                // Keep positioning inactive riders without ticking their subtree.
                crate::entity::ride_tick_riders(passenger.as_ref());
                continue;
            }
        }
        tick_passengers(passenger.as_ref(), ticking, server);
    }
}

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

impl PumpkinError for GetBlockError {
    fn is_kick(&self) -> bool {
        false
    }

    fn severity(&self) -> tracing::Level {
        tracing::Level::WARN
    }

    fn client_kick_reason(&self) -> Option<String> {
        None
    }
}

/// Represents a Minecraft world, containing entities, players, and the underlying level data.
///
/// Each dimension (Overworld, Nether, End) typically has its own `World`.
///
/// **Key Responsibilities:**
///
/// - Manages the `Level` instance for handling chunk-related operations.
/// - Stores and tracks active `Player` entities within the world.
/// - Provides a central hub for interacting with the world's entities and environment.
pub(crate) struct PendingPortalTeleport {
    entity_id: i32,
    cause: TeleportCause,
    transition: portal::PortalDestination,
}

/// Somebody on the way into a world, see [`World::let_in`].
pub(crate) struct Entering(Arc<World>);

impl Drop for Entering {
    fn drop(&mut self) {
        self.0.entering.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A traveller waiting for the place where it arrives.
pub(crate) struct PendingArrival {
    pub source_world: Arc<World>,
    pub entity_id: i32,
    pub site: portal::ArrivalSite,
}

/// What plugins have stored on a world, in the folder of its dimension.
const CUSTOM_DATA_FILE: &str = "pumpkin_custom_data.nbt";

/// Where the dimensions of a world folder used to share one file. It belongs to the overworld, or
/// to a world that is alone in its folder.
fn shared_custom_data(
    folder: &pumpkin_world::level::LevelFolder,
    dimension: &Dimension,
) -> Option<std::path::PathBuf> {
    let overworld = Level::dimension_folder(&folder.root_folder, &Dimension::OVERWORLD);
    let is_owner = *dimension == Dimension::OVERWORLD || !overworld.join("region").exists();
    is_owner.then(|| folder.root_folder.join(CUSTOM_DATA_FILE))
}

/// Pumpkin's own world data, empty when missing or unreadable.
fn read_custom_data(level: &Level, dimension: &Dimension) -> NbtCompound {
    let folder = &level.level_folder;
    let own = folder.dim_folder.join(CUSTOM_DATA_FILE);
    let file = shared_custom_data(folder, dimension)
        .filter(|_| !own.exists())
        .unwrap_or(own);
    let read = std::fs::read(&file).map_err(|error| (error.kind(), error.to_string()));
    let read = read.and_then(|bytes| {
        pumpkin_nbt::Nbt::read(&mut pumpkin_nbt::deserializer::NbtReadHelperJava::new(
            &mut std::io::Cursor::new(bytes),
        ))
        .map_err(|error| (std::io::ErrorKind::InvalidData, error.to_string()))
    });
    match read {
        Ok(nbt) => nbt.root_tag,
        Err((std::io::ErrorKind::NotFound, _)) => NbtCompound::new(),
        Err((_, error)) => {
            // The next save would write over it.
            let kept = file.with_extension("nbt.damaged");
            let kept = std::fs::rename(&file, &kept).map_or(file, |()| kept);
            tracing::error!(
                "Can't read what plugins stored on a world, it is kept in {}: {error}",
                kept.display()
            );
            NbtCompound::new()
        }
    }
}

/// Vanilla `LevelTicks.toRunThisTick` with its lazy `toRunThisTickSet`.
#[derive(Default)]
struct BlockTicksThisTick {
    ticks: Vec<OrderedTick<&'static Block>>,
    next: usize,
    /// Ticks not run yet, built on the first query.
    set: FxHashSet<(BlockPos, BlockId)>,
}

impl BlockTicksThisTick {
    const fn start(&mut self, ticks: &mut Vec<OrderedTick<&'static Block>>) {
        std::mem::swap(&mut self.ticks, ticks);
        self.next = 0;
    }

    fn next(&mut self) -> Option<(BlockPos, &'static Block, TickPriority)> {
        let tick = self.ticks.get(self.next)?;
        let entry = (tick.position, tick.value, tick.priority);
        self.next += 1;
        if !self.set.is_empty() {
            self.set.remove(&(entry.0, entry.1.id));
        }
        Some(entry)
    }

    fn finish(&mut self, ticks: &mut Vec<OrderedTick<&'static Block>>) {
        std::mem::swap(&mut self.ticks, ticks);
        self.next = 0;
        self.set.clear();
    }

    fn contains(&mut self, pos: BlockPos, block: BlockId) -> bool {
        if self.set.is_empty() && self.next < self.ticks.len() {
            let remaining = &self.ticks[self.next..];
            self.set
                .extend(remaining.iter().map(|tick| (tick.position, tick.value.id)));
        }
        self.set.contains(&(pos, block))
    }
}

/// Entity chunks that are being read, or that were refused at a time.
#[derive(Default)]
struct EntityChunkRequests(FxHashMap<Vector2<i32>, Option<Instant>>);

impl EntityChunkRequests {
    /// Whether to read the chunk now. A refused one is tried again after a while, like its terrain.
    fn start(&mut self, pos: Vector2<i32>) -> bool {
        let is_waiting = self.0.get(&pos).is_some_and(|refused| {
            refused.is_none_or(|refused| refused.elapsed() < REFUSED_RETRY_DELAY)
        });
        if !is_waiting {
            self.0.insert(pos, None);
        }
        !is_waiting
    }

    fn finish(&mut self, pos: Vector2<i32>, was_read: bool) {
        if was_read {
            self.0.remove(&pos);
        } else {
            self.0.insert(pos, Some(Instant::now()));
        }
    }
}

#[repr(C)]
pub struct World {
    /// Represents the World's Unique Identifier
    pub uuid: Uuid,
    /// The underlying level, responsible for chunk management and terrain generation.
    pub level: Arc<Level>,
    /// The game rules and the difficulty of this world. Change them with `update_rules`.
    pub level_info: ArcSwap<WorldRules>,
    /// The `level.dat` of the folder, which all dimensions in it share.
    pub folder_info: Arc<ArcSwap<LevelData>>,
    limits: limits::WorldLimits,
    pub(crate) metadata_save: Arc<std::sync::Mutex<()>>,
    /// A map of active players within the world, keyed by their unique UUID.
    pub players: ArcSwap<Vec<Arc<Player>>>,
    /// Players watching the end credits after leaving this world through the End's exit
    /// portal. Like vanilla `removePlayerImmediately` they are out of the level (not
    /// ticked, tracked or counted here) but still online, so the server finds them.
    pub players_in_credits: ArcSwap<Vec<Arc<Player>>>,
    /// The active entities within the world. This does not include players.
    pub entities: Arc<EntityStore>,
    pub(crate) player_index: Arc<PlayerIndex>,
    pub(crate) random: std::sync::Mutex<LegacyRand>,
    /// The server's scoreboard. Every world shares it, as vanilla's `ServerLevel.getScoreboard`
    /// returns the server's.
    pub scoreboard: Arc<SharedScoreboard>,
    /// The world's worldborder, defining the playable area and controlling its expansion or contraction.
    pub worldborder: std::sync::Mutex<Worldborder>,
    /// The world's time, including counting ticks for weather, time cycles, and statistics.
    pub level_time: std::sync::Mutex<LevelTime>,
    /// The type of dimension the world is in.
    pub dimension: Dimension,
    pub sea_level: i32,
    pub min_y: i32,
    /// The world's weather, including rain and thunder levels.
    pub weather: std::sync::Mutex<Weather>,
    sleep_status: std::sync::Mutex<sleep_status::SleepStatus>,
    /// Block Behaviour
    pub block_registry: Arc<BlockRegistry>,
    pub server: Weak<Server>,
    /// Persisted vanilla POI storage for portals, test controllers, and other block POIs.
    pub portal_poi: Arc<std::sync::Mutex<portal::PortalPoiStorage>>,
    portal_tickets: std::sync::Mutex<FxHashMap<Vector2<i32>, i64>>,
    poi_chunk_receiver: std::sync::Mutex<Receiver<(ChunkPos, Weak<ChunkData>)>>,
    /// Villager job sites and their current owners.
    pub wandering_trader_spawner: wandering_trader_spawner::WanderingTraderSpawner,
    pub patrol_spawner: patrol_spawner::PatrolSpawner,
    pub phantom_spawner: phantom_spawner::PhantomSpawner,
    pub cat_spawner: cat_spawner::CatSpawner,
    pub village_siege: village_siege::VillageSiege,
    /// Active raids in this world.
    pub raids: std::sync::Mutex<raid::Raids>,
    /// Serializes `World::tick`'s `std::mem::take` window against `save_dimension_data` snapshots,
    /// `activate_entity_chunk` raider restoration, and active raid chunk retention.
    pub(crate) raids_tick_lock: std::sync::Mutex<()>,
    /// Serializes `save_dimension_data` snapshot capture and disk replacement so concurrent saves
    /// cannot rename an older snapshot over a newer one.
    dimension_data_save_lock: tokio::sync::Mutex<()>,
    /// The entities that a save wrote into chunks that are not live, although the world has them.
    /// Whatever reads such a chunk next has to leave these records out.
    dormant_records: std::sync::Mutex<FxHashMap<Vector2<i32>, Vec<Uuid>>>,
    /// End Dragon fight manager (only present in `THE_END` dimension).
    pub dragon_fight: Option<std::sync::Mutex<dragon_fight::DragonFight>>,
    pub(crate) regions: region::WorldRegions,
    /// `Server::unload_world` is ending this world.
    pub(crate) unloading: AtomicBool,
    /// How many are about to enter the world, see [`World::let_in`].
    entering: AtomicUsize,
    /// Held during a tick of the root region.
    root_tick: std::sync::Mutex<()>,
    /// The world does not tick any more.
    ended: AtomicBool,
    entity_limiter: entities::entity_limits::EntityLimiter,
    activation_limiter: redstone::activation_limit::ActivationLimiter,
    /// The entity ticking chunks of the whole world.
    pub active_chunks: RwLock<Arc<FxHashSet<Vector2<i32>>>>,
    pub(crate) navigation_change_sequence: std::sync::atomic::AtomicU64,
    active_chunk_tracker: std::sync::Mutex<ActiveChunkTracker>,
    pending_forced_entity_chunks: std::sync::Mutex<EntityChunkRequests>,
    pending_entity_chunks: std::sync::Mutex<EntityChunkRequests>,
    pub forced_chunks: std::sync::Mutex<FxHashSet<Vector2<i32>>>,
    /// Held while the forced chunks are saved, so that an older save never ends last.
    forced_chunks_save: tokio::sync::Mutex<()>,
    /// `GameTest` force leases, separate from persistent `/forceload` chunks.
    pub(crate) game_test_forced_chunks: std::sync::Mutex<FxHashMap<Vector2<i32>, usize>>,
    /// Chunks that plugins hold, apart from those that commands force.
    plugin_chunks: std::sync::Mutex<FxHashSet<Vector2<i32>>>,
    /// Chunks that are only here because a listener looked at them while they unloaded.
    chunks_reloaded_by_listeners: std::sync::Mutex<FxHashSet<Vector2<i32>>>,
    /// Mode changes temporarily replace the block entity, so the edit lock must outlive it.
    pub(crate) command_block_edit_lock: std::sync::Mutex<()>,
    /// Block entities indexed by chunk, so ticking only visits the currently
    /// active chunks instead of scanning every loaded block entity each tick.
    pub block_entities:
        DashMap<Vector2<i32>, FxHashMap<BlockPos, Arc<dyn BlockEntity>>, FxBuildHasher>,
    /// Subset of `block_entities` where `BlockEntity::is_ticking()` is true.
    ticking_block_entities:
        DashMap<Vector2<i32>, FxHashMap<BlockPos, Arc<dyn BlockEntity>>, FxBuildHasher>,
    /// Moving blocks, for their tick order and collisions.
    pub(crate) moving_blocks: redstone::moving_blocks::MovingBlocks,
    /// Persistent custom data for the world
    pub custom_data: std::sync::Mutex<NbtCompound>,
    /// Persistent custom data for block entities at specific positions
    pub custom_block_entity_data: DashMap<BlockPos, NbtCompound, FxBuildHasher>,
    /// Entity tracker responsible for tracking entity visibility and sending delta/status packets to watchers.
    pub entity_tracker: entity_tracker::EntityTracker,
}

#[derive(Clone, Copy)]
pub(crate) enum BlockBreakingProgress {
    Start { stage: i32, speed: f32 },
    Update { stage: i32, speed: Option<f32> },
    Stop,
}

impl PartialEq for World {
    fn eq(&self, other: &Self) -> bool {
        self.uuid == other.uuid
    }
}

impl Eq for World {}

/// A block that stands and whose neighbours and players don't know of it.
const SILENT_PLACEMENT: BlockFlags = BlockFlags::SKIP_BLOCK_ADDED_CALLBACK
    .union(BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK)
    .union(BlockFlags::UPDATE_KNOWN_SHAPE);

std::thread_local! {
    /// What this thread changes, while somebody wants to know.
    static CHANGES: RefCell<Option<RecordedChanges>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub(crate) struct RecordedChanges {
    /// In the order in which they have changed.
    pub blocks: Vec<ChangedBlock>,
    /// The items that would lie there. Nothing has spawned them yet.
    pub drops: Vec<(Vector3<f64>, ItemStack)>,
    /// Plugins were against a part of it.
    pub refused: bool,
}

std::thread_local! {
    /// The items that this thread drops, while it breaks a block for a player and a plugin wants
    /// to know.
    static MINED_DROPS: RefCell<Option<HeldDrops>> = const { RefCell::new(None) };
}

struct HeldDrops {
    world: Uuid,
    items: Vec<MinedDrop>,
}

struct MinedDrop {
    item: Arc<dyn EntityBase>,
    exemptions: (u32, u32),
}

impl MinedDrop {
    fn stack(&self) -> Option<&std::sync::Mutex<ItemStack>> {
        self.item
            .cast_any()
            .downcast_ref::<ItemEntity>()
            .map(ItemEntity::get_item_stack)
    }
}

/// Holds back the items that this thread drops. They are spawned when it is dropped.
struct MinedDrops<'a> {
    world: &'a Arc<World>,
    outer: Option<HeldDrops>,
    /// What the block had of its own.
    entity: Option<NbtCompound>,
    /// Nothing of it appears.
    is_refused: bool,
}

impl<'a> MinedDrops<'a> {
    fn hold(world: &'a Arc<World>, position: &BlockPos) -> Self {
        let mut entity = world.get_block_entity_nbt(position);
        if let Some(entity) = &mut entity
            && let Some(data) = world.custom_block_entity_data.get(position)
        {
            entity.put_compound("PumpkinCustomData", data.clone());
        }
        Self {
            world,
            entity,
            is_refused: false,
            outer: MINED_DROPS.replace(Some(HeldDrops {
                world: world.uuid,
                items: Vec::new(),
            })),
        }
    }

    /// Asks the plugins about the items.
    fn ask(mut self, player: &Arc<Player>, position: &BlockPos, state: BlockStateId) {
        let Some(server) = self.world.server.upgrade() else {
            return;
        };
        // What the listeners drop is not part of it.
        let mut drops = MINED_DROPS
            .replace(None)
            .map_or_else(Vec::new, |held| held.items);
        let stacks = drops
            .iter()
            .filter_map(|drop| {
                let stack = drop.stack()?.lock();
                Some(
                    stack
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone(),
                )
            })
            .collect();
        let mut event =
            BlockDropItemEvent::new(*position, self.world.clone(), Some(player.clone()), stacks);
        event.broken_state = Some(state);
        event.broken_entity = self.entity.take();
        event.entities = drops.iter().map(|drop| drop.item.clone()).collect();
        let event = server.plugin_manager.fire_blocking(&server, event);
        let mut items = if event.cancelled {
            Vec::new()
        } else {
            event.items
        }
        .into_iter();
        drops.retain(|drop| {
            let item = items.next().filter(|item| !item.is_empty());
            if let (Some(item), Some(stack)) = (&item, drop.stack()) {
                *stack
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = item.clone();
            }
            item.is_some() && !drop.item.get_entity().is_removed()
        });
        MINED_DROPS.set(Some(HeldDrops {
            world: self.world.uuid,
            items: drops,
        }));
        let world = self.world;
        drop(self);
        for added in items {
            world.drop_stack(position, added);
        }
    }
}

impl Drop for MinedDrops<'_> {
    fn drop(&mut self) {
        let drops = MINED_DROPS.replace(self.outer.take());
        if self.is_refused {
            return;
        }
        for MinedDrop {
            item,
            mut exemptions,
        } in drops.into_iter().flat_map(|held| held.items)
        {
            entity_limits::swap_exemptions(&mut exemptions);
            self.world.spawn_entity(item);
            entity_limits::swap_exemptions(&mut exemptions);
        }
    }
}

/// Puts back what was recorded outside, after a panic too.
struct OuterChanges(Option<RecordedChanges>);

impl Drop for OuterChanges {
    fn drop(&mut self) {
        CHANGES.set(self.0.take());
    }
}

pub(crate) struct ChangedBlock {
    pub position: BlockPos,
    old: BlockStateId,
    pub new: BlockStateId,
}

struct BlockChange {
    previous: BlockStateId,
    outgoing_entity: Option<Arc<dyn BlockEntity>>,
}

fn detach_before_callbacks(old: &Block, new: &Block) -> bool {
    old == &Block::CREAKING_HEART
        || old == &Block::SCULK_SHRIEKER
        // A moving block must not be saved without its entity.
        || old == &Block::MOVING_PISTON
        || (old.has_block_entity() && old.block_entity_type == new.block_entity_type)
}

pub(crate) enum BlockEntityLookup {
    Unloaded,
    Loaded(Option<Arc<dyn BlockEntity>>),
}

impl World {
    /// The first block coordinate that is too far out, on the X and Z axis.
    const MAX_HORIZONTAL: i32 = 30_000_000;
    const TAB_LIST_ADD_FLAGS: u8 = PlayerInfoFlags::ADD_PLAYER.bits()
        | PlayerInfoFlags::UPDATE_LISTED.bits()
        | PlayerInfoFlags::UPDATE_GAME_MODE.bits()
        | PlayerInfoFlags::UPDATE_LATENCY.bits()
        | PlayerInfoFlags::UPDATE_DISPLAY_NAME.bits()
        | PlayerInfoFlags::UPDATE_LIST_PRIORITY.bits()
        | PlayerInfoFlags::UPDATE_HAT.bits();

    #[must_use]
    pub fn is_flat(&self) -> bool {
        // Vanilla ServerLevel.isFlat uses the Overworld generator for every dimension.
        let overworld_id = Dimension::OVERWORLD.minecraft_name;
        if let Some(server) = self.server.upgrade()
            && let Some(overworld) = server
                .worlds
                .load()
                .iter()
                .find(|world| world.dimension.minecraft_name == overworld_id)
        {
            return matches!(
                overworld.level.world_gen().as_ref(),
                WorldGenerator::Flat(_)
            );
        }
        if self.dimension.minecraft_name == overworld_id {
            return matches!(self.level.world_gen().as_ref(), WorldGenerator::Flat(_));
        }
        self.folder_info
            .load()
            .world_gen_settings
            .dimensions
            .get(overworld_id)
            .is_some_and(|dimension| dimension.generator.generator_type == "minecraft:flat")
    }

    pub async fn get_block_state_id_async(&self, position: &BlockPos) -> BlockStateId {
        if !self.is_in_build_limit(*position) {
            return Block::AIR.default_state.id;
        }

        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        self.level
            .get_or_fetch_chunk(chunk_coordinate, |chunk| {
                chunk
                    .section
                    .get_block_absolute_y(relative.x as usize, relative.y, relative.z as usize)
                    .unwrap_or(Block::AIR.default_state.id)
            })
            .await
    }

    pub async fn get_block_state_async(&self, position: &BlockPos) -> &'static BlockState {
        let id = self.get_block_state_id_async(position).await;
        BlockState::from_id(id)
    }

    pub async fn get_heightmap_height_async(
        &self,
        height_map: ChunkHeightmapType,
        x: i32,
        z: i32,
    ) -> i32 {
        let chunk_pos = Vector2::new(x >> 4, z >> 4);
        self.level
            .get_or_fetch_chunk(chunk_pos, |chunk| {
                chunk
                    .heightmap
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(height_map, x, z, self.min_y)
            })
            .await
    }

    /// Gives the world another id if one of these has the same, because its folder is a copy.
    pub fn keep_id_apart(&mut self, others: &[Arc<Self>]) {
        if others.iter().any(|other| other.uuid == self.uuid) {
            let folder = &self.level.level_folder.dim_folder;
            warn!(
                "{} is a copy of another world, so it gets an id of its own",
                folder.display()
            );
            self.uuid = Uuid::new_v4();
            uid::write_world_uid(folder, self.uuid);
        }
    }

    #[must_use]
    fn read_rules(
        info: &LevelData,
        dimension: &Dimension,
        folder: &Path,
        server: &Weak<Server>,
    ) -> WorldRules {
        let mut rules = WorldRules::read(info, dimension.minecraft_name, folder);
        if server
            .upgrade()
            .is_some_and(|server| server.basic_config.hardcore)
        {
            rules.difficulty = Difficulty::Hard;
            rules.difficulty_locked = true;
        }
        rules
    }

    pub fn load(
        level: Arc<Level>,
        folder_info: Arc<ArcSwap<LevelData>>,
        dimension: Dimension,
        block_registry: Arc<BlockRegistry>,
        server: Weak<Server>,
    ) -> Self {
        // TODO
        let generation_settings = NoiseSettings::from_dimension(&dimension);
        let sea_level = if matches!(level.world_gen().as_ref(), WorldGenerator::Flat(_)) {
            FLAT_SEA_LEVEL
        } else {
            generation_settings.sea_level
        };
        let level_time = LevelTime::for_dimension(&dimension, &folder_info.load());

        // POI regions are loaded from disk when queried.
        let folder = &level.level_folder;
        let portal_poi = portal::PortalPoiStorage::new(folder.poi_folder.clone());
        let poi_chunk_receiver = level.chunk_listener.add_global_chunk_listener();
        let custom_data = read_custom_data(&level, &dimension);

        let scoreboard = server.upgrade().map_or_else(Arc::default, |server| {
            let _ = level.rt_handle.set(server.runtime.clone());
            server.scoreboard.clone()
        });

        let dimension_folder = &folder.dim_folder;
        let rules = Self::read_rules(&folder_info.load(), &dimension, dimension_folder, &server);
        let dragon_fight = dragon_fight::DragonFight::for_dimension(&level, &dimension);
        let forced_chunks: FxHashSet<_> =
            read_forced_chunks(dimension_folder).into_iter().collect();
        let raids = raid::Raids::from_save_data(read_raids(dimension_folder));
        let worldborder =
            take_saved_data(dimension_folder, border::SAVE_FILE, Worldborder::from_nbt)
                .unwrap_or_else(|| {
                    let level = folder_info.load();
                    Worldborder::of_level((dimension == Dimension::OVERWORLD).then_some(&level))
                });
        let weather = Weather::load(folder, dimension == Dimension::OVERWORLD);
        let mut chunk_loading = level
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &pos in &forced_chunks {
            chunk_loading.add_force_ticket(pos);
        }
        chunk_loading.send_change();
        drop(chunk_loading);

        let is_overworld = dimension == Dimension::OVERWORLD;
        let uuid = uid::world_uid(&folder.root_folder, dimension_folder, is_overworld);

        let regions = region::WorldRegions::new(level_time.world_age);
        Self {
            uuid,
            level,
            level_info: ArcSwap::from_pointee(rules),
            folder_info,
            limits: limits::WorldLimits::default(),
            metadata_save: Arc::default(),
            players: ArcSwap::new(Arc::new(Vec::new())),
            players_in_credits: ArcSwap::new(Arc::new(Vec::new())),
            entities: Arc::default(),
            player_index: Arc::default(),
            random: std::sync::Mutex::new(LegacyRand::from_seed(get_seed())),
            scoreboard,
            worldborder: std::sync::Mutex::new(worldborder),
            level_time: std::sync::Mutex::new(level_time),
            dimension,
            weather: std::sync::Mutex::new(weather),
            sleep_status: std::sync::Mutex::new(sleep_status::SleepStatus::default()),
            block_registry,
            sea_level,
            min_y: i32::from(generation_settings.shape.min_y),
            portal_poi: Arc::new(std::sync::Mutex::new(portal_poi)),
            portal_tickets: std::sync::Mutex::default(),
            poi_chunk_receiver: std::sync::Mutex::new(poi_chunk_receiver),
            wandering_trader_spawner: wandering_trader_spawner::WanderingTraderSpawner::default(),
            patrol_spawner: patrol_spawner::PatrolSpawner::default(),
            phantom_spawner: phantom_spawner::PhantomSpawner::default(),
            cat_spawner: cat_spawner::CatSpawner::default(),
            village_siege: village_siege::VillageSiege::default(),
            raids: std::sync::Mutex::new(raids),
            raids_tick_lock: std::sync::Mutex::new(()),
            dimension_data_save_lock: tokio::sync::Mutex::new(()),
            dormant_records: std::sync::Mutex::default(),
            dragon_fight,
            regions,
            unloading: AtomicBool::new(false),
            entering: AtomicUsize::new(0),
            root_tick: std::sync::Mutex::new(()),
            ended: AtomicBool::new(false),
            entity_limiter: entities::entity_limits::EntityLimiter::default(),
            activation_limiter: redstone::activation_limit::ActivationLimiter::default(),
            active_chunks: RwLock::new(Arc::default()),
            navigation_change_sequence: std::sync::atomic::AtomicU64::new(0),
            active_chunk_tracker: std::sync::Mutex::new(ActiveChunkTracker::default()),
            pending_forced_entity_chunks: std::sync::Mutex::default(),
            pending_entity_chunks: std::sync::Mutex::default(),
            forced_chunks: std::sync::Mutex::new(forced_chunks),
            forced_chunks_save: tokio::sync::Mutex::new(()),
            game_test_forced_chunks: std::sync::Mutex::new(FxHashMap::default()),
            plugin_chunks: std::sync::Mutex::default(),
            chunks_reloaded_by_listeners: std::sync::Mutex::default(),
            server,
            command_block_edit_lock: std::sync::Mutex::new(()),
            block_entities: DashMap::default(),
            ticking_block_entities: DashMap::default(),
            moving_blocks: redstone::moving_blocks::MovingBlocks::default(),
            custom_data: std::sync::Mutex::new(custom_data),
            custom_block_entity_data: DashMap::default(),
            entity_tracker: entity_tracker::EntityTracker::new(),
        }
    }

    fn finish_sculk_veins(
        self: &Arc<Self>,
        loaded: &FxHashSet<ChunkPos>,
        wet_retries: Vec<ChunkPos>,
    ) {
        if loaded.is_empty() && wet_retries.is_empty() {
            return;
        }
        let Some(water) = self.block_registry.get_pumpkin_fluid(Fluid::WATER.id) else {
            return;
        };
        let mut owners: FxHashSet<_> = wet_retries.into_iter().collect();
        for pos in loaded {
            for x in pos.x - 1..=pos.x + 1 {
                for z in pos.y - 1..=pos.y + 1 {
                    owners.insert(ChunkPos::new(x, z));
                }
            }
        }
        for owner in owners {
            if let Some(chunk) = self.level.read_chunk_sync(&owner, Arc::clone) {
                self.finish_chunk_veins(&chunk, |pos| {
                    water.on_scheduled_tick(self, &Fluid::WATER, &pos);
                });
            }
        }
    }

    fn retry_wet_veins(&self, owner: ChunkPos) {
        self.post(owner, |mail| mail.wet_vein_retries.push(owner));
    }

    fn finish_chunk_veins(self: &Arc<Self>, chunk: &Arc<ChunkData>, tick_water: impl Fn(BlockPos)) {
        use pumpkin_world::generation::feature::features::sculk::vein::VeinRules;

        // Skip the common case without a reservation. The tick and /forceload
        // can both consume load notices, so only copy the queue under reservation.
        let data = || {
            chunk
                .custom_data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if !data().child_tags.contains_key(VeinRules::PENDING_VEINS) {
            return;
        }
        let Some(_owner) = self.level.reserve_vein_owner(chunk) else {
            // Another flow may be using this owner as its outlet.
            self.retry_wet_veins(ChunkPos::new(chunk.x, chunk.z));
            return;
        };
        let (mut pending, mut ticked) = {
            let data = data();
            let Some(pending) = data.get_long_array(VeinRules::PENDING_VEINS) else {
                return;
            };
            (
                pending.to_vec(),
                data.get_long_array(Self::TICKED_VEINS)
                    .unwrap_or_default()
                    .as_chunks::<2>()
                    .0
                    .to_vec(),
            )
        };
        let previous_ticks = ticked.len();
        let mut completed = 0;
        for &packed in &pending {
            let pos = BlockPos::from_i64(packed);
            if pos.chunk_position() == ChunkPos::new(chunk.x, chunk.z)
                && self.is_in_build_limit(pos)
                && !self.finish_wet_vein(chunk, pos, &mut ticked, &tick_water)
            {
                // Later fluid ticks can change the faces this entry still needs to check.
                break;
            }
            ticked.retain(|&[mark, _]| mark != packed);
            completed += 1;
        }
        if completed != 0 || previous_ticks != ticked.len() {
            pending.drain(..completed);
            let mut data = data();
            for (key, positions) in [
                (VeinRules::PENDING_VEINS, pending),
                (Self::TICKED_VEINS, ticked.into_flattened()),
            ] {
                if positions.is_empty() {
                    data.child_tags.remove(key);
                } else {
                    data.put(key, NbtTag::LongArray(positions));
                }
            }
            chunk.mark_dirty(true);
        }
    }

    // Pairs of position and original face mask when a nested break left water.
    // Zero means no residual water to remove. Never persist registry ordinals.
    const TICKED_VEINS: &str = "pumpkin:sculk_vein_fluid_ticked";

    fn tick_vein_water(
        self: &Arc<Self>,
        pos: BlockPos,
        initial: BlockStateId,
        region: &[(ChunkPos, Arc<ChunkData>)],
        ticked: &mut Vec<[i64; 2]>,
        tick_water: &impl Fn(BlockPos),
    ) -> Option<i64> {
        use pumpkin_world::generation::feature::features::sculk::vein::VeinRules;
        if let Some(&[_, faces]) = ticked.iter().find(|mark| mark[0] == pos.as_long()) {
            return Some(faces);
        }
        // An outlet can be in a different chunk. Keep the loaded fluid search
        // area published until the callback has written its chosen outlets.
        let mut neighbors = Vec::new();
        for (key, chunk) in region {
            if *key != pos.chunk_position() {
                neighbors.push(self.level.reserve_vein_owner(chunk)?);
            }
        }
        tick_water(pos);
        let current = self.get_block_state_id_if_loaded(&pos);
        if current == Some(initial) {
            // Java ticks liquid blocks after their fluid. For sculk growth,
            // the neighbor shape pass schedules water without changing the block.
            if initial == Block::WATER.default_state.id {
                if let Some(handler) = self.block_registry.get_pumpkin_block(Block::WATER.id) {
                    handler.on_scheduled_tick(OnScheduledTickArgs {
                        world: self,
                        block: &Block::WATER,
                        state_id: initial,
                        position: &pos,
                    });
                }
            } else if initial.to_block_id() != Block::SCULK_VEIN.id {
                self.update_from_neighbor_shapes(initial, &pos);
            }
        }
        drop(neighbors);
        let faces = if initial.to_block_id() == Block::SCULK_VEIN.id
            && current == Some(Block::WATER.default_state.id)
        {
            BlockDirection::all()
                .into_iter()
                .filter(|&face| VeinRules::has_face(initial, face))
                .fold(0i64, |mask, face| mask | (1 << face.to_index()))
        } else {
            0
        };
        ticked.push([pos.as_long(), faces]);
        Some(faces)
    }

    fn loaded_vein_region(
        &self,
        owner: &Arc<ChunkData>,
        pos: BlockPos,
    ) -> Option<Vec<(ChunkPos, Arc<ChunkData>)>> {
        // The fluid search reaches slope_find_distance + 1. Include the
        // neighbors of its outlets for nested shape updates.
        let reach = i32::from(
            Fluid::WATER
                .flow_in(self.dimension.fast_lava)
                .slope_find_distance,
        ) + 2;
        let mut region = Vec::with_capacity(4);
        for x in (pos.0.x - reach) >> 4..=(pos.0.x + reach) >> 4 {
            for z in (pos.0.z - reach) >> 4..=(pos.0.z + reach) >> 4 {
                let key = ChunkPos::new(x, z);
                let chunk = self.level.read_chunk_sync(&key, Arc::clone)?;
                if key == pos.chunk_position() && !Arc::ptr_eq(&chunk, owner) {
                    return None;
                }
                region.push((key, chunk));
            }
        }
        Some(region)
    }

    fn finish_wet_vein(
        self: &Arc<Self>,
        owner: &Arc<ChunkData>,
        pos: BlockPos,
        ticked: &mut Vec<[i64; 2]>,
        tick_water: &impl Fn(BlockPos),
    ) -> bool {
        use pumpkin_world::generation::feature::features::sculk::vein::VeinRules;

        let Some(initial) = self.get_block_state_id_if_loaded(&pos) else {
            return false;
        };
        let source = Block::WATER.default_state.id;
        let wet = |state: BlockStateId| {
            state.to_block_id() == Block::SCULK_VEIN.id && state.is_waterlogged()
        };
        if !VeinRules::needs_water_tick(initial) {
            return true;
        }
        let Some(region) = self.loaded_vein_region(owner, pos) else {
            return false;
        };
        let still_loaded = || {
            region.iter().all(|(key, chunk)| {
                self.level
                    .read_chunk_sync(key, |current| Arc::ptr_eq(chunk, current))
                    == Some(true)
            })
        };
        let Some(residual) = self.tick_vein_water(pos, initial, &region, ticked, tick_water) else {
            self.retry_wet_veins(pos.chunk_position());
            return false;
        };
        if !still_loaded() {
            return false;
        }
        let Some(current) = self.get_block_state_id_if_loaded(&pos) else {
            return false;
        };
        // Nested flow can already have removed a subset of the original
        // faces. Never restore one, or replace a new block placed by a callback.
        let supported = |face: BlockDirection| {
            let support = pos.offset(face.to_offset());
            self.get_block_state_id_if_loaded(&support)
                .is_some_and(|id| VeinRules::supports_face(id.to_state(), face))
        };
        let updated = if current == source && residual != 0 {
            if BlockDirection::all()
                .into_iter()
                .any(|face| residual & (1 << face.to_index()) != 0 && supported(face))
            {
                return still_loaded();
            }
            BlockStateId::AIR
        } else if wet(current)
            && wet(initial)
            && BlockDirection::all().into_iter().all(|face| {
                !VeinRules::has_face(current, face) || VeinRules::has_face(initial, face)
            })
        {
            VeinRules::supported_state(current, supported)
        } else {
            return true;
        };
        if !still_loaded() {
            return false;
        }
        // This chunk may already be visible outside simulation distance.
        if updated != current
            && self
                .set_block_state_if(
                    &pos,
                    updated,
                    BlockFlags::NOTIFY_LISTENERS | BlockFlags::UPDATE_KNOWN_SHAPE,
                    |observed| observed == current,
                )
                .is_none()
        {
            self.retry_wet_veins(pos.chunk_position());
            return false;
        }
        if !still_loaded() {
            return false;
        }
        if updated != BlockStateId::AIR && self.get_block_state_id_if_loaded(&pos) == Some(updated)
        {
            let flow = Fluid::WATER.flow_in(self.dimension.fast_lava);
            self.schedule_fluid_tick(&Fluid::WATER, pos, flow.tick_delay, TickPriority::Normal);
        }
        true
    }

    /// Sends a loaded chunk again to everybody who has it. Returns `false` if it is not loaded.
    pub fn resend_chunk(&self, position: Vector2<i32>) -> bool {
        let Some(chunk) = self.level.read_chunk_sync(&position, Arc::clone) else {
            return false;
        };
        let biomes = section_biomes(&chunk, &self.level);
        let packet = CChunkData::new(&chunk, &biomes, self.dimension.has_skylight);
        self.broadcast_to_chunk_except(position, &[], &packet);
        true
    }

    /// Keeps a chunk loaded and ticking for plugins, or lets it go. Returns whether that is new.
    pub fn hold_chunk(self: &Arc<Self>, chunk: Vector2<i32>, hold: bool) -> bool {
        self.force(&self.plugin_chunks, chunk, hold)
    }

    /// Keeps a chunk loaded and ticking, or lets it go. Returns whether that is new.
    pub fn set_chunk_forced(self: &Arc<Self>, chunk: Vector2<i32>, forced: bool) -> bool {
        self.force(&self.forced_chunks, chunk, forced)
    }

    fn force(
        self: &Arc<Self>,
        chunks: &std::sync::Mutex<FxHashSet<Vector2<i32>>>,
        chunk: Vector2<i32>,
        forced: bool,
    ) -> bool {
        let mut chunks = chunks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = if forced {
            chunks.insert(chunk)
        } else {
            chunks.remove(&chunk)
        };
        if !changed {
            return false;
        }
        // Still under the lock of the set, or two calls could leave a ticket behind.
        let mut loading = self
            .level
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if forced {
            loading.add_force_ticket(chunk);
        } else {
            loading.remove_force_ticket(chunk);
        }
        loading.send_change();
        drop(loading);
        drop(chunks);
        self.update_active_chunks();
        true
    }

    /// Moves the spawn point of the server into this world.
    pub fn set_spawn_location(self: &Arc<Self>, position: BlockPos, yaw: f32, pitch: f32) {
        let previous = self.folder_info.rcu(|current| {
            let mut info = (**current).clone();
            info.spawn_dimension = self.dimension.minecraft_name.to_string();
            info.spawn_x = position.0.x;
            info.spawn_y = position.0.y;
            info.spawn_z = position.0.z;
            info.spawn_yaw = yaw;
            info.spawn_pitch = pitch;
            info
        });
        let Some(server) = self.server.upgrade() else {
            return;
        };
        // Otherwise the next start of the server knows nothing of it.
        if let Err(error) = server.save_world_spawn(self) {
            error!("Failed to save the spawn point: {error}");
        }
        server.plugin_manager.fire_blocking(
            &server,
            crate::plugin::api::events::world::spawn_change::SpawnChangeEvent::new(
                self.clone(),
                BlockPos::new(previous.spawn_x, previous.spawn_y, previous.spawn_z),
                previous.spawn_yaw,
                previous.spawn_pitch,
                position,
                yaw,
                pitch,
            ),
        );
    }

    /// Lets chunks tick that something loaded since the last tick, or no longer needs. In a whole
    /// world the next tick does it if another thread calls this.
    pub fn update_active_chunks(self: &Arc<Self>) {
        if self.may_help_region() {
            self.update_tickets();
            self.activate_chunks(&self.regions.root);
        }
    }

    /// Recalculates which chunks tick and tells the regions what changed.
    #[expect(
        clippy::too_many_lines,
        reason = "active chunk tracking combines players and force tickets"
    )]
    fn update_tickets(self: &Arc<Self>) {
        let sim_dist = NonZero::<i32>::from(self.simulation_distance()).get();
        let players = self.players.load();
        let mut forced_chunks = self
            .forced_chunks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        self.collect_portal_chunks(&mut forced_chunks);
        forced_chunks.extend(
            self.plugin_chunks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter(),
        );
        forced_chunks.extend(
            self.game_test_forced_chunks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .keys()
                .copied(),
        );
        if let Some(fight) = &self.dragon_fight {
            let fight = fight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fight.has_players() {
                forced_chunks.extend(fight.arena_chunks());
            }
        }
        let mut tracker = self
            .active_chunk_tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut active_chunks = self
            .active_chunks
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut newly_active = Vec::new();
        let mut inactive = Vec::new();
        let mut current_players = FxHashSet::default();

        let spectators_generate_chunks =
            self.level_info.load().game_rules.spectators_generate_chunks;

        for player in players.iter() {
            if player.is_spectator() && !spectators_generate_chunks {
                continue;
            }
            let id = player.gameprofile.id;
            current_players.insert(id);
            tracker.update_player(
                id,
                ActivePlayerArea {
                    center: player.get_entity().chunk_pos.load(),
                    simulation_distance: sim_dist,
                },
                Arc::make_mut(&mut active_chunks),
                &mut newly_active,
                &mut inactive,
            );
        }
        let removed_players: Vec<_> = tracker
            .players
            .keys()
            .filter(|id| !current_players.contains(id))
            .copied()
            .collect();
        for id in removed_players {
            tracker.remove_player(id, Arc::make_mut(&mut active_chunks), &mut inactive);
        }
        tracker.sync_forced_chunks(
            &forced_chunks,
            Arc::make_mut(&mut active_chunks),
            &mut newly_active,
            &mut inactive,
        );
        drop(active_chunks);
        // Under the tracker lock, so the regions see the changes in order.
        self.regions.update_active(&newly_active, &inactive);
        drop(tracker);

        if self.regions.regionizer().is_none() {
            for pos in newly_active {
                self.post(pos, |mail| mail.loaded_chunks.push(pos));
            }
        }
        // An active position can unload and reload between drains, and the replacement chunk
        // needs its own migration.
        for change in self.level.loaded_chunk_changes() {
            match change {
                LoadedChunkChange::Loaded { pos, .. } => self.post(pos, |mail| {
                    mail.loaded_chunks.push(pos);
                    mail.chunk_changes.push(change);
                }),
                LoadedChunkChange::Unloaded(pos) => {
                    self.post(pos, |mail| mail.chunk_changes.push(change));
                }
            }
        }

        self.pending_forced_entity_chunks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0
            .retain(|pos, refused| refused.is_none() || forced_chunks.contains(pos));
        for pos in forced_chunks {
            if !self.level.is_chunk_loaded(&pos)
                || self
                    .level
                    .read_entity_chunk_sync(&pos, |chunk| chunk.live.load(Ordering::Acquire))
                    .unwrap_or(false)
            {
                continue;
            }
            let mut pending = self
                .pending_forced_entity_chunks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !pending.start(pos) {
                continue;
            }
            drop(pending);
            let world = self.clone();
            if self
                .level
                .spawn_task(async move {
                    let chunk = world.level.load_entity_chunk(pos).await;
                    let still_forced = [&world.forced_chunks, &world.plugin_chunks]
                        .into_iter()
                        .any(|chunks| {
                            chunks
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .contains(&pos)
                        })
                        || world
                            .game_test_forced_chunks
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .contains_key(&pos)
                        || world.has_portal_ticket(pos)
                        || world.dragon_fight.as_ref().is_some_and(|fight| {
                            let fight = fight
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            fight.has_players() && fight.arena_chunks().any(|chunk| chunk == pos)
                        });
                    if still_forced && let Some(chunk) = &chunk {
                        world.activate_entity_chunk(chunk);
                    }
                    world
                        .pending_forced_entity_chunks
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish(pos, chunk.is_some());
                })
                .is_none()
            {
                self.pending_forced_entity_chunks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .finish(pos, true);
            }
        }
    }

    /// Tells the plugins which chunks of `region` have loaded and unloaded. Only its own tick
    /// does this, because a listener may change blocks there and hold or load other chunks.
    fn announce_chunk_changes(self: &Arc<Self>, region: &Arc<RegionState>) {
        let changes = region.take(|mail| std::mem::take(&mut mail.chunk_changes));
        for change in changes {
            let (LoadedChunkChange::Loaded { pos, .. } | LoadedChunkChange::Unloaded(pos)) = change;
            if !self.owns(region, pos) {
                self.post(pos, |mail| mail.chunk_changes.push(change));
                continue;
            }
            let reloaded = |set: fn(&mut FxHashSet<Vector2<i32>>, Vector2<i32>) -> bool| {
                set(
                    &mut self
                        .chunks_reloaded_by_listeners
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                    pos,
                )
            };
            match change {
                LoadedChunkChange::Loaded { new, .. } => {
                    let known = reloaded(|chunks, pos| chunks.contains(&pos));
                    if known && !self.level.is_chunk_retained(&pos) {
                        continue;
                    }
                    reloaded(|chunks, pos| chunks.remove(&pos));
                    self.fire_chunk_load(pos, new);
                }
                LoadedChunkChange::Unloaded(pos) => {
                    if reloaded(|chunks, pos| chunks.remove(&pos)) {
                        continue;
                    }
                    self.unload_chunk(pos);
                    // A listener that looks at the chunk loads it again. Telling it of that
                    // unloading too would never end.
                    if self.level.is_chunk_loaded(&pos) && !self.level.is_chunk_retained(&pos) {
                        reloaded(FxHashSet::insert);
                    }
                }
            }
        }

        // Somebody needs them by now, so they are loaded for the plugins too.
        let needed: Vec<_> = self
            .chunks_reloaded_by_listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extract_if(|pos| {
                self.owns(region, *pos)
                    && self.level.is_chunk_loaded(pos)
                    && self.level.is_chunk_retained(pos)
            })
            .collect();
        for pos in needed {
            self.fire_chunk_load(pos, false);
        }
    }

    fn fire_chunk_load(self: &Arc<Self>, pos: Vector2<i32>, new: bool) {
        if let Some(server) = self.server.upgrade() {
            let event = crate::plugin::api::events::world::chunk_load::ChunkLoad::new(
                self.clone(),
                pos,
                new,
            );
            server.plugin_manager.fire_blocking(&server, event);
        }
    }

    /// Prepares the chunks of `region` that loaded or became active for their first tick, and
    /// counts its mobs for natural spawning.
    fn activate_chunks(self: &Arc<Self>, region: &Arc<RegionState>) {
        let active_chunks = self.active_chunks_of(region);
        let (new_chunks, pending_migrations, wet_vein_retries) = region.take(|mail| {
            (
                std::mem::take(&mut mail.loaded_chunks),
                std::mem::take(&mut mail.block_entity_migrations),
                std::mem::take(&mut mail.wet_vein_retries),
            )
        });
        let mut migrations = Vec::new();
        let mut loaded_for_poi = FxHashSet::default();
        for pos in new_chunks {
            if !self.owns(region, pos) {
                self.post(pos, |mail| mail.loaded_chunks.push(pos));
                continue;
            }
            // Deduplicate only within this pass.
            if loaded_for_poi.insert(pos)
                && active_chunks.contains(&pos)
                && self.level.is_chunk_loaded(&pos)
            {
                migrations.push(pos);
            }
        }
        let activated = migrations.len();
        let pending_migrations: FxHashSet<_> = pending_migrations.into_iter().collect();
        for pos in pending_migrations {
            if !self.owns(region, pos) {
                self.post(pos, |mail| mail.block_entity_migrations.push(pos));
            } else if active_chunks.contains(&pos) && self.level.is_chunk_loaded(&pos) {
                migrations.push(pos);
            }
        }
        for &pos in &loaded_for_poi {
            self.index_test_instance_pois(pos);
            self.restore_moving_blocks(pos);
        }
        for pos in &migrations[..activated] {
            let Some((scheduled, unchecked)) = self.level.read_chunk_sync(pos, |chunk| {
                crate::block::entities::creaking_heart::recover_generated_hearts(chunk)
            }) else {
                continue;
            };
            if scheduled {
                self.level.track_scheduled_chunk(*pos);
            }
            // A chunk can unload after the scheduler drained its check but before dispatch.
            for heart in unchecked {
                crate::block::blocks::creaking_heart::CreakingHeartBlock::restore_support_check(
                    self, heart,
                );
            }
        }
        for pos in migrations {
            self.migrate_pending_block_entities(pos);
        }

        // A newly loaded neighbor can unblock a pending fluid tick even outside
        // simulation distance. No tracker or chunk guard may span fluid callbacks.
        self.finish_sculk_veins(&loaded_for_poi, wet_vein_retries);

        let spectators_generate_chunks =
            self.level_info.load().game_rules.spectators_generate_chunks;
        let player_chunks = self
            .players_of(region)
            .iter()
            .filter(|player| spectators_generate_chunks || !player.is_spectator())
            .map(|player| player.get_entity().chunk_pos.load())
            .collect();
        let spawnable_chunks = region.count_natural_spawn_chunks(player_chunks);
        region.spawn_state.store(Arc::new(SpawnState::new(
            spawnable_chunks,
            &self.entities_of(region),
            self,
        )));
    }

    /// The entity ticking chunks of a region.
    pub(crate) fn active_chunks_of(&self, region: &RegionState) -> Arc<FxHashSet<Vector2<i32>>> {
        if self.regions.regionizer().is_none() {
            return self
                .active_chunks
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
        }
        region.view().active_chunks.clone()
    }

    #[expect(clippy::rc_buffer, reason = "most calls share an existing list")]
    pub(crate) fn players_of(&self, region: &RegionState) -> Arc<Vec<Arc<Player>>> {
        if self.regions.regionizer().is_none() {
            return self.players.load_full();
        }
        let view = region.view();
        // Every region goes through all players of the world, so this has to do without a lookup.
        // Sections the region gains while it ticks count from its next tick on.
        let owned = |player: &&Arc<Player>| {
            let chunk = player.get_entity().chunk_pos.load();
            view.sections.as_ref().map_or_else(
                || self.owns(region, chunk),
                |sections| sections.contains(&section_of(chunk.x, chunk.y)),
            )
        };
        Arc::new(self.players.load().iter().filter(owned).cloned().collect())
    }

    /// The players whose packets the tick of a region handles.
    pub(crate) fn players_handled_by(&self, region: &RegionState) -> Vec<Arc<Player>> {
        let mut players = Arc::unwrap_or_clone(self.players_of(region));
        if region.is_root() {
            players.extend_from_slice(&self.players_in_credits.load());
        }
        players
    }

    /// The entities of a region in tick order, without players.
    #[expect(clippy::rc_buffer, reason = "most calls share an existing list")]
    pub(crate) fn entities_of(&self, region: &RegionState) -> Arc<Vec<Arc<dyn EntityBase>>> {
        if self.regions.regionizer().is_none() {
            return self.entities.load_full();
        }
        if let Some(sections) = &region.view().sections {
            let sections: Vec<_> = sections.iter().copied().collect();
            return Arc::new(self.entities.in_sections(&sections));
        }
        // One lookup per section instead of one for every entity of the world.
        let mut owned_sections = FxHashMap::default();
        let owned = |entity: &&Arc<dyn EntityBase>| {
            let chunk = entity.get_entity().chunk_pos.load();
            *owned_sections
                .entry(section_of(chunk.x, chunk.y))
                .or_insert_with(|| self.owns(region, chunk))
        };
        Arc::new(self.entities.load().iter().filter(owned).cloned().collect())
    }

    fn process_poi_chunks(&self) {
        let mut chunks = Vec::new();
        if let Ok(receiver) = self.poi_chunk_receiver.try_lock().ignore_poison() {
            for _ in 0..poi_scan::MAX_CHUNKS_PER_TICK {
                let Ok((_, chunk)) = receiver.try_recv() else {
                    break;
                };
                if let Some(chunk) = chunk.upgrade() {
                    chunks.push(chunk);
                }
            }
        }
        if chunks.is_empty() {
            return;
        }
        let mut storage = self
            .portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for chunk in chunks {
            poi_scan::scan_chunk(&mut storage, &chunk);
        }
    }

    pub fn get_lighting_config(&self) -> LightingEngineConfig {
        self.server
            .upgrade()
            .map(|s| s.advanced_config.world.lighting)
            .unwrap_or_default()
    }

    /// Get the world folder name (e.g., `world`, `world_nether`, `world_the_end`).
    /// Falls back to "world" if the name cannot be determined.
    pub fn get_world_name(&self) -> &str {
        self.level
            .level_folder
            .root_folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("world")
    }

    /// The name of this world for the people who run the server. The dimensions of the main world
    /// share its folder, so only the overworld goes by the folder and the others by their key.
    pub(crate) fn own_name(&self) -> &str {
        let key = self.dimension.minecraft_name;
        if self.is_in_main_folder() && key != Dimension::OVERWORLD.minecraft_name {
            key.strip_prefix("minecraft:").unwrap_or(key)
        } else {
            self.get_world_name()
        }
    }

    /// Whether this is a dimension of the main world and not one that a plugin created.
    pub fn is_in_main_folder(&self) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| Arc::ptr_eq(&self.folder_info, &server.level_info))
    }

    /// Returns the configured shared world spawn block position and rotation.
    #[must_use]
    pub fn get_spawn_location(&self) -> (BlockPos, f32, f32) {
        let level_info = self.folder_info.load();
        (
            BlockPos::new(level_info.spawn_x, level_info.spawn_y, level_info.spawn_z),
            level_info.spawn_yaw,
            level_info.spawn_pitch,
        )
    }

    #[must_use]
    pub fn is_in_spawn_protection(&self, player: &Player, position: &BlockPos) -> bool {
        let level_info = self.folder_info.load();
        if level_info.spawn_dimension != self.dimension.minecraft_name {
            return false;
        }

        if player.permission_lvl.load() == pumpkin_util::permission::PermissionLvl::Four {
            return false;
        }

        let Some(server) = self.server.upgrade() else {
            return false;
        };

        let radius = server.basic_config.spawn_protection;
        if radius == 0 {
            return false;
        }

        let radius = i32::try_from(radius).unwrap_or(i32::MAX);
        let dx = (level_info.spawn_x - position.0.x).abs();
        let dz = (level_info.spawn_z - position.0.z).abs();

        dx <= radius && dz <= radius
    }

    /// The name that `Server::create_world` takes, if this is not a dimension of the main world.
    pub fn extra_world_name(&self) -> Option<String> {
        let main = self.server.upgrade()?.basic_config.get_world_path();
        let folder = &self.level.level_folder.root_folder;
        let name = folder
            .strip_prefix(&main)
            .or_else(|_| folder.strip_prefix(main.parent().unwrap_or(&main)))
            .ok()?;
        (!name.as_os_str().is_empty()).then(|| name.to_string_lossy().into_owned())
    }

    /// Vanilla `ServerLevel.isPvpAllowed`, and the setting of the server.
    #[must_use]
    pub fn is_pvp_allowed(&self) -> bool {
        self.level_info.load().game_rules.pvp
            && self
                .server
                .upgrade()
                .is_none_or(|server| server.advanced_config.pvp.enabled)
    }

    /// Whether players see the arms of others swing.
    pub(crate) fn shows_swings(&self) -> bool {
        self.server
            .upgrade()
            .is_none_or(|server| server.advanced_config.pvp.swing)
    }

    /// Whether the world is about to go. Nobody may enter it any more.
    pub fn is_unloading(&self) -> bool {
        self.unloading.load(Ordering::SeqCst)
    }

    /// Whether players and entities may come. Not before every listener of `WorldInitEvent` knows
    /// the world, or a plugin that protects it would miss what they do.
    pub fn is_open(&self) -> bool {
        !self.is_unloading() && !self.regions.initializing.load(Ordering::SeqCst)
    }

    /// Keeps the world from being unloaded until the result is dropped, so that whoever is on the
    /// way into it arrives. `None` if it isn't open.
    pub(crate) fn let_in(self: &Arc<Self>) -> Option<Entering> {
        // `Server::unload` sets the flag before it reads the number, so one of both notices.
        self.entering.fetch_add(1, Ordering::SeqCst);
        let entering = Entering(self.clone());
        self.is_open().then_some(entering)
    }

    /// The players in the world, with those in the credits and those about to enter.
    pub fn visitors(&self) -> usize {
        self.players.load().len()
            + self.players_in_credits.load().len()
            + self.entering.load(Ordering::SeqCst)
    }

    pub async fn shutdown(&self) -> Result<(), String> {
        let result = self.save_for_shutdown().await;
        self.close_storage().await;
        result
    }

    pub(crate) async fn save_for_shutdown(&self) -> Result<(), String> {
        let forced = self.save_forced_chunks().await;
        let custom_data = self.save_custom_data().await;
        // A disabled fight has no state to flush. Preserve its unreadable file on unload.
        self.write_dimension_data()
            .await
            .and(forced)
            .and(custom_data)
    }

    pub(crate) async fn close_storage(&self) {
        let chunks: Vec<Vector2<i32>> = self
            .block_entities
            .iter()
            .map(|chunk_block_entities| *chunk_block_entities.key())
            .collect();
        for chunk_pos in chunks {
            self.save_block_entities(chunk_pos);
        }

        if let Err(err) = self.save_poi().await {
            write_failed(format_args!("{err}"));
        }
        self.level.shutdown().await;
    }

    async fn save_poi(&self) -> Result<(), String> {
        let portal_poi = self.portal_poi.clone();
        let save = move || portal::PortalPoiStorage::save_all(&portal_poi);
        tokio::task::spawn_blocking(save)
            .await
            .map_err(|err| err.to_string())
            .and_then(|result| result.map_err(|err| err.to_string()))
            .map_err(|err| format!("Failed to save POI: {err}"))
    }

    // Java's radius 3 portal ticket keeps the central 3x3 entity-ticking for 300 ticks.
    const PORTAL_TICKET_TIMEOUT: i64 = 300;
    const PORTAL_TICKET_LEVEL: i8 =
        pumpkin_world::chunk_system::ChunkLoading::get_level_from_simulation_distance(1);

    pub(crate) fn place_portal_ticket(&self, pos: BlockPos) {
        let center = pos.chunk_position();
        // The root region ends the tickets, by its own clock.
        let expires = self
            .shared_world_age()
            .saturating_add(Self::PORTAL_TICKET_TIMEOUT);
        let mut tickets = self
            .portal_tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tickets.insert(center, expires).is_none() {
            let mut loading = self
                .level
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loading.add_ticket(center, Self::PORTAL_TICKET_LEVEL);
            loading.send_change();
        }
    }

    fn portal_chunks(center: Vector2<i32>) -> impl Iterator<Item = Vector2<i32>> {
        pumpkin_data::chunk_view_lut::get_chebyshev_square(1)
            .iter()
            .map(move |&(x, z)| center.add_raw(i32::from(x), i32::from(z)))
    }

    fn has_portal_ticket(&self, pos: Vector2<i32>) -> bool {
        let now = self.shared_world_age();
        let tickets = self
            .portal_tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::portal_chunks(pos)
            .any(|center| tickets.get(&center).is_some_and(|expires| *expires > now))
    }

    fn collect_portal_chunks(&self, active: &mut FxHashSet<Vector2<i32>>) {
        let now = self.shared_world_age();
        self.portal_tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|center, expires| {
                if now >= *expires {
                    let mut loading = self
                        .level
                        .chunk_loading
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    loading.remove_ticket(*center, Self::PORTAL_TICKET_LEVEL);
                    loading.send_change();
                    return false;
                }
                active.extend(Self::portal_chunks(*center));
                true
            });
    }

    pub(crate) fn queue_portal_teleport(
        &self,
        entity_id: i32,
        cause: TeleportCause,
        transition: portal::PortalDestination,
    ) {
        let chunk = self
            .get_entity_by_id(entity_id)
            .map(|entity| entity.get_entity().chunk_pos.load());
        let mut pending = Some(PendingPortalTeleport {
            entity_id,
            cause,
            transition,
        });
        self.post(chunk.unwrap_or_default(), |mail| {
            mail.portal_teleports.extend(pending.take());
        });
    }

    pub(crate) fn queue_pending_mount(&self, vehicle_id: i32, player_uuid: Uuid) {
        let chunk = self
            .get_entity_by_id(vehicle_id)
            .map(|vehicle| vehicle.get_entity().chunk_pos.load());
        self.post(chunk.unwrap_or_default(), |mail| {
            mail.mounts.push((vehicle_id, player_uuid));
        });
    }

    pub(crate) fn queue_remote_effect(&self, target: &Entity, effect: RemoteEffect) {
        let mut pending = Some((target.entity_id, effect));
        self.post(target.chunk_pos.load(), |mail| {
            mail.remote_effects.extend(pending.take());
        });
    }

    /// Call it before the packets, so the owner of a pearl can't act between his teleport and
    /// the damage.
    fn apply_remote_effects(&self, region: &RegionState) {
        for (target_id, effect) in region.take(|mail| std::mem::take(&mut mail.remote_effects)) {
            let Some(target) = self.get_entity_by_id(target_id) else {
                continue;
            };
            let entity = target.get_entity();
            let claim = entity
                .claim_tick()
                .filter(|_| self.owns(region, entity.chunk_pos.load()));
            if claim.is_some() {
                effect.apply(&target);
            } else {
                // Another region ticks the target now, or still does.
                self.queue_remote_effect(entity, effect);
            }
        }
    }

    /// Leaves it to the region that owns the place to build what is missing there. The traveller
    /// then comes back to its own region.
    pub(crate) fn prepare_arrival(&self, arrival: PendingArrival) {
        // The chunks must not unload before the region gets to it.
        self.place_portal_ticket(arrival.site.anchor());
        self.queue_arrival(arrival);
    }

    fn queue_arrival(&self, arrival: PendingArrival) {
        let chunk = arrival.site.anchor().chunk_position();
        let mut pending = Some(arrival);
        self.post(chunk, |mail| mail.arrivals.extend(pending.take()));
    }

    fn build_arrival_sites(self: &Arc<Self>, region: &RegionState) {
        for arrival in region.take(|mail| std::mem::take(&mut mail.arrivals)) {
            let chunk = arrival.site.anchor().chunk_position();
            let loaded = arrival
                .site
                .chunks()
                .iter()
                .all(|chunk| self.level.is_chunk_loaded(chunk));
            // An unloaded chunk would swallow the blocks. The ticket brings it back.
            let waits = !loaded && self.has_portal_ticket(chunk);
            if waits || !self.owns(region, chunk) {
                self.queue_arrival(arrival);
                continue;
            }
            let PendingArrival {
                source_world,
                entity_id,
                site,
            } = arrival;
            let Some(entity) = source_world.get_entity_by_id(entity_id).filter(|_| loaded) else {
                continue;
            };
            let (cause, destination) = match site {
                portal::ArrivalSite::EndPlatform(transition) => {
                    if !entity
                        .get_entity()
                        .prepare_end_platform(self, transition.position)
                    {
                        continue;
                    }
                    (
                        TeleportCause::EndPortal,
                        portal::PortalDestination::OnPlatform(transition),
                    )
                }
                portal::ArrivalSite::NetherPortal(entry, portal) => {
                    // Somebody may have built one since the search, or something else in its place.
                    let mut exit = portal::NetherPortal::closest_portal(self, entry.target);
                    if exit.is_none() && portal.has_room(self) {
                        exit = portal.build(self, entity_id);
                        if exit.is_none() {
                            continue;
                        }
                    }
                    let Some(exit) = exit else {
                        let portal = portal::NetherPortal::find_safe_location(
                            self,
                            entry.target,
                            entry.axis,
                        );
                        self.prepare_arrival(PendingArrival {
                            source_world,
                            entity_id,
                            site: portal::ArrivalSite::NetherPortal(entry, portal),
                        });
                        continue;
                    };
                    (
                        TeleportCause::NetherPortal,
                        portal::PortalDestination::Ready(entry.transition(self.clone(), &exit)),
                    )
                }
            };
            source_world.queue_portal_teleport(entity_id, cause, destination);
        }
    }

    fn drain_pending_portal_teleports(self: &Arc<Self>, region: &RegionState) {
        self.build_arrival_sites(region);
        let (teleports, mounts) = region.take(|mail| {
            (
                std::mem::take(&mut mail.portal_teleports),
                std::mem::take(&mut mail.mounts),
            )
        });
        for pending in teleports {
            let Some(entity_arc) = self.get_entity_by_id(pending.entity_id) else {
                continue;
            };
            // It moved on. The region that ticks it now has to move it.
            if !self.owns(region, entity_arc.get_entity().chunk_pos.load()) {
                self.queue_portal_teleport(pending.entity_id, pending.cause, pending.transition);
                continue;
            }
            let mut on_platform = false;
            let transition = match pending.transition {
                portal::PortalDestination::Ready(transition) => transition,
                portal::PortalDestination::OnPlatform(transition) => {
                    on_platform = true;
                    transition
                }
                portal::PortalDestination::Gateway(request, exit) => {
                    let entity = entity_arc.get_entity();
                    let accepted = entity
                        .portal_manager
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take_if(|portal| {
                            portal
                                .gateway_request
                                .as_ref()
                                .is_some_and(|active| Arc::ptr_eq(active, &request))
                        });
                    if accepted.is_none() {
                        continue;
                    }
                    if !entity_arc.can_use_portal() {
                        continue;
                    }
                    let Some(position) = exit.and_then(|prepared| prepared.resolve(self)) else {
                        continue;
                    };
                    let angle = (entity.entity_type == &EntityType::ENDER_PEARL).then_some(0.0);
                    portal::TeleportTransition::absolute(self.clone(), position, angle, angle)
                }
            };
            Entity::complete_portal_teleport(
                self,
                &entity_arc,
                pending.cause,
                transition,
                on_platform,
            );
        }
        for (vehicle_id, player_uuid) in mounts {
            let Some(vehicle) = self.get_entity_by_id(vehicle_id) else {
                continue;
            };
            let Some(player) = self.get_player_by_uuid(player_uuid) else {
                continue;
            };
            if vehicle.get_entity().is_removed()
                || player.get_entity().is_removed()
                || player.get_entity().has_vehicle()
                || !Arc::ptr_eq(&vehicle.get_entity().world.load(), self)
                || !Arc::ptr_eq(&player.get_entity().world.load(), self)
            {
                continue;
            }
            let player_entity: Arc<dyn EntityBase> = player;
            vehicle
                .get_entity()
                .add_passenger_forced(vehicle.clone(), player_entity);
        }
    }

    /// Writes `entities` into the saved data of the chunks they are in. A live chunk is
    /// rebuilt from scratch, so `snapshot_chunks` lists the live chunks that must be rewritten
    /// even when nothing is left in them; a chunk that never went live keeps its records.
    /// When `unloading`, an entity that left these chunks goes back into the world instead.
    async fn save_entities_by_chunk(
        &self,
        entities: &[Arc<dyn EntityBase>],
        snapshot_chunks: impl IntoIterator<Item = Vector2<i32>>,
        unloading: bool,
    ) {
        let mut groups: FxHashMap<Vector2<i32>, (bool, Vec<NbtCompound>)> = FxHashMap::default();
        for pos in snapshot_chunks {
            groups.entry(pos).or_default().0 = true;
        }
        // One place per vehicle, looked up before the first claim, so that a teleport in between
        // doesn't part it from its riders.
        let mut root_chunks = FxHashMap::default();
        let placed: Vec<_> = entities
            .iter()
            .filter(|entity| !entity.get_entity().is_removed())
            .map(|entity| {
                let root = saving_root(entity.clone());
                let root = root.get_entity();
                let pos = *root_chunks
                    .entry(root.entity_id)
                    .or_insert_with(|| root.chunk_pos.load());
                (entity, pos)
            })
            .collect();
        // Claim all of them before the first record is written, because it holds passengers too.
        let mut saved = Vec::with_capacity(placed.len());
        for (entity, pos) in placed {
            let base_entity = entity.get_entity();
            if unloading && !groups.contains_key(&pos) {
                // Teleported away a moment ago. The records of a live chunk don't last.
                self.entities.insert(entity.clone());
                if base_entity.is_removed() {
                    self.entities.remove(base_entity.entity_id);
                }
                continue;
            }
            // A teleport to another world claims the entity the same way. Only one of them wins.
            if unloading
                && base_entity
                    .removal_reason
                    .compare_exchange(None, Some(RemovalReason::UnloadedToChunk))
                    .is_err()
            {
                continue;
            }
            saved.push((entity, pos));
        }
        let expected = unloading.then_some(RemovalReason::UnloadedToChunk);
        for (entity, pos) in saved {
            // It can leave the world while a save writes the ones before it.
            if entity.get_entity().removal_reason.load() == expected
                && entity.get_entity().is_persistent.load(Relaxed)
                && saving_vehicle(entity.as_ref()).is_none()
            {
                let mut nbt = NbtCompound::new();
                entity.write_nbt(&mut nbt);
                groups.entry(pos).or_default().1.push(nbt);
            }
        }
        if !unloading {
            for pos in self.dormant_records().keys() {
                groups.entry(*pos).or_default();
            }
        }

        for (pos, (was_live, records)) in groups {
            let chunk = if records.is_empty() && !self.dormant_records().contains_key(&pos) {
                let Some(chunk) = self.level.get_entity_chunk_sync(&pos) else {
                    continue;
                };
                chunk
            } else if let Some(chunk) = self.level.load_entity_chunk(pos).await {
                chunk
            } else {
                if unloading {
                    error!(
                        "{} entities in chunk {} {} are lost, because its stored entities can't be read",
                        records.len(),
                        pos.x,
                        pos.y
                    );
                }
                continue;
            };
            let mut data = chunk
                .data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let live = chunk.live.load(Relaxed);
            let outdated = self.dormant_records().remove(&pos).unwrap_or_default();
            if !live && records.is_empty() && outdated.is_empty() {
                continue;
            }
            let was_empty = data.is_empty();
            data.retain(|record| !is_record_of(record, &outdated));
            if !live && !unloading && !records.is_empty() {
                let uuids = records.iter().filter_map(|record| record.get_uuid("UUID"));
                self.dormant_records().insert(pos, uuids.collect());
            }
            // Activation during the snapshot can publish entities absent from this list.
            merge_entity_records(&mut data, live && was_live, records);
            if !(was_empty && data.is_empty()) {
                chunk.mark_dirty(true);
            }
            if unloading {
                // The records are now authoritative, even while the chunk stays cached for I/O.
                chunk.live.store(false, Ordering::Release);
                self.level.queue_entity_tick_update(pos);
            }
        }
    }

    fn dormant_records(&self) -> std::sync::MutexGuard<'_, FxHashMap<Vector2<i32>, Vec<Uuid>>> {
        self.dormant_records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn attach_level_hooks(self: &Arc<Self>) {
        let hook = Arc::downgrade(self) as Weak<dyn ChunkSaveHook>;
        self.level.chunk_save_hook.store(Arc::new(Some(hook)));
    }

    fn serialize_block_entity_nbt(&self, block_entity: &dyn BlockEntity) -> NbtCompound {
        // Clear dirty before reading live state so a concurrent mutation isn't lost.
        block_entity.clear_dirty();
        let mut nbt = NbtCompound::new();
        block_entity.write_internal(&mut nbt);
        if let Some(custom_data) = self
            .custom_block_entity_data
            .get(&block_entity.get_position())
            && !custom_data.is_empty()
        {
            nbt.put_compound("PumpkinCustomData", custom_data.clone());
        }
        nbt
    }

    fn write_block_entities_to_chunk(
        &self,
        chunk: &ChunkData,
        block_entities: &[impl AsRef<dyn BlockEntity>],
    ) {
        let chunk_pos = Vector2::new(chunk.x, chunk.z);
        loop {
            let revision = chunk.block_entity_snapshot_revision.load(Ordering::Acquire);
            let mut serialized: Vec<_> = block_entities
                .iter()
                .map(|entity| {
                    let entity = entity.as_ref();
                    (
                        entity.get_position(),
                        entity,
                        self.serialize_block_entity_nbt(entity),
                    )
                })
                .collect();
            let mut pending = chunk
                .pending_block_entities
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // NBT takes live entity locks. Retry outside the pending map lock if another
            // writer published a snapshot while we were reading the live state.
            if chunk.block_entity_snapshot_revision.load(Ordering::Relaxed) != revision {
                continue;
            }
            let Some(live) = self.block_entities.get(&chunk_pos) else {
                return;
            };
            serialized.retain(|(pos, entity, _)| {
                live.get(pos)
                    .is_some_and(|current| std::ptr::addr_eq(current.as_ref(), *entity))
            });
            if serialized.is_empty() {
                return;
            }
            pending.extend(serialized.into_iter().map(|(pos, _, nbt)| (pos, nbt)));
            chunk
                .block_entity_snapshot_revision
                .fetch_add(1, Ordering::Release);
            chunk.mark_dirty(true);
            break;
        }
    }

    fn sync_block_entities_to_chunk(&self, chunk: &ChunkData, remove_from_world: bool) {
        let chunk_pos = Vector2::new(chunk.x, chunk.z);
        let mut block_entities: Vec<Arc<dyn BlockEntity>> = {
            let Some(chunk_block_entities) = self.block_entities.get(&chunk_pos) else {
                return;
            };
            chunk_block_entities.values().cloned().collect()
        };
        if block_entities.is_empty() {
            return;
        }

        let needs_sync = chunk.is_dirty() || {
            let pending = chunk
                .pending_block_entities
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            block_entities.iter().any(|be| {
                let pos = be.get_position();
                pending.get(&pos).is_none_or(|saved| {
                    be.has_unsaved_changes(saved) || {
                        let saved_custom_data = saved
                            .get_compound("PumpkinCustomData")
                            .or_else(|| saved.get_compound("BukkitValues"))
                            .or_else(|| saved.get_compound("PublicBukkitValues"))
                            .filter(|data| !data.is_empty());
                        let custom_data = self.custom_block_entity_data.get(&pos);
                        custom_data.as_deref().filter(|data| !data.is_empty()) != saved_custom_data
                    }
                })
            })
        };
        if needs_sync {
            self.write_block_entities_to_chunk(chunk, &block_entities);
        }
        if remove_from_world {
            if let Some(mut live) = self.block_entities.get_mut(&chunk_pos) {
                // A clean unload also makes saved listeners eligible for promotion again.
                chunk
                    .block_entity_snapshot_revision
                    .fetch_add(1, Ordering::Release);
                block_entities.retain(|entity| {
                    let pos = entity.get_position();
                    if !live
                        .get(&pos)
                        .is_some_and(|current| Arc::ptr_eq(current, entity))
                    {
                        return false;
                    }
                    live.remove(&pos);
                    if entity.is_ticking() {
                        self.untrack_ticking_block_entity(chunk_pos, &pos);
                    }
                    true
                });
                drop(live);
                for entity in block_entities {
                    entity.set_removed(self);
                }
            }
            self.block_entities
                .remove_if(&chunk_pos, |_, entities| entities.is_empty());
        }
    }

    /// Serializes the live block entities of a chunk back into that chunk's block
    /// entity data. The live map is the source of truth while a chunk is loaded -
    /// `get_block_entity` takes the saved NBT out of the chunk when it wakes an
    /// entity up - so this has to run before the chunk is dropped, or everything
    /// the entity did since it was loaded is lost.
    fn save_block_entities(&self, chunk_pos: Vector2<i32>) {
        self.level.read_chunk_sync(&chunk_pos, |chunk| {
            self.sync_block_entities_to_chunk(chunk, false);
        });
    }

    /// Broadcasts an entity status update / event to all players tracking the specified entity,
    /// and to the entity itself if it is a player.
    /// Matching Vanilla's `ServerLevel.broadcastEntityEvent(entity, event)`.
    pub fn broadcast_entity_event(
        &self,
        entity: &Entity,
        java_status: EntityStatus,
        bedrock_status: ActorEventID,
    ) {
        let je_packet = CEntityStatus::new(entity.entity_id, java_status as i8);
        if bedrock_status == ActorEventID::None {
            self.send_to_tracking_players_and_self(entity, &je_packet);
        } else {
            let be_packet = SActorEvent {
                target_runtime_id: VarULong(entity.entity_id as u64),
                event_id: bedrock_status,
                data: VarInt(0),
                fire_at_position: None,
            };
            self.send_to_tracking_players_and_self_editioned(entity, &je_packet, &be_packet);
        }
    }

    /// Broadcasts a damage event to all players tracking the specified entity,
    /// and to the entity itself if it is a player.
    /// Matching Vanilla's `ServerLevel.broadcastDamageEvent(entity, source)`.
    pub fn broadcast_damage_event(
        &self,
        entity: &Entity,
        damage_type_id: i32,
        source_entity_id: Option<i32>,
        cause_entity_id: Option<i32>,
        position: Option<Vector3<f64>>,
    ) {
        let je_packet = CDamageEvent::new(
            entity.entity_id.into(),
            damage_type_id.into(),
            cause_entity_id.map(Into::into),
            source_entity_id.map(Into::into),
            position,
        );
        self.send_to_tracking_players_and_self(entity, &je_packet);
    }

    /// Sends an entity status update to all players tracking the specified entity.
    pub fn send_entity_status(
        &self,
        entity: &Entity,
        java_status: EntityStatus,
        bedrock_status: ActorEventID,
    ) {
        self.broadcast_entity_event(entity, java_status, bedrock_status);
    }

    pub fn send_remove_mob_effect(&self, entity: &Entity, effect_type: &'static StatusEffect) {
        let je_packet =
            CRemoveMobEffect::new(entity.entity_id.into(), VarInt(i32::from(effect_type.id)));

        let be_packet = pumpkin_protocol::bedrock::client::CMobEffect {
            target_runtime_id: VarULong(entity.entity_id as u64),
            event_id: pumpkin_protocol::bedrock::client::CMobEffect::EVENT_REMOVE,
            effect_id: VarInt(effect_type.to_bedrock_id()),
            effect_amplifier: VarInt(0),
            show_particles: false,
            effect_duration_ticks: VarInt(0),
            tick: VarULong(0),
            ambient: false,
        };
        self.send_to_tracking_players_and_self_editioned(entity, &je_packet, &be_packet);
    }

    // TODO: unused; use `effect::effect_update_packets` or remove it.
    pub fn send_add_mob_effect(&self, entity: &Entity, effect: &pumpkin_data::potion::Effect) {
        let mut flags: i8 = 0;
        if effect.ambient {
            flags |= 0x01;
        }
        if effect.show_particles {
            flags |= 0x02;
        }
        if effect.show_icon {
            flags |= 0x04;
        }

        let je_packet = CUpdateMobEffect::new(
            VarInt(entity.entity_id),
            VarInt(i32::from(effect.effect_type.id)),
            VarInt(i32::from(effect.amplifier)),
            VarInt(effect.duration),
            flags,
        );

        let be_packet = pumpkin_protocol::bedrock::client::CMobEffect {
            target_runtime_id: VarULong(entity.entity_id as u64),
            event_id: pumpkin_protocol::bedrock::client::CMobEffect::EVENT_ADD,
            effect_id: VarInt(effect.effect_type.to_bedrock_id()),
            effect_amplifier: VarInt(i32::from(effect.amplifier)),
            show_particles: effect.show_particles,
            effect_duration_ticks: VarInt(effect.duration),
            tick: VarULong(0),
            ambient: effect.ambient,
        };

        self.send_to_tracking_players_and_self_editioned(entity, &je_packet, &be_packet);
    }

    pub fn send_to_tracking_players<P: ClientPacket + Sync>(&self, entity: &Entity, packet: &P) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players(packet, self);
        }
    }

    pub fn send_to_tracking_players_bedrock<P: BClientPacket + Sync>(
        &self,
        entity: &Entity,
        packet: &P,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_bedrock(packet, self);
        }
    }

    pub fn send_to_tracking_players_editioned<J: ClientPacket + Sync, B: BClientPacket + Sync>(
        &self,
        entity: &Entity,
        je_packet: &J,
        be_packet: &B,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_editioned(je_packet, be_packet, self);
        }
    }

    pub fn send_to_tracking_players_and_self<P: ClientPacket + Sync>(
        &self,
        entity: &Entity,
        packet: &P,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_and_self(packet, self);
        }
    }

    pub fn send_to_tracking_players_and_self_editioned<
        J: ClientPacket + Sync,
        B: BClientPacket + Sync,
    >(
        &self,
        entity: &Entity,
        je_packet: &J,
        be_packet: &B,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_and_self_editioned(je_packet, be_packet, self);
        } else if let Some(player) = self.get_player_by_id(entity.entity_id) {
            player.try_enqueue_packet_editioned(je_packet, be_packet);
        }
    }

    pub fn send_to_tracking_players_filtered<P: ClientPacket + Sync, F: Fn(&Player) -> bool>(
        &self,
        entity: &Entity,
        packet: &P,
        filter: F,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_filtered(packet, self, filter);
        }
    }

    pub fn send_to_tracking_players_filtered_editioned<
        J: ClientPacket + Sync,
        B: BClientPacket + Sync,
        F: Fn(&Player) -> bool,
    >(
        &self,
        entity: &Entity,
        je_packet: &J,
        be_packet: &B,
        filter: F,
    ) {
        if let Some(tracked) = self.entity_tracker.get_tracked_entity(entity.entity_id) {
            tracked.send_to_tracking_players_filtered_editioned(je_packet, be_packet, self, filter);
        }
    }

    #[must_use]
    pub fn is_tracked_by_any_player(&self, entity: &Entity) -> bool {
        self.entity_tracker
            .is_tracked_by_any_player(entity.entity_id)
    }

    fn update_rules(&self, change: impl Fn(&mut WorldRules)) {
        self.level_info.rcu(|current| {
            let mut rules = (**current).clone();
            change(&mut rules);
            rules
        });
        if self.dimension != Dimension::OVERWORLD {
            return;
        }
        // `level.dat` has those of the overworld.
        self.folder_info.rcu(|current| {
            let rules = self.level_info.load();
            let mut info = (**current).clone();
            info.game_rules.clone_from(&rules.game_rules);
            info.difficulty = rules.difficulty;
            info.difficulty_locked = rules.difficulty_locked;
            info
        });
    }

    /// Changes the difficulty, also a locked one, and tells the players here.
    pub fn set_difficulty(&self, difficulty: Difficulty) {
        let hardcore = self
            .server
            .upgrade()
            .is_some_and(|server| server.basic_config.hardcore);
        self.update_rules(|rules| {
            rules.difficulty = if hardcore {
                Difficulty::Hard
            } else {
                difficulty
            };
        });
        self.broadcast_difficulty();
    }

    pub(crate) fn set_difficulty_locked(&self, locked: bool) {
        self.update_rules(|rules| rules.difficulty_locked = locked);
        self.broadcast_difficulty();
    }

    fn broadcast_difficulty(&self) {
        for player in self.players.load().iter() {
            player.send_difficulty_update();
        }
    }

    pub fn get_game_rule(&self, rule: &GameRule) -> GameRuleValue<i64, bool> {
        let level_info = self.level_info.load();
        match level_info.game_rules.get(rule) {
            GameRuleValue::Int(v) => GameRuleValue::Int(*v),
            GameRuleValue::Bool(v) => GameRuleValue::Bool(*v),
        }
    }

    /// Vanilla `GameRules.set`. Returns whether `value` was applied.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "every caller makes the value for this call"
    )]
    pub fn set_game_rule(&self, rule: &GameRule, value: GameRuleValue<i64, bool>) -> bool {
        if let GameRuleValue::Int(val) = value
            && rule
                .int_bounds()
                .is_some_and(|(min, max)| !(i64::from(min)..=i64::from(max)).contains(&val))
        {
            warn!("Game rule {rule} value {val} is out of range");
            return false;
        }
        let applied = self.folder_info.load().is_game_rule_enabled(rule)
            && matches!(
                (self.level_info.load().game_rules.get(rule), &value),
                (GameRuleValue::Int(_), GameRuleValue::Int(_))
                    | (GameRuleValue::Bool(_), GameRuleValue::Bool(_))
            );
        if !applied {
            warn!("Tried to set invalid game rule '{rule}' to value '{value}'");
            return false;
        }
        self.update_rules(|rules| match (rules.game_rules.get_mut(rule), &value) {
            (GameRuleValue::Int(target), GameRuleValue::Int(val)) => *target = *val,
            (GameRuleValue::Bool(target), GameRuleValue::Bool(val)) => *target = *val,
            _ => {}
        });
        if *rule == GameRule::SpectatorsGenerateChunks {
            for player in self.players.load().iter() {
                if player.is_spectator() {
                    player.update_chunk_tickets_for_gamemode();
                }
            }
        }
        if *rule == GameRule::AdvanceTime {
            let level_time = self
                .level_time
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            level_time.send_time(self);
        }
        for player in self.players.load().iter() {
            self.send_client_rule(player, rule);
        }
        true
    }

    /// Returns true from the end of packet handling through block events,
    /// matching vanilla `ServerLevel.isHandlingTick`.
    #[must_use]
    pub fn is_handling_tick(&self) -> bool {
        self.current_region().handling_tick.load(Ordering::Relaxed)
    }

    pub fn add_synced_block_event(&self, pos: BlockPos, block: &Block, r#type: u8, data: u8) {
        self.post(pos.chunk_position(), |mail| {
            mail.block_events.insert(BlockEvent {
                pos,
                block: block.id,
                r#type,
                data,
            });
        });
    }

    /// Vanilla `ServerLevel.runBlockEvents`.
    /// Runs the queued block events of the region this thread works for.
    pub fn flush_synced_block_events(self: &Arc<Self>) {
        self.flush_block_events_of(&self.current_region());
    }

    fn flush_block_events_of(self: &Arc<Self>, region: &RegionState) {
        let active_chunks = self.active_chunks_of(region);
        let mut to_reschedule = Vec::new();
        // Events queued by an event run in this same pass. The lock is only held to pop, so
        // handlers can queue new events.
        while let Some(event) = region.take(|mail| mail.block_events.pop_front()) {
            let chunk_pos = event.pos.chunk_position();
            // Vanilla `shouldTickBlocksAt`: the same range as scheduled ticks.
            if !self.ticks_blocks_in(chunk_pos, &active_chunks)
                || !self.level.is_chunk_loaded(&chunk_pos)
            {
                to_reschedule.push(event);
                continue;
            }
            let block = self.get_block(&event.pos);
            if block.id != event.block
                || !self.block_registry.on_synced_block_event(
                    block,
                    self,
                    &event.pos,
                    event.r#type,
                    event.data,
                )
            {
                continue;
            }
            self.broadcast_to_chunk_editioned(
                chunk_pos,
                &CBlockEvent::new(
                    event.pos,
                    event.r#type,
                    event.data,
                    VarInt(event.block.as_u16() as i32),
                ),
                &CBedrockBlockEvent {
                    block_position: event.pos,
                    event_type: event.r#type.into(),
                    event_value: event.data.into(),
                },
            );
        }
        for event in to_reschedule {
            self.post(event.pos.chunk_position(), |mail| {
                mail.block_events.insert(event);
            });
        }
    }

    pub fn broadcast_java_clients<'a, P: ClientPacket>(
        packet: &P,
        recipients: impl Iterator<Item = &'a JavaClient>,
    ) {
        Self::send_to_java_clients(packet, recipients, |client, data| {
            client.try_enqueue_packet(data.clone());
        });
    }

    pub(crate) fn send_to_java_clients<'a, P: ClientPacket>(
        packet: &P,
        recipients: impl Iterator<Item = &'a JavaClient>,
        send: impl Fn(&JavaClient, &Bytes),
    ) {
        let mut packet_data = None;
        for recipient in recipients {
            let data = match &packet_data {
                Some(data) => data,
                None => match JavaClient::encode_packet(packet) {
                    Ok(data) => packet_data.insert(data),
                    Err(pumpkin_protocol::ser::WritingError::UnsupportedVersion(_)) => return,
                    Err(err) => {
                        error!(
                            "Failed to serialize packet {}: {}",
                            std::any::type_name::<P>(),
                            err
                        );
                        return;
                    }
                },
            };
            send(recipient, data);
        }
    }

    pub(crate) fn broadcast_java_players<'a, P: ClientPacket>(
        packet: &P,
        players: impl Iterator<Item = &'a Arc<Player>>,
    ) {
        Self::broadcast_java_clients(
            packet,
            players.filter_map(|player| match player.client.as_ref() {
                ClientPlatform::Java(java_client) => Some(java_client),
                ClientPlatform::Bedrock(_) | ClientPlatform::SimulatedPlayer(_) => None,
            }),
        );
    }

    fn broadcast_bedrock_grouped<'a, P: BClientPacket>(
        packet: &P,
        recipients: impl Iterator<Item = &'a Arc<BedrockClient>>,
    ) {
        for recipient in recipients {
            match recipient.serialize_packet(packet) {
                Ok(packet_data) => recipient.try_enqueue_packet(packet_data),
                Err(err) => {
                    error!(
                        "Failed to serialize bedrock packet {}: {}",
                        std::any::type_name::<P>(),
                        err
                    );
                }
            }
        }
    }

    /// Broadcasts a packet to all connected players within the world.
    /// Please avoid this as we want to replace it with `broadcast_editioned`
    ///
    /// Sends the specified packet to every player currently logged in to the world.
    ///
    /// **Note:** This function acquires a lock on the `current_players` map, ensuring thread safety.
    pub fn broadcast_packet_all<P: ClientPacket>(&self, packet: &P) {
        let players = self.players.load();
        Self::broadcast_java_players(packet, players.iter());
    }

    pub fn broadcast_bedrock_all<P: BClientPacket>(&self, packet: &P) {
        let players = self.players.load();
        Self::broadcast_bedrock_grouped(
            packet,
            players.iter().filter_map(|p| match p.client.as_ref() {
                ClientPlatform::Bedrock(be) => Some(be),
                ClientPlatform::Java(_) | ClientPlatform::SimulatedPlayer(_) => None,
            }),
        );
    }

    /// Sends a packet to the players on Bedrock without one of them.
    pub(crate) fn broadcast_bedrock_except<P: BClientPacket>(&self, except: &Player, packet: &P) {
        let players = self.players.load();
        let others = players
            .iter()
            .filter(|player| player.gameprofile.id != except.gameprofile.id);
        Self::broadcast_bedrock_grouped(
            packet,
            others.filter_map(|player| player.client.bedrock()),
        );
    }

    pub fn broadcast_system_message(&self, message: &TextComponent, overlay: bool) {
        let je_packet = CSystemChatMessage::new(message, overlay);
        let be_packet =
            Self::component_to_bedrock_text(message, pumpkin_util::translation::Locale::EnUs);
        self.broadcast_editioned(&je_packet, &be_packet);
    }

    pub(crate) fn component_to_bedrock_text(
        message: &TextComponent,
        locale: pumpkin_util::translation::Locale,
    ) -> SText<'static> {
        match &*message.0.content {
            pumpkin_util::text::TextContent::Translate {
                translate,
                bedrock_translate,
                with,
                ..
            } => {
                let key = bedrock_translate.as_deref().unwrap_or(translate.as_ref());
                if pumpkin_util::translation::has_bedrock_translation(key) {
                    let parameters = with
                        .iter()
                        .map(pumpkin_util::text::TextComponentBase::to_bedrock_string)
                        .collect();
                    SText::translation(message.0.to_bedrock_translation_message(key), parameters)
                } else {
                    SText::system_message(message.0.to_bedrock_legacy(locale))
                }
            }
            _ => SText::system_message(message.0.to_bedrock_legacy(locale)),
        }
    }

    pub fn broadcast_message(
        &self,
        message: &TextComponent,
        sender_name: &TextComponent,
        chat_type: u8,
        target_name: Option<&TextComponent>,
    ) {
        let be_packet = SText::new(message.clone().get_text(), sender_name.clone().get_text());
        let je_packet =
            CDisguisedChatMessage::new(message, (chat_type + 1).into(), sender_name, target_name);

        let players = self.players.load();
        let credits = self.players_in_credits.load();
        Self::broadcast_editioned_to(&je_packet, &be_packet, players.iter().chain(credits.iter()));
    }

    // This should replace broadcast_packet_all at some point
    pub fn broadcast_editioned<J: ClientPacket, B: BClientPacket>(
        &self,
        je_packet: &J,
        be_packet: &B,
    ) {
        Self::broadcast_editioned_to(je_packet, be_packet, self.players.load().iter());
    }

    /// Sends a message of the server in its colors.
    pub(crate) fn broadcast_server_message<'a>(
        message: &TextComponent,
        players: &(impl Iterator<Item = &'a Arc<Player>> + Clone),
    ) {
        for (english, text) in [
            (false, message.clone().flame()),
            (true, message.clone().in_english().flame()),
        ] {
            Self::broadcast_editioned_to(
                &CSystemChatMessage::new(&text, false),
                &Self::component_to_bedrock_text(&text, pumpkin_util::translation::Locale::EnUs),
                players
                    .clone()
                    .filter(|player| player.speaks_english() == english),
            );
        }
    }

    /// Sends `message` as it is if a plugin changed it, else in the colors of the server.
    pub(crate) fn announce<'a>(
        message: &TextComponent,
        original: &TextComponent,
        players: impl Iterator<Item = &'a Arc<Player>> + Clone,
    ) {
        if message == original {
            Self::broadcast_server_message(message, &players);
        } else {
            for player in players {
                player.send_text(message, false);
            }
        }
    }

    pub(crate) fn broadcast_editioned_to<'a, J: ClientPacket, B: BClientPacket>(
        je_packet: &J,
        be_packet: &B,
        players: impl Iterator<Item = &'a Arc<Player>> + Clone,
    ) {
        Self::broadcast_java_players(je_packet, players.clone());
        Self::broadcast_bedrock_grouped(
            be_packet,
            players.filter_map(|player| player.client.bedrock()),
        );
    }

    pub fn broadcast_chat_message(
        &self,
        message: &crate::net::chat::PlayerChatMessage,
        is_filtered: impl Fn(&Player) -> bool,
        sender_player: Option<&Arc<Player>>,
        chat_type: VarInt,
        sender_name: &TextComponent,
        target_name: Option<&TextComponent>,
    ) {
        let players = self.players.load();
        let credits = self.players_in_credits.load();
        Self::send_chat_message_to(
            players.iter().chain(credits.iter()),
            message,
            is_filtered,
            sender_player,
            chat_type,
            sender_name,
            target_name,
        );
    }

    pub(crate) fn send_chat_message_to<'a>(
        players: impl Iterator<Item = &'a Arc<Player>>,
        message: &crate::net::chat::PlayerChatMessage,
        is_filtered: impl Fn(&Player) -> bool,
        sender_player: Option<&Arc<Player>>,
        chat_type: VarInt,
        sender_name: &TextComponent,
        target_name: Option<&TextComponent>,
    ) {
        let tracked = crate::net::chat::OutgoingChatMessage::create(message.clone());
        let mut was_fully_filtered = false;

        for player in players {
            let filtered = is_filtered(player);
            tracked.send_to_player(player, filtered, chat_type, sender_name, target_name);
            was_fully_filtered |= filtered && message.is_fully_filtered();
        }

        if was_fully_filtered && let Some(sender) = sender_player {
            let filter_notice =
                TextComponent::translate(pumpkin_data::translation::java::CHAT_FILTERED_FULL, [])
                    .color_named(pumpkin_util::text::color::NamedColor::Red)
                    .italic();
            sender.send_system_message(&filter_notice);
        }
    }

    /// The next message in the signed chain of `sender`.
    pub(crate) fn signed_chat_message(
        sender: &Player,
        chat_message: &SChatMessage<'_>,
        decorated_message: Option<TextComponent>,
    ) -> crate::net::chat::PlayerChatMessage {
        let messages_sent: i32 = sender
            .chat_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .messages_sent;
        let sender_last_seen = {
            let cache = sender
                .signature_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.last_seen.as_ref().to_vec()
        };

        let link = crate::net::chat::SignedMessageLink::new(
            messages_sent,
            sender.gameprofile.id,
            Uuid::nil(),
        );
        let signed_body = crate::net::chat::SignedMessageBody::new(
            chat_message.message.to_string(),
            chat_message.timestamp,
            chat_message.salt,
            sender_last_seen,
        );
        crate::net::chat::PlayerChatMessage::new(
            link,
            chat_message.signature.map(std::convert::Into::into),
            signed_body,
            decorated_message,
            crate::net::chat::FilterMask::PassThrough,
        )
    }

    pub fn broadcast_secure_player_chat(
        &self,
        sender: &Arc<Player>,
        chat_message: &SChatMessage<'_>,
        decorated_message: &TextComponent,
    ) {
        let player_chat_msg =
            Self::signed_chat_message(sender, chat_message, Some(decorated_message.clone()));
        let sender_name = TextComponent::empty();
        if let Some(server) = self.server.upgrade() {
            server.broadcast_chat_message(
                &player_chat_msg,
                Player::is_text_filtering_enabled,
                Some(sender),
                (RAW + 1).into(),
                &sender_name,
                None,
            );
        } else {
            self.broadcast_chat_message(
                &player_chat_msg,
                Player::is_text_filtering_enabled,
                Some(sender),
                (RAW + 1).into(),
                &sender_name,
                None,
            );
        }

        sender
            .chat_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .messages_sent += 1;
    }

    pub fn broadcast_packet_except_editioned<J: ClientPacket, B: BClientPacket>(
        &self,
        except: &[uuid::Uuid],
        je_packet: &J,
        be_packet: &B,
    ) {
        let players = self.players.load();
        Self::broadcast_java_players(
            je_packet,
            players
                .iter()
                .filter(|p| !except.contains(&p.gameprofile.id)),
        );
        Self::broadcast_bedrock_grouped(
            be_packet,
            players.iter().filter_map(|p| {
                if except.contains(&p.gameprofile.id) {
                    return None;
                }
                match p.client.as_ref() {
                    ClientPlatform::Bedrock(be_client) => Some(be_client),
                    ClientPlatform::Java(_) | ClientPlatform::SimulatedPlayer(_) => None,
                }
            }),
        );
    }

    /// Broadcasts the skin layers of a player, encoding the metadata for each Java client's own
    /// protocol version since the tracked data index differs between versions.
    fn broadcast_skin_parts<B: BClientPacket>(
        &self,
        except: &[uuid::Uuid],
        entity_id: i32,
        skin_parts: u8,
        be_packet: &B,
    ) {
        let players = self.players.load();
        let mut java_recipients = Vec::new();
        let mut bedrock_recipients = Vec::new();

        for p in players.iter() {
            if except.contains(&p.gameprofile.id) {
                continue;
            }
            match p.client.as_ref() {
                ClientPlatform::Java(java_client) => java_recipients.push(java_client),
                ClientPlatform::Bedrock(be_client) => bedrock_recipients.push(be_client),
                ClientPlatform::SimulatedPlayer(_) => {}
            }
        }

        if !java_recipients.is_empty() {
            let version = CURRENT_MC_VERSION;
            let mut buf = Vec::new();
            for meta in [
                Metadata::new(
                    pumpkin_data::tracked_data::player::PLAYER_MODE_CUSTOMISATION,
                    skin_parts,
                ),
                Metadata::new(
                    pumpkin_data::tracked_data::player::PLAYER_MODE_CUSTOMIZATION_ID,
                    skin_parts,
                ),
            ] {
                let _ = meta.write(&mut buf, &version);
            }
            buf.put_u8(255);
            let packet = CSetEntityMetadata::new(entity_id.into(), buf.into());
            Self::broadcast_java_clients(&packet, java_recipients.into_iter());
        }

        Self::broadcast_bedrock_grouped(be_packet, bedrock_recipients.into_iter());
    }

    /// Broadcasts a packet to all connected players within the world, excluding the specified players.
    ///
    /// Sends the specified packet to every player currently logged in to the world, excluding the players listed in the `except` parameter.
    ///
    /// **Note:** This function acquires a lock on the `current_players` map, ensuring thread safety.
    pub fn broadcast_packet_except<P: ClientPacket>(&self, except: &[uuid::Uuid], packet: &P) {
        let players = self.players.load();
        Self::broadcast_java_players(
            packet,
            players
                .iter()
                .filter(|candidate| !except.contains(&candidate.gameprofile.id)),
        );
    }

    pub fn spawn_particle(
        &self,
        position: Vector3<f64>,
        offset: Vector3<f32>,
        max_speed: f32,
        particle_count: i32,
        particle: Particle,
    ) {
        for player in self.players.load().iter() {
            player.spawn_particle(position, offset, max_speed, particle_count, particle);
        }
    }

    /// Spawns `minecraft:block` particles textured like the given block state.
    pub fn spawn_block_particle(
        &self,
        position: Vector3<f64>,
        offset: Vector3<f32>,
        max_speed: f32,
        particle_count: i32,
        state_id: u16,
    ) {
        let mut data = Vec::new();
        if VarInt(i32::from(state_id)).encode(&mut data).is_err() {
            return;
        }
        let packet = CParticle::new(
            false,
            false,
            position,
            offset,
            max_speed,
            particle_count,
            (pumpkin_data::particle::Particle::Block.to_id() as i32).into(),
            &data,
        );
        self.broadcast_packet_all(&packet);
    }

    pub fn spawn_block_crumble(
        &self,
        position: Vector3<f64>,
        offset: Vector3<f32>,
        particle_count: i32,
        state: BlockStateId,
    ) {
        let mut data = Vec::new();
        if VarInt(i32::from(state.as_u16())).encode(&mut data).is_err() {
            return;
        }
        let packet = CParticle::new(
            false,
            false,
            position,
            offset,
            0.0,
            particle_count,
            VarInt(Particle::BlockCrumble.to_id() as i32),
            &data,
        );
        self.broadcast_particle_in_range(&packet);
    }

    pub fn spawn_trail_particle(
        &self,
        position: Vector3<f64>,
        target: Vector3<f64>,
        color: i32,
        duration: i32,
        force: bool,
    ) {
        let mut data = Vec::with_capacity(33);
        data.extend_from_slice(&target.x.to_be_bytes());
        data.extend_from_slice(&target.y.to_be_bytes());
        data.extend_from_slice(&target.z.to_be_bytes());
        data.extend_from_slice(&color.to_be_bytes());
        if VarInt(duration).encode(&mut data).is_err() {
            return;
        }
        let packet = CParticle::new(
            force,
            force,
            position,
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            1,
            VarInt(Particle::Trail.to_id() as i32),
            &data,
        );
        self.broadcast_particle_in_range(&packet);
    }

    fn broadcast_particle_in_range(&self, packet: &CParticle<'_>) {
        let radius: f64 = if packet.force_spawn { 512.0 } else { 32.0 };
        let players = self.players.load();
        Self::broadcast_java_players(
            packet,
            players.iter().filter(|player| {
                player
                    .get_entity()
                    .block_pos
                    .load()
                    .to_centered_f64()
                    .squared_distance_to_vec(&packet.position)
                    < radius.powi(2)
            }),
        );
    }

    /// Spawns `minecraft:item` particles textured like `stack`.
    pub fn spawn_item_particle(
        &self,
        position: Vector3<f64>,
        offset: Vector3<f32>,
        max_speed: f32,
        particle_count: i32,
        stack: &ItemStack,
    ) {
        let mut data = Vec::new();
        if ItemStackSerializer::from(stack.clone())
            .write_template_with_version(&mut data, &CURRENT_MC_VERSION)
            .is_err()
        {
            return;
        }
        let packet = CParticle::new(
            false,
            false,
            position,
            offset,
            max_speed,
            particle_count,
            (pumpkin_data::particle::Particle::Item.to_id() as i32).into(),
            &data,
        );
        self.broadcast_packet_all(&packet);
    }

    pub fn play_sound(&self, sound: Sound, category: SoundCategory, position: &Vector3<f64>) {
        self.play_sound_raw(sound as u16, category, position, 1.0, 1.0);
    }

    pub fn play_sound_event(
        &self,
        sound: &pumpkin_data::data_component_impl::IdOr<
            pumpkin_data::data_component_impl::SoundEvent,
        >,
        category: SoundCategory,
        position: &Vector3<f64>,
    ) {
        self.play_sound_event_fine(sound, category, position, 1.0, 1.0);
    }

    pub fn play_sound_event_fine(
        &self,
        sound: &pumpkin_data::data_component_impl::IdOr<
            pumpkin_data::data_component_impl::SoundEvent,
        >,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
    ) {
        let seed = rng().random::<i64>();
        let packet = CSoundEffect::new(
            data_to_proto_sound(sound),
            category,
            position,
            volume,
            pitch,
            seed,
        );
        self.broadcast_packet_all(&packet);
    }

    pub fn play_sound_event_expect(
        &self,
        player: &Player,
        sound: &pumpkin_data::data_component_impl::IdOr<
            pumpkin_data::data_component_impl::SoundEvent,
        >,
        category: SoundCategory,
        position: &Vector3<f64>,
    ) {
        let seed = rng().random::<i64>();
        let packet = CSoundEffect::new(
            data_to_proto_sound(sound),
            category,
            position,
            1.0,
            1.0,
            seed,
        );
        self.broadcast_packet_except(&[player.gameprofile.id], &packet);
    }

    pub fn play_sound_fine(
        &self,
        sound: Sound,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
    ) {
        self.play_sound_raw(sound as u16, category, position, volume, pitch);
    }

    /// Plays a custom sound event by identifier for all players in range.
    pub fn play_custom_sound(
        &self,
        sound_name: &str,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
    ) {
        let seed = rand::random::<i64>();
        let packet = CSoundEffect::new(
            pumpkin_protocol::IdOr::Value(pumpkin_protocol::SoundEvent {
                sound_name: sound_name.into(),
                range: None,
            }),
            category,
            position,
            volume,
            pitch,
            seed,
        );
        self.broadcast_packet_all(&packet);
    }

    /// Spawns a cluster of particles in the world for all players in range.
    pub fn spawn_particles(
        &self,
        particle: pumpkin_data::particle::Particle,
        pos: Vector3<f64>,
        count: u32,
        offset: Vector3<f32>,
        max_speed: f32,
    ) {
        let packet = CParticle::new(
            false,
            false,
            pos,
            offset,
            max_speed,
            count as i32,
            (particle.to_id() as i32).into(),
            &[],
        );
        self.broadcast_packet_all(&packet);
    }

    /// Plays a Bedrock level sound for players close enough to hear it.
    pub fn play_bedrock_level_sound(
        &self,
        sound_id: &str,
        position: &Vector3<f64>,
        extra_data: i32,
    ) {
        self.broadcast_bedrock_level_sound(sound_id, position, extra_data, "");
    }

    /// Plays a Bedrock level sound that the client resolves from the actor's sound definitions.
    pub fn play_bedrock_actor_sound(
        &self,
        sound_id: &str,
        position: &Vector3<f64>,
        actor_identifier: &str,
    ) {
        self.broadcast_bedrock_level_sound(sound_id, position, -1, actor_identifier);
    }

    fn broadcast_bedrock_level_sound(
        &self,
        sound_id: &str,
        position: &Vector3<f64>,
        extra_data: i32,
        actor_identifier: &str,
    ) {
        let packet = CLevelSoundEvent {
            sound_event: sound_id.to_string(),
            position: Vector3::new(position.x as f32, position.y as f32, position.z as f32),
            data: VarInt(extra_data),
            actor_identifier: actor_identifier.to_string(),
            is_baby: false,
            is_global: false,
            actor_unique_id: 0,
            fire_at_position: None,
        };
        let chunk_pos = BlockPos::floored_v(*position).chunk_position();

        for player in self.players.load().iter() {
            if is_within_chebyshev_distance(chunk_pos, player.get_entity().chunk_pos.load(), 1)
                && let ClientPlatform::Bedrock(client) = player.client.as_ref()
                && let Ok(data) = client.serialize_packet(&packet)
            {
                client.try_enqueue_packet(data);
            }
        }
    }

    pub fn play_sound_expect(
        &self,
        player: &Player,
        sound: Sound,
        category: SoundCategory,
        position: &Vector3<f64>,
    ) {
        self.play_sound_raw_expect(player, sound as u16, category, position, 1.0, 1.0);
    }

    pub fn play_sound_raw(
        &self,
        sound_id: u16,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
    ) {
        let seed = rand::rng().random::<i64>();
        self.play_sound_raw_with_seed(sound_id, category, position, volume, pitch, seed);
    }

    pub fn play_sound_raw_with_seed(
        &self,
        sound_id: u16,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
        seed: i64,
    ) {
        let packet = CSoundEffect::new(IdOr::Id(sound_id), category, position, volume, pitch, seed);

        // Calculate the number of chunks the sound can be heard from based on its volume.
        let audible_chunks = f64::from(volume.max(1.0)).ceil() as i32;
        let chunk_pos = BlockPos::floored_v(*position).chunk_position();

        let players = self.players.load();
        let recipients = players.iter().filter(|p| {
            let center = p.get_entity().chunk_pos.load();
            // If the sound reaches their chunk, send it!
            is_within_chebyshev_distance(chunk_pos, center, audible_chunks)
        });

        Self::broadcast_java_players(&packet, recipients);
    }

    pub fn play_sound_raw_expect(
        &self,
        player: &Player,
        sound_id: u16,
        category: SoundCategory,
        position: &Vector3<f64>,
        volume: f32,
        pitch: f32,
    ) {
        let seed = rand::rng().random::<i64>();
        let packet = CSoundEffect::new(IdOr::Id(sound_id), category, position, volume, pitch, seed);

        let audible_chunks = f64::from(volume.max(1.0)).ceil() as i32;
        let chunk_pos = BlockPos::floored_v(*position).chunk_position();

        let players = self.players.load();
        let recipients = players.iter().filter(|p| {
            // Skip the expected player
            if p.gameprofile.id == player.gameprofile.id {
                return false;
            }

            let center = p.get_entity().chunk_pos.load();
            is_within_chebyshev_distance(chunk_pos, center, audible_chunks)
        });

        Self::broadcast_java_players(&packet, recipients);
    }

    pub(crate) fn play_block_toggle_sound(&self, sound: Sound, position: BlockPos) {
        let sample = self
            .random
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_f32();
        self.play_sound_fine(
            sound,
            SoundCategory::Blocks,
            &position.to_centered_f64(),
            1.0,
            sample * 0.1 + 0.9,
        );
    }

    pub fn play_block_sound(&self, sound: Sound, category: SoundCategory, position: BlockPos) {
        let new_vec = Vector3::new(
            f64::from(position.0.x) + 0.5,
            f64::from(position.0.y) + 0.5,
            f64::from(position.0.z) + 0.5,
        );
        self.play_sound(sound, category, &new_vec);
    }

    pub fn play_block_sound_expect(
        &self,
        player: &Player,
        sound: Sound,
        category: SoundCategory,
        position: BlockPos,
    ) {
        let new_vec = Vector3::new(
            f64::from(position.0.x) + 0.5,
            f64::from(position.0.y) + 0.5,
            f64::from(position.0.z) + 0.5,
        );
        self.play_sound_expect(player, sound, category, &new_vec);
    }

    /// Whether the option of `[vanilla_fixes]` that `fix` reads is on.
    pub(crate) fn has_vanilla_fix(&self, fix: impl FnOnce(&VanillaFixesConfig) -> bool) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| fix(&server.advanced_config.vanilla_fixes))
    }

    /// The sounds of `state` as entities make them on it.
    pub(crate) fn sound_type(&self, state: &BlockState) -> &'static SoundType {
        if state.id.to_block() == &Block::RAW_COPPER_BLOCK
            && self.has_vanilla_fix(|fixes| fixes.mc223153)
        {
            Block::COPPER_BLOCK.default_state.get_sound_type()
        } else {
            state.get_sound_type()
        }
    }

    /// The throttle for this tick with the thresholds, maximum skip and curve from `settings`.
    fn throttle(
        &self,
        settings: impl FnOnce(&PerformanceConfig) -> Option<((f64, f64), u32, f64)>,
    ) -> Option<load::Throttle> {
        let server = self.server.upgrade()?;
        let (thresholds, max_skip, curve) = settings(&server.advanced_config.performance)?;
        load::Throttle::new(
            self.utilisation(),
            thresholds,
            max_skip,
            curve,
            self.region_ticks(),
        )
    }

    fn tickable_entities<'a>(
        &self,
        jobs: &RegionJobs<'_>,
        entities: &'a [Arc<dyn EntityBase>],
        active_chunks: &FxHashSet<Vector2<i32>>,
    ) -> Vec<&'a Arc<dyn EntityBase>> {
        let throttle = self.throttle(|config| {
            let config = &config.entities.tick_throttling;
            config.enabled.then_some((
                (config.start_threshold, config.max_threshold),
                config.max_skip_interval,
                config.curve,
            ))
        });
        let tickable = |entity: &Arc<dyn EntityBase>| {
            let base = entity.get_entity();
            let chunk = base.chunk_pos.load();
            if active_chunks.contains(&chunk) && self.level.is_chunk_loaded(&chunk) {
                return throttle.is_none_or(|throttle| {
                    !throttle.skips(u64::from(base.entity_id.cast_unsigned()))
                        || !load::may_skip_entity_tick(entity.as_ref())
                });
            }

            if let Some(mob) = entity.get_mob()
                && Arc::ptr_eq(&base.world.load().level, &self.level)
            {
                mob.release_chunk_tickets();
            }
            false
        };
        entities
            .iter()
            .zip(jobs.map(entities, 1024, tickable))
            .filter_map(|(entity, tickable)| tickable.then_some(entity))
            .collect()
    }

    fn ticks_blocks_only_with_entities(&self) -> bool {
        self.server.upgrade().is_some_and(|server| {
            server
                .advanced_config
                .performance
                .redstone
                .tick_blocks_only_with_entities
        })
    }

    fn ticks_blocks_in(
        &self,
        chunk: Vector2<i32>,
        active_chunks: &FxHashSet<Vector2<i32>>,
    ) -> bool {
        active_chunks.contains(&chunk)
            || (!self.ticks_blocks_only_with_entities()
                && Level::in_block_ticking_range(chunk, active_chunks))
    }

    /// Vanilla `BoundTickingBlockEntity.tick`: an entity that outlived its block must not take the
    /// new one for its own.
    fn tick_block_entity(self: &Arc<Self>, entity: &dyn BlockEntity) {
        if self
            .get_block_state_id_if_loaded(&entity.get_position())
            .is_some_and(|state| is_block_entity_of(entity, state.to_block()))
        {
            entity.tick(self);
        }
    }

    /// The block entities to tick: all in `active_chunks`, and the moving blocks in the ring
    /// around them, where block events already start pistons.
    // TODO: vanilla also ticks other block entities in the ring.
    pub(crate) fn block_entities_to_tick(
        self: &Arc<Self>,
        active_chunks: &FxHashSet<Vector2<i32>>,
    ) -> Vec<Arc<dyn BlockEntity>> {
        let throttle = self.throttle(|config| {
            let config = &config.block_entities.tick_throttling;
            config.enabled.then_some((
                (config.start_threshold, config.max_threshold),
                config.max_skip_interval,
                config.curve,
            ))
        });
        let mut block_entities =
            Self::active_block_entities(&self.ticking_block_entities, active_chunks, |entity| {
                !throttle.is_some_and(|throttle| {
                    throttle.skips(entity.get_position().as_long().cast_unsigned())
                        && load::may_skip_block_entity_tick(entity)
                })
            });
        let in_ring =
            |chunk| !active_chunks.contains(&chunk) && self.ticks_blocks_in(chunk, active_chunks);
        block_entities.extend(
            self.moving_blocks
                .in_chunks(in_ring)
                .iter()
                .filter_map(|pos| self.get_live_block_entity(pos)),
        );
        if self.regions.regionizer().is_some() {
            // The chunk scheduler saves the ones of a chunk that unloaded just before this tick.
            let mut last = None;
            block_entities.retain(|entity| {
                let chunk = entity.get_position().chunk_position();
                if last.is_none_or(|(pos, _)| pos != chunk) {
                    last = Some((chunk, self.level.is_chunk_loaded(&chunk)));
                }
                last.is_some_and(|(_, loaded)| loaded)
            });
        }
        // Moving pistons must see saved entities before their first collision pass.
        if !self.moving_blocks.is_empty() {
            block_entities.retain(|entity| {
                if !MovingBlocks::is_moving_block(entity.as_ref()) {
                    return true;
                }
                let chunk = entity.get_position().chunk_position();
                if self.level.are_entities_loaded(chunk) {
                    return true;
                }
                self.request_entity_chunk(chunk);
                false
            });
        }
        block_entities
    }

    /// Ticks the root region, and with it everything that concerns the world as a whole.
    /// Without region threading that is the whole world.
    pub fn tick(self: &Arc<Self>, server: &Arc<Server>) {
        let _tick = self
            .root_tick
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.ended.load(Ordering::Acquire) {
            self.tick_region(server, &self.regions.root);
        }
    }

    /// Waits for the last tick of all regions.
    pub(crate) async fn end_ticks(&self) {
        self.stop_regions().await;
        self.ended.store(true, Ordering::Release);
        while matches!(
            self.root_tick.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    /// The tick of a region that runs on a region thread. `None` stands for a whole world, whose
    /// root region ticks on its own thread.
    pub(crate) fn tick_threaded_region(
        self: &Arc<Self>,
        server: &Arc<Server>,
        region: Option<&region::WorldRegion>,
        turn: RegionTurn,
    ) {
        let start = Instant::now();
        let state = region.map_or(&self.regions.root, |region| &region.data.0);
        if let Some(region) = region {
            state.start_world_age(turn, self.shared_world_age());
            self.regions.refresh(region);
        }
        let view = state.view();
        let _unloads = view.sections.clone().map(|sections| {
            self.level.hold_unloads(UnloadHoldArea::Region {
                sections,
                active_chunks: view.active_chunks.clone(),
            })
        });
        let _scope = RegionScope::enter(self, state);
        // Do not flush mid-tick, as in `Server::tick`.
        let suspended = self.players_handled_by(state);
        Server::suspend_flushes(&suspended);
        if turn == RegionTurn::Frozen {
            self.tick_players_only(server, state);
        } else {
            self.tick_region(server, state);
        }
        self.flush_block_updates_of(state);
        Server::resume_flushes(&suspended);
        state.record_tick(start.elapsed());
    }

    /// What still runs while the game is frozen.
    pub(crate) fn tick_players_only(
        self: &Arc<Self>,
        server: &Arc<Server>,
        region: &Arc<RegionState>,
    ) {
        let jobs = RegionJobs::new(self, server, region);
        self.flush_block_updates_of(region);
        self.process_packets(&jobs);
        let players = self.players_of(region);
        jobs.batches(&players, 1, 4, |players| {
            for player in players {
                if let Some(_claim) = player.get_entity().claim_tick() {
                    player.tick(server);
                    player.run_tick_work();
                }
            }
        });
        for player in players.iter() {
            player.send_velocity_changes();
        }
        self.entity_tracker
            .update_region(self, &jobs, &self.entities_of(region), &players);
    }

    /// Handles the packets that waited for this tick.
    fn process_packets(&self, jobs: &RegionJobs<'_>) {
        let region = jobs.region;
        self.apply_remote_effects(region);
        let is_here = |player: &Player| std::ptr::eq(Arc::as_ptr(&player.world()), self);
        jobs.batches(&self.players_of(region), 1, 4, |players| {
            for player in players {
                if let Some(_claim) = player.get_entity().claim_tick() {
                    player.run_tick_work();
                    player.process_inbound_packets(|chunk| {
                        is_here(player) && self.owns(region, chunk)
                    });
                }
            }
        });
        if region.is_root() {
            for player in self.players_in_credits.load().iter() {
                if let Some(_claim) = player.get_entity().claim_tick() {
                    player.run_tick_work();
                    player.process_inbound_packets(|_| is_here(player));
                }
            }
        }
    }

    fn tick_raids(self: &Arc<Self>, region: &RegionState) {
        let lock_raids = || {
            self.raids
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let owned = |raid: &raid::Raid| self.owns(region, raid.center.chunk_position());
        if !region.is_root() && !lock_raids().raid_map.values().any(owned) {
            return;
        }
        let raids_tick = self
            .raids_tick_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Raids of other regions stay visible while these tick.
        let mut raids = lock_raids().take(owned);
        let effects = raids.tick(self);
        let mut guard = lock_raids();
        if region.is_root() {
            guard.tick_counter += 1;
        }
        guard.raid_map.extend(raids.raid_map);
        drop(guard);
        drop(raids_tick);
        for effect in effects {
            effect.apply();
        }
    }

    #[expect(clippy::too_many_lines)]
    fn tick_region(self: &Arc<Self>, server: &Arc<Server>, region: &Arc<RegionState>) {
        let start = Instant::now();
        let mut phase = PhaseTimer::start(region, Phase::Packets);
        let jobs = RegionJobs::new(self, server, region);

        self.flush_block_updates_of(region);
        if region.is_root() {
            // Scan newly loaded chunks for POIs before the packets, so `/locate poi` finds them.
            self.process_poi_chunks();
        }
        // Vanilla `processPacketsAndTick` handles every player's queued packets before the level
        // tick advances time and runs scheduled ticks, and so before any player ticks.
        let t_packets = Instant::now();
        self.process_packets(&jobs);
        let packet_elapsed = t_packets.elapsed();
        // Vanilla `ServerLevel.tick` is handling the tick from its start through `runBlockEvents`.
        region.handling_tick.store(true, Ordering::Relaxed);
        phase.next(Phase::Activation);
        if region.is_root() {
            self.update_tickets();
        }
        self.activate_chunks(region);
        self.announce_chunk_changes(region);
        if region.is_root() {
            self.tick_environment();
        }
        self.tick_raids(region);

        // Vanilla `ThreadedLevelLightEngine` drains on the light thread between ticks, so
        // random ticks and precipitation read light from the last tick's changes. One
        // tick-thread slice here; leftover lighting can lag a few ticks behind the blocks.
        if region.is_root() {
            self.level.light_engine.drain_queued(&self.level);
        }
        phase.next(Phase::Chunks);
        let t_chunks = Instant::now();
        self.tick_chunks_of(&jobs);
        let chunk_elapsed = t_chunks.elapsed();
        // After player packets and scheduled ticks, before entities, like vanilla: a block
        // placed by a packet is already there when an event queued last tick runs.
        phase.next(Phase::BlockEvents);
        self.flush_block_updates_of(region);
        self.flush_block_events_of(region);
        region.handling_tick.store(false, Ordering::Relaxed);

        let players = self.players_of(region);
        let player_count = players.len();

        phase.next(Phase::Players);
        let t_players = Instant::now();
        jobs.batches(&players, 1, 4, |players| {
            for player in players {
                if let Some(_claim) = player.get_entity().claim_tick() {
                    player.tick(server);
                    player.run_tick_work();
                }
            }
        });
        // A player can teleport into another region at any time.
        let still_here = |player: &Player| {
            let entity = player.get_entity();
            Arc::ptr_eq(&entity.world.load(), self) && self.owns(region, entity.chunk_pos.load())
        };
        // Vanilla `ServerPlayer.pushEntities`: one player after another, not while frozen
        if !region.is_root() || self.regions.is_whole() || server.tick_rate_manager.runs_normally()
        {
            for player in players.iter().filter(|player| still_here(player)) {
                player.push_entities();
            }
        }
        // One player after another, before entities move, like vanilla `doTick` after the
        // level tick
        for player in players.iter().filter(|player| still_here(player)) {
            touch_entities(self, player);
        }
        let player_elapsed = t_players.elapsed();

        self.drain_pending_portal_teleports(region);

        let entities_to_tick = self.entities_of(region);
        let entity_count = entities_to_tick.len();
        let active_chunks = self.active_chunks_of(region);

        phase.next(Phase::Entities);
        let t_entities = Instant::now();
        let tickable = self.tickable_entities(&jobs, &entities_to_tick, &active_chunks);

        let despawns_in_peaceful = |entity: &dyn EntityBase| {
            !entity.get_entity().entity_type.allowed_in_peaceful && entity.get_mob().is_some()
        };
        let needs_ordered_entity_ticks = {
            let info = self.level_info.load();
            tickable.iter().any(|entity| {
                let base = entity.get_entity();
                // Rideable minecarts can board entities. Command block minecarts can
                // mount them or change difficulty during their turn.
                base.entity_type == &EntityType::MINECART
                    || (info.game_rules.command_blocks_work
                        && base.entity_type == &EntityType::COMMAND_BLOCK_MINECART)
                    || (info.difficulty == Difficulty::Peaceful
                        && despawns_in_peaceful(entity.as_ref()))
                    || base.has_vehicle()
            })
        };
        // Discarding a mob can dismount riders and release a leash at a saved position.
        // Entities that can affect each other tick in list order; separate islands run in
        // parallel.
        let islands = if needs_ordered_entity_ticks || !jobs.pays_to_plan() {
            None
        } else {
            self.plan_entity_islands(
                &jobs,
                &server.plugin_manager,
                &server.advanced_config.world.entity_islands,
                &entities_to_tick,
                &tickable,
                &players,
            )
        };
        let first_order = self.level.reserve_entity_tick_orders(tickable.len());
        let set_turn_order = |index: usize| {
            order::set_entity_order(Some(first_order + index as u64 * order::ORDERS_PER_ENTITY));
        };

        let discard_peaceful_mob = |index: usize| {
            // Use the mob's original turn order for spawns and scheduled block or fluid ticks.
            let entity = tickable[index];
            set_turn_order(index);
            if self.discard_entity(entity.as_ref()) {
                let base = entity.get_entity();
                // Java advances the tick count and handles the leash after discarding the mob.
                base.tick_count.fetch_add(1, Relaxed);
                base.tick_leash(entity.as_ref());
                // Release the holder even when a plugin vetoes the lead drop.
                base.remove_leash();
            }
        };
        let should_discard = |index: usize| {
            despawns_in_peaceful(tickable[index].as_ref())
                && self.level_info.load().difficulty == Difficulty::Peaceful
        };
        if let Some(islands) = islands {
            // A late switch to Peaceful can require removals with unbounded effects.
            // Skip the mob's turn. Other entities can still find, damage, or kill it
            // before the serial discard runs.
            let deferred = std::sync::Mutex::new(Vec::new());
            jobs.each(islands.islands.len(), |island| {
                for &index in &islands.islands[island] {
                    if tickable[index].get_entity().is_removed() {
                        continue;
                    }
                    if should_discard(index) {
                        deferred
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(index);
                    } else {
                        #[cfg(debug_assertions)]
                        entity_islands::enter(&islands, tickable[index].get_entity().entity_id);
                        set_turn_order(index);
                        tick_entity(tickable[index].as_ref(), server);
                    }
                }
                order::set_entity_order(None);
                #[cfg(debug_assertions)]
                entity_islands::leave();
            });
            let mut deferred = deferred
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            deferred.sort_unstable();
            for index in deferred {
                discard_peaceful_mob(index);
            }
            order::set_entity_order(None);
            // Position riders outside the parallel workers, including links established
            // externally after the tick was planned.
            jobs.batches(&tickable, 64, 256, |entities| {
                for entity in entities {
                    if !entity.is_passenger() && entity.get_entity().has_passengers() {
                        crate::entity::ride_tick_riders(entity.as_ref());
                    }
                }
            });
        } else {
            let ticking = std::cell::OnceCell::new();
            for (index, entity) in tickable.iter().enumerate() {
                let base = entity.get_entity();
                if base.is_removed() {
                    continue;
                }
                if should_discard(index) {
                    discard_peaceful_mob(index);
                    continue;
                }
                // Vanilla still checks despawn at the rider's own slot. Its gameplay
                // tick happens when its vehicle reaches the passenger tree.
                if base.get_vehicle().is_some_and(|vehicle| {
                    // A plugin can mount an entity on a player. A root player runs in
                    // the player phase, so its passenger still needs a list turn.
                    let vehicle_can_tick_passengers =
                        vehicle.get_player().is_none() || vehicle.is_passenger();
                    let vehicle = vehicle.get_entity();
                    vehicle_can_tick_passengers
                        && !vehicle.is_removed()
                        && vehicle.has_passenger(base.entity_id)
                }) {
                    continue;
                }
                set_turn_order(index);
                tick_entity(entity.as_ref(), server);
                if !base.is_removed() && base.has_passengers() {
                    let ticking = ticking.get_or_init(|| {
                        tickable
                            .iter()
                            .map(|entity| entity.get_entity().entity_id)
                            .collect()
                    });
                    tick_passengers(entity.as_ref(), ticking, server);
                }
            }
            order::set_entity_order(None);
        }
        self.order_tick_spawns(region);
        let entity_elapsed = t_entities.elapsed();

        // Like vanilla `sendChanges`: before the next tick's packets
        for player in players.iter() {
            player.send_velocity_changes();
        }
        phase.next(Phase::Tracker);
        self.entity_tracker
            .update_region(self, &jobs, &self.entities_of(region), &players);

        let ticking_block_entities = self.block_entities_to_tick(&active_chunks);
        let block_entity_count = ticking_block_entities.len();

        phase.next(Phase::BlockEntities);
        let t_be = Instant::now();
        if self.moving_blocks.is_empty() {
            jobs.batches(&ticking_block_entities, 16, 64, |batch| {
                for be in batch {
                    if be.game_event_listener().is_none() {
                        self.tick_block_entity(be.as_ref());
                    }
                }
            });
        } else {
            let (moving_blocks, other_block_entities): (Vec<_>, Vec<_>) = ticking_block_entities
                .iter()
                .partition(|be| MovingBlocks::is_moving_block(be.as_ref()));
            jobs.batches(&other_block_entities, 16, 64, |batch| {
                for be in batch {
                    if be.game_event_listener().is_none() {
                        self.tick_block_entity(be.as_ref());
                    }
                }
            });
            // Moving blocks push entities, so they tick one at a time like vanilla.
            self.moving_blocks
                .tick(self, moving_blocks, |chunk| self.owns(region, chunk));
        }
        for be in &ticking_block_entities {
            if be.game_event_listener().is_some() {
                self.tick_block_entity(be.as_ref());
            }
        }
        // Drained after all ticks, so changes (hopper -> chest) land in the same tick.
        self.flush_block_entities(&active_chunks);
        if region.is_root() && self.level.chunk_save_hook.load().is_none() {
            self.attach_level_hooks();
        }
        let block_entity_elapsed = t_be.elapsed();

        self.level
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .send_change();

        if let Some(ref fight_mutex) = self.dragon_fight
            && self.owns(region, Vector2::new(0, 0))
        {
            dragon_fight::DragonFight::tick(fight_mutex, self);
        }

        let total_elapsed = start.elapsed();
        if total_elapsed.as_millis() > 50 {
            debug!(
                "Slow Tick [{}ms]: Packets: {:?} | Chunks: {:?} | Players({}): {:?} | Entities({}): {:?} | Block Entities({}): {:?}",
                total_elapsed.as_millis(),
                packet_elapsed,
                chunk_elapsed,
                player_count,
                player_elapsed,
                entity_count,
                entity_elapsed,
                block_entity_count,
                block_entity_elapsed,
            );
        }
    }

    fn plan_entity_islands(
        &self,
        jobs: &RegionJobs<'_>,
        plugins: &crate::plugin::PluginManager,
        islands_config: &pumpkin_config::world::EntityIslandsConfig,
        entities_to_tick: &[Arc<dyn EntityBase>],
        tickable: &[&Arc<dyn EntityBase>],
        players: &[Arc<Player>],
    ) -> Option<entity_islands::Islands> {
        let plan_islands = !entity_islands::plugins_observe_entity_ticks(plugins)
            && !tickable.iter().any(|entity| {
                entity
                    .get_mob()
                    .is_some_and(|mob| mob.requires_serial_tick(plugins))
            })
            && jobs
                .region
                .island_schedule
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .should_plan(tickable.len());
        if plan_islands {
            let islands = (|| {
                let mut passive_writes = Vec::new();
                let observes_block_writes =
                    entity_islands::plugins_observe_passive_block_writes(plugins);
                for entity in entities_to_tick {
                    if let Some(mob) = entity.get_mob()
                        && let Some(reach) = mob.passive_block_writes()
                    {
                        if observes_block_writes || mob.requires_serial_tick(plugins) {
                            return None;
                        }
                        passive_writes.push((entity.get_entity().entity_id, reach));
                    }
                }
                let reports = jobs.map(tickable, 64, |entity| {
                    entity_islands::EntityReach::of(entity.as_ref(), islands_config)
                });
                let block_write_checks: Vec<_> = reports
                    .iter()
                    .zip(tickable)
                    .map(|(report, entity)| report.block_write_check(entity.as_ref()))
                    .collect();
                let mut reaches = entity_islands::resolve(reports, islands_config)?;
                entity_islands::prune_block_writes(
                    self,
                    &mut reaches,
                    &block_write_checks,
                    &passive_writes,
                )?;
                let nodes: Vec<_> = tickable
                    .iter()
                    .map(|entity| entity.get_entity().entity_id)
                    .zip(reaches)
                    .collect();
                let ticking: FxHashSet<i32> = nodes.iter().map(|(id, _)| *id).collect();
                let idle_entities: Vec<_> = entities_to_tick
                    .iter()
                    .map(|entity| entity.get_entity())
                    .filter(|entity| !ticking.contains(&entity.entity_id))
                    .map(|entity| (entity.entity_id, entity.bounding_box.load()))
                    .collect();
                // Includes the vehicle, like the pickup area.
                let player_bodies: Vec<_> = players
                    .iter()
                    .map(|player| (player.get_entity().entity_id, pickup_body(player).0))
                    .collect();
                let mut islands = entity_islands::partition_with_passive_writes(
                    &nodes,
                    &idle_entities,
                    &player_bodies,
                    &passive_writes,
                )?;
                // Start the largest islands first.
                islands
                    .islands
                    .sort_by_key(|island| std::cmp::Reverse(island.len()));
                Some(islands)
            })();
            let parallel = jobs
                .region
                .island_schedule
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record_plan(islands.as_ref().map_or(tickable.len(), |islands| {
                    islands.islands.first().map_or(0, Vec::len)
                }));
            islands.filter(|_| parallel)
        } else {
            None
        }
    }

    /// For clients that have changed a block by themselves.
    pub(crate) fn resend_block(&self, position: &BlockPos) {
        if let Some(state) = self.get_block_state_id_if_loaded(position) {
            self.register_block_change(*position, state);
        }
    }

    fn send_block_updated(
        &self,
        position: &BlockPos,
        old_state: BlockStateId,
        new_state: BlockStateId,
    ) {
        self.register_block_change(*position, new_state);
        // Extracted collision lists are canonical VoxelShape.toAabbs() geometry.
        if old_state.to_state().collision_shapes == new_state.to_state().collision_shapes {
            return;
        }
        let ticking = {
            let active = self
                .active_chunks
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            active.contains(&position.chunk_position())
        };
        if !ticking {
            return;
        }
        let sequence = self
            .navigation_change_sequence
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        for entity in self.entities.navigating_near(position) {
            if let Some(mob) = entity.get_mob() {
                mob.get_mob_entity()
                    .on_navigation_block_changed(*position, self.uuid, sequence);
            }
        }
    }

    pub fn register_block_change(&self, position: BlockPos, block_state_id: BlockStateId) {
        self.post(position.chunk_position(), |mail| {
            mail.block_changes.insert(position, block_state_id);
        });
    }

    /// Queues block state changes for broadcast to nearby players.
    ///
    /// Call [`flush_block_updates`](Self::flush_block_updates) afterward to send the packets.
    pub fn queue_block_updates(&self, changes: &[(BlockPos, BlockStateId)]) {
        for (pos, state_id) in changes {
            self.register_block_change(*pos, *state_id);
        }
    }

    /// Sends the queued block changes, one packet per chunk section. Those of a whole world wait
    /// for its next tick if another thread calls this.
    pub fn flush_block_updates(&self) {
        if self.may_help_region() {
            self.flush_block_updates_of(&self.current_region());
        }
    }

    fn flush_block_updates_of(&self, region: &RegionState) {
        let mut tick = region.take_tick_state();
        let changes = &mut tick.block_change_buffer;
        region.take(|mail| changes.extend(mail.block_changes.drain()));
        if self.regions.regionizer().is_some() {
            changes.retain(|&(pos, state)| {
                let owned = self.owns(region, pos.chunk_position());
                if !owned {
                    self.register_block_change(pos, state);
                }
                owned
            });
        }
        let players = self.players.load();
        if !changes.is_empty() && !players.is_empty() {
            region.flushes.fetch_add(1, Ordering::SeqCst);
            self.send_block_changes(&players, changes);
            region.flushes.fetch_add(1, Ordering::SeqCst);
        }
        changes.clear();
        region.put_tick_state(tick);
    }

    fn send_block_changes(
        &self,
        players: &[Arc<Player>],
        changes: &mut [(BlockPos, BlockStateId)],
    ) {
        let section_key = |(pos, _): &(BlockPos, BlockStateId)| {
            let section = chunk_section_from_pos(pos);
            (section.x, section.z, section.y)
        };
        changes.sort_unstable_by_key(section_key);
        let has_bedrock = players
            .iter()
            .any(|player| matches!(player.client.as_ref(), ClientPlatform::Bedrock(_)));

        // TODO: only send packet to players who have the chunks loaded
        // TODO: Send light updates to update the wire directly next to a broken block
        for updates in changes.chunk_by(|a, b| section_key(a) == section_key(b)) {
            let section = chunk_section_from_pos(&updates[0].0);
            let chunk_pos = Vector2::new(section.x, section.z);
            let in_range = |player: &&Arc<Player>| {
                player
                    .watched_section
                    .load()
                    .is_within_distance(chunk_pos.x, chunk_pos.y)
            };

            if let [(block_pos, block_state_id)] = updates {
                self.broadcast_to_chunk_editioned(
                    chunk_pos,
                    &CBlockUpdate::new(*block_pos, i32::from(block_state_id.as_u16()).into()),
                    &CUpdateBlock::new(*block_pos, BlockState::to_be_network_id(*block_state_id)),
                );
            } else {
                Self::broadcast_java_players(
                    &CMultiBlockUpdate::new(updates),
                    players.iter().filter(in_range),
                );
                if has_bedrock {
                    for player in players.iter().filter(in_range) {
                        if let ClientPlatform::Bedrock(client) = player.client.as_ref() {
                            for (block_pos, block_state_id) in updates {
                                let packet = CUpdateBlock::new(
                                    *block_pos,
                                    BlockState::to_be_network_id(*block_state_id),
                                );
                                if let Ok(data) = client.serialize_packet(&packet) {
                                    client.try_enqueue_packet(data);
                                }
                            }
                        }
                    }
                }
            }

            // Vanilla `broadcastBlockEntityIfNeeded`: only states with a block entity.
            for (block_pos, block_state_id) in updates {
                if !block_state_id.to_block().has_block_entity() {
                    continue;
                }
                let Some(block_entity) = self.get_block_entity(block_pos) else {
                    continue;
                };
                if let Some(nbt) = block_entity.update_packet_nbt() {
                    let bytes = pumpkin_nbt::Nbt::from(nbt).write_unnamed();
                    self.broadcast_to_chunk(
                        chunk_pos,
                        &CBlockEntityData::new(
                            *block_pos,
                            VarInt(block_entity.get_id() as i32),
                            bytes.as_ref().into(),
                        ),
                    );
                }
                if has_bedrock
                    && let Some(data) = block_entity.bedrock_block_actor_data(*block_state_id)
                {
                    self.broadcast_to_chunk_bedrock(
                        chunk_pos,
                        &CBlockActorData::new(*block_pos, data),
                    );
                }
            }

            if has_bedrock {
                for player in players.iter().filter(in_range) {
                    if let ClientPlatform::Bedrock(client) = player.client.as_ref() {
                        for (block_pos, block_state_id) in updates {
                            let packet = CUpdateBlock::with_layer(
                                *block_pos,
                                BlockState::to_be_network_id(bedrock_water_state(*block_state_id)),
                                1,
                            );
                            if let Ok(data) = client.serialize_packet(&packet) {
                                client.try_enqueue_packet(data);
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn tick_environment(self: &Arc<Self>) {
        let advance_time = self.level_info.load().game_rules.advance_time;
        let dropped_ticks = self.regions.dropped_ticks.swap(0, Relaxed);
        // Every region needs this lock to start a tick, so the cleanup comes after it.
        let (previous_age, world_age, time_of_day) = {
            let mut level_time = self
                .level_time
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let previous_age = level_time.world_age;
            level_time.world_age += dropped_ticks;
            // Vanilla `ServerLevel.tickTime`. Periodic `CUpdateTime` is
            // `forceGameTimeSynchronization` in `Server::tick_worlds`, *before*
            // this increment.
            level_time.tick(advance_time);
            (previous_age, level_time.world_age, level_time.time_of_day)
        };

        if previous_age.div_euclid(CLEANUP_INTERVAL) != world_age.div_euclid(CLEANUP_INTERVAL) {
            self.level.should_unload.store(true, Relaxed);
            let mut cleaned_chunks = self.entity_chunks_to_clean();
            if !cleaned_chunks.is_empty() {
                let world_clone = self.clone();
                if let Some(server) = self.server.upgrade() {
                    server.spawn_task(async move {
                        world_clone.retain_active_raid_entity_chunks(&mut cleaned_chunks);
                        if !cleaned_chunks.is_empty() {
                            world_clone.remove_entities_in_chunks(&cleaned_chunks).await;
                            world_clone.level.clean_entity_chunks(&cleaned_chunks);
                        }
                    });
                }
            }
            self.level.level_channel.notify();
        }

        self.worldborder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tick();
        self.advance_weather();
        let should_reset_weather = {
            let mut weather = self
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            weather.tick_levels(self);
            self.can_have_weather()
                && weather.should_advance_cycle(self)
                && (weather.raining || weather.thundering)
        };

        if self.should_skip_night() {
            let morning = time_of_day + 24000;
            let skipped = self.skip_time(
                morning - morning % 24000 - time_of_day,
                TimeSkipReason::NightSkip,
            );
            if skipped.is_some() {
                self.wake_up_all_players();
            }

            if should_reset_weather {
                self.set_weather(0, 0, false, false, WeatherCause::Sleep);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn tick_chunks(self: &Arc<Self>) {
        self.tick_chunks_of(&RegionJobs::without_server(self));
    }

    /// Vanilla ticks blocks only in chunks with loaded neighbors. A block that is not loaded reads
    /// as air here, and leaves or sugar cane next to it would break. Neighbors that nobody loads,
    /// such as those of a forced chunk, or that can't be loaded are not waited for.
    fn waits_for_neighbor(&self, pos: &BlockPos, reach: i32) -> bool {
        let chunk = pos.chunk_position();
        let steps = [-reach, 0, reach];
        steps
            .iter()
            .flat_map(|x| steps.map(|z| pos.add(*x, 0, z).chunk_position()))
            .any(|neighbor| neighbor != chunk && self.level.is_chunk_on_its_way(&neighbor))
    }

    #[expect(clippy::too_many_lines)]
    fn tick_chunks_of(self: &Arc<Self>, jobs: &RegionJobs<'_>) {
        let region = jobs.region;
        let random_tick_speed = self.level_info.load().game_rules.random_tick_speed;

        let active_chunks = self.active_chunks_of(region);
        let view = region.view();
        let mut tick = region.take_tick_state();
        let TickState {
            tick_data,
            block_tick_budget,
            ..
        } = &mut tick;
        let area = TickArea {
            clock: if region.is_root() {
                self.level.advance_tick_clock()
            } else {
                region.advance_clock()
            },
            active_chunks: &active_chunks,
            sections: view.sections.as_deref(),
            only_entity_ticking_chunks: self.ticks_blocks_only_with_entities(),
            block_tick_budget: self.server.upgrade().and_then(|server| {
                let config = &server
                    .advanced_config
                    .performance
                    .redstone
                    .update_throttling;
                block_tick_budget.next(self.utilisation(), config)
            }),
        };
        // Collected ticks leave their chunk, so it must stay loaded until they ran. The tick of
        // a threaded region has its own hold.
        let unloads = region
            .is_root()
            .then(|| self.level.hold_unloads(UnloadHoldArea::Everything));
        self.level
            .get_tick_data(tick_data, &area, random_tick_speed);
        block_tick_budget.record(tick_data.block_ticks.len());

        // 1. Block ticks, then fluid ticks, one at a time in collected order (vanilla
        // `ServerLevel.tick`). Redstone depends on this order.
        // TODO: run independent redstone islands in parallel.
        region.lock_block_ticks().start(&mut tick_data.block_ticks);
        loop {
            // The lock must be released before the tick runs.
            let next = region.lock_block_ticks().next();
            let Some((pos, scheduled_block, priority)) = next else {
                break;
            };
            let (block, state_id) = self.get_block_and_state_id(&pos);
            if block.id != scheduled_block.id {
                continue;
            }
            if self.waits_for_neighbor(&pos, 1) {
                // An autosave can come while the chunk doesn't have the tick.
                self.level.schedule_persistent_block_tick(
                    block,
                    pos,
                    NEIGHBOR_RETRY_TICKS,
                    priority,
                );
                continue;
            }
            if let Some(pumpkin_block) = self.block_registry.get_pumpkin_block(block.id) {
                pumpkin_block.on_scheduled_tick(OnScheduledTickArgs {
                    world: self,
                    block,
                    state_id,
                    position: &pos,
                });
            }
        }
        region.lock_block_ticks().finish(&mut tick_data.block_ticks);

        // 2. Fluid ticks, collected only now (vanilla `ServerLevel.tick`)
        self.level.collect_fluid_ticks(tick_data, &area);
        for &pos in &tick_data.chunks_waiting_for_entities {
            self.request_entity_chunk(pos);
        }
        for scheduled_tick in &tick_data.fluid_ticks {
            let pos = scheduled_tick.position;
            let fluid = self.get_fluid(&pos);
            // Vanilla `tickFluid`: a stale tick must not run on a replacement fluid.
            // TODO: Pumpkin has no flowing fluid types, so flowing and source still match.
            if fluid.id != scheduled_tick.value.id {
                continue;
            }
            if self.waits_for_neighbor(&pos, FLUID_REACH) {
                let priority = scheduled_tick.priority;
                self.schedule_fluid_tick(fluid, pos, NEIGHBOR_RETRY_TICKS, priority);
                self.level.read_chunk_sync(&pos.chunk_position(), |chunk| {
                    chunk.mark_dirty(true);
                });
                continue;
            }
            if let Some(pumpkin_fluid) = self.block_registry.get_pumpkin_fluid(fluid.id) {
                pumpkin_fluid.on_scheduled_tick(self, fluid, &pos);
            }
        }
        drop(unloads);

        // 3. Parallel Random Ticks via Rayon
        // TODO: vanilla runs these in order too; observers on crops get their tick order from it.
        jobs.batches(&tick_data.random_ticks, 32, 256, |batch| {
            for scheduled_tick in batch {
                let pos = scheduled_tick.position;
                let (block_and_state, fluid) =
                    match (scheduled_tick.tick_block, scheduled_tick.tick_fluid) {
                        (true, true) => {
                            let state_id = self.get_block_state_id(&pos);
                            (
                                Some((state_id.to_block(), state_id)),
                                Some(Fluid::of_block_state(state_id)),
                            )
                        }
                        (true, false) => (Some(self.get_block_and_state_id(&pos)), None),
                        (false, true) => (None, Some(self.get_fluid(&pos))),
                        (false, false) => (None, None),
                    };

                if let Some((block, state_id)) = block_and_state
                    && let Some(pumpkin_block) = self.block_registry.get_pumpkin_block(block.id)
                {
                    pumpkin_block.random_tick(RandomTickArgs {
                        world: self,
                        block,
                        state_id,
                        position: &pos,
                    });
                }

                if let Some(fluid) = fluid
                    && let Some(pumpkin_fluid) = self.block_registry.get_pumpkin_fluid(fluid.id)
                {
                    pumpkin_fluid.random_tick(fluid, self, &pos);
                }
            }
        });

        // 4. Calculate Spawn List (Sequential setup)
        let spawn_state = region.spawn_state.load();
        let (spawn_mobs, spawn_monsters, peaceful) = {
            let lock = self.level_info.load();
            (
                lock.game_rules.spawn_mobs,
                lock.game_rules.spawn_monsters,
                lock.difficulty == Difficulty::Peaceful,
            )
        };
        let spawn_enemies = !peaceful && spawn_monsters && spawn_mobs;
        let spawn_list = spawn_list_for_tick(self, &spawn_state, spawn_mobs, spawn_enemies);

        // Read once instead of per chunk, as all regions of the world share these locks.
        let (raining, thundering) = (self.is_raining(), self.is_thundering());
        let border = *self
            .worldborder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // 5. Chunk Weather (thunder, ice, snow, cauldron precipitation)
        for &chunk_pos in active_chunks.iter() {
            self.tick_chunk_weather(chunk_pos, random_tick_speed, raining, thundering);
        }

        // 6. Vanilla `tickSpawningChunk`: inhabited time, then spawning, in shuffled order.
        let spawning_chunks = &mut tick.spawning_chunks;
        for pos in active_chunks.iter() {
            if let Some(chunk) = self.level.read_chunk_sync(pos, std::clone::Clone::clone) {
                spawning_chunks.push((*pos, chunk));
            }
        }
        if !spawn_list.is_empty() {
            tick.spawnable_categories.update(self, spawning_chunks);
            spawning_chunks.shuffle(&mut rng());
        }
        for (pos, chunk) in spawning_chunks.iter() {
            chunk.inhabited_time.fetch_add(1, Relaxed);
            self.tick_spawning_chunk(
                *pos,
                chunk,
                &spawn_list,
                &tick.spawnable_categories,
                &spawn_state,
                &border,
                thundering,
            );
        }
        spawning_chunks.clear();
        region.put_tick_state(tick);

        // These pick players from the whole world.
        if region.is_root() && spawn_mobs && self.dimension == Dimension::OVERWORLD {
            self.phantom_spawner.tick(self, spawn_enemies);
            self.patrol_spawner.tick(self, spawn_enemies);
            self.cat_spawner.tick(self);
            self.village_siege.tick(self, spawn_enemies);
            self.wandering_trader_spawner.tick(self);
        }
    }

    pub fn contains_any_liquid(&self, bounding_box: BoundingBox) -> bool {
        let min_x = bounding_box.min.x.floor() as i32;
        let max_x = bounding_box.max.x.ceil() as i32;
        let min_y = bounding_box.min.y.floor() as i32;
        let max_y = bounding_box.max.y.ceil() as i32;
        let min_z = bounding_box.min.z.floor() as i32;
        let max_z = bounding_box.max.z.ceil() as i32;

        for x in min_x..max_x {
            for y in min_y..max_y {
                for z in min_z..max_z {
                    let pos = BlockPos::new(x, y, z);
                    if self.get_fluid_and_fluid_state(&pos).0.id != Fluid::EMPTY.id {
                        return true;
                    }
                }
            }
        }

        false
    }

    // FlowingFluid.getFlow()
    pub fn get_fluid_velocity(
        &self,
        pos0: BlockPos,
        fluid0: &Fluid,
        state0: &FluidState,
    ) -> Vector3<f64> {
        let mut velo = Vector3::default();

        for dir in BlockDirection::horizontal() {
            let offset = dir.to_offset();
            let pos = pos0.offset(offset);

            let (neighbor_fluid, neighbor_state) = self.get_fluid_and_fluid_state(&pos);

            if neighbor_fluid.matches_type(fluid0) {
                let mut neighbor_height = neighbor_state.height;
                let mut amplitude = 0.0;

                if neighbor_height == 0.0 {
                    let state_id = self.get_block_state_id(&pos);
                    let block_id = state_id.to_block_id();
                    let block_state = state_id.to_state();

                    let blocks_movement = blocks_movement(block_state, block_id);

                    if !blocks_movement {
                        let down_pos = pos.down();
                        let (down_fluid, down_state) = self.get_fluid_and_fluid_state(&down_pos);

                        if down_fluid.matches_type(fluid0) {
                            neighbor_height = down_state.height;
                            if neighbor_height > 0.0 {
                                amplitude = f64::from(state0.height)
                                    - (f64::from(neighbor_height) - 0.888_888_9);
                            }
                        }
                    }
                } else if neighbor_height > 0.0 {
                    amplitude = f64::from(state0.height) - f64::from(neighbor_height);
                }

                if amplitude != 0.0 {
                    velo.x += f64::from(offset.x) * amplitude;
                    velo.z += f64::from(offset.z) * amplitude;
                }
            }
        }

        if state0.falling {
            for dir in BlockDirection::horizontal() {
                let pos = pos0.offset(dir.to_offset());

                if self.is_solid_face(fluid0.id, pos, dir.to_block_direction())
                    || self.is_solid_face(fluid0.id, pos.up(), dir.to_block_direction())
                {
                    if velo.length_squared() != 0.0 {
                        velo = velo.normalize();
                    }

                    velo.y -= 6.0;
                    break;
                }
            }
        }

        if velo.length_squared() == 0.0 {
            velo
        } else {
            velo.normalize()
        }
    }

    // FlowingFluid.isSolidFace()
    fn is_solid_face(&self, fluid0_id: u16, pos: BlockPos, direction: BlockDirection) -> bool {
        let id = self.get_block_state_id(&pos);

        let fluid = Fluid::from_state_id(id).unwrap_or(&Fluid::EMPTY);

        if Fluid::same_fluid_type(fluid.id, fluid0_id) {
            return false;
        }

        if direction == BlockDirection::Up {
            return true;
        }

        let block = Block::from_state_id(id);
        let state = BlockState::from_id(id);

        // Doesn't count blue ice or packed ice

        if block == &Block::ICE || block == &Block::FROSTED_ICE {
            return false;
        }

        state.is_side_solid(direction)
    }

    pub fn check_outline<F>(
        bounding_box: &BoundingBox,
        pos: BlockPos,
        state: &BlockState,
        use_outline_shape: bool,
        mut using_outline_shape: F,
    ) -> bool
    where
        F: FnMut(&BoundingBox),
    {
        if state.outline_shapes.is_empty() {
            // Apparently we need this for air and moving pistons

            return true;
        }

        let mut inside = false;
        'shapes: for shape in state.get_block_outline_shapes_at(&pos) {
            let outline_shape = shape.at_pos(pos);

            if outline_shape.intersects(bounding_box) {
                inside = true;

                if !use_outline_shape {
                    break 'shapes;
                }

                using_outline_shape(&outline_shape);
            }
        }

        inside
    }

    pub fn check_collision<F>(
        bounding_box: &BoundingBox,
        pos: BlockPos,
        state: &BlockState,
        use_collision_shape: bool,
        mut on_collision: F,
    ) -> bool
    where
        F: FnMut(&BoundingBox),
    {
        if state.is_air() || !state.is_solid() {
            return false;
        }

        let mut shapes = state
            .get_block_collision_shapes_at(&pos)
            .map(|shape| shape.at_pos(pos));

        if use_collision_shape {
            let mut collided = false;
            for collision_shape in shapes {
                if collision_shape.intersects(bounding_box) {
                    collided = true;
                    // Convert to BB and trigger the callback
                    on_collision(&collision_shape);
                }
            }
            collided
        } else {
            shapes.any(|s| s.intersects(bounding_box))
        }
    }

    // For adjusting movement
    pub fn get_block_collisions(
        &self,
        bounding_box: BoundingBox,
        entity: &dyn EntityBase,
    ) -> (Vec<BoundingBox>, Vec<(usize, BlockPos)>) {
        let mut collisions = Vec::new();

        let mut positions = Vec::new();

        let min = BlockPos::floored_v(bounding_box.min.add_raw(0.0, -0.50001, 0.0));
        let max = bounding_box.max_block_pos();
        let ignored = entity.ignored_block_collisions();

        for pos in self.loaded_blocks_between(min, max) {
            if ignored.is_some_and(|(below, slope)| pos == below || slope == Some(pos)) {
                continue;
            }
            let state = self.get_block_state(&pos);

            if state.is_air() {
                continue;
            }

            let block = Block::from_state_id(state.id);
            let mut collided = false;

            if block == &Block::MOVING_PISTON {
                // Added from the moving block below, its shape can leave the cell.
                continue;
            }
            if block == &Block::POWDER_SNOW {
                if let Some(shape) =
                    crate::block::blocks::powder_snow::collision_shape_for_entity(entity, &pos)
                {
                    let shape = shape.at_pos(pos);
                    if shape.intersects(&bounding_box) {
                        collided = true;
                        collisions.push(shape);
                    }
                }
            } else if block == &Block::LAVA || block == &Block::WATER {
                if let Some(shape) =
                    Self::liquid_collision_shape_for_entity(entity, self, &pos, state.id)
                {
                    let shape = shape.at_pos(pos);
                    if shape.intersects(&bounding_box) {
                        collided = true;
                        collisions.push(shape);
                    }
                }
            } else {
                for shape in state.get_block_collision_shapes_at(&pos) {
                    let shape = shape.at_pos(pos);
                    if shape.intersects(&bounding_box) {
                        collided = true;
                        collisions.push(shape);
                    }
                }
            }

            if collided {
                positions.push((collisions.len(), pos));
            }
        }

        // TODO: a saved moving block is indexed only once its chunk turns active and restores
        // it, so a loaded but inactive chunk gives no moving block collisions until then.
        for pos in self.moving_blocks.near(&bounding_box) {
            let mut collided = false;
            for shape in self.moving_piston_collision_shapes(&pos) {
                let shape = shape.at_pos(pos);
                if shape.intersects(&bounding_box) {
                    collided = true;
                    collisions.push(shape);
                }
            }
            if collided {
                positions.push((collisions.len(), pos));
            }
        }

        (collisions, positions)
    }

    /// The blocks of a box without those above, below or beside the world, and for a wide box
    /// without unloaded chunks: an entity can move so fast that nearly all of it is.
    fn loaded_blocks_between(
        &self,
        min: BlockPos,
        max: BlockPos,
    ) -> impl Iterator<Item = BlockPos> {
        const NARROW: i32 = 32;
        let (min, max) = (min.0, max.0);
        let min_y = min.y.max(self.get_bottom_y());
        let max_y = max.y.min(self.get_top_y());
        let min_x = min.x.max(-Self::MAX_HORIZONTAL);
        let max_x = max.x.min(Self::MAX_HORIZONTAL - 1);
        let min_z = min.z.max(-Self::MAX_HORIZONTAL);
        let max_z = max.z.min(Self::MAX_HORIZONTAL - 1);
        let is_wide = max_x - min_x >= NARROW || max_z - min_z >= NARROW;
        let narrow = (!is_wide)
            .then(|| BlockPos::iterate_block_pos(min_x, min_y, min_z, max_x, max_y, max_z));
        let wide = is_wide.then(|| {
            BlockPos::iterate_block_pos(
                pumpkin_util::math::get_section_cord(min_x),
                0,
                pumpkin_util::math::get_section_cord(min_z),
                pumpkin_util::math::get_section_cord(max_x),
                0,
                pumpkin_util::math::get_section_cord(max_z),
            )
            .filter(|chunk| {
                self.level
                    .is_chunk_loaded(&Vector2::new(chunk.0.x, chunk.0.z))
            })
            .flat_map(move |chunk| {
                let (x, z) = (chunk.0.x << 4, chunk.0.z << 4);
                BlockPos::iterate_block_pos(
                    min_x.max(x),
                    min_y,
                    min_z.max(z),
                    max_x.min(x + 15),
                    max_y,
                    max_z.min(z + 15),
                )
            })
        });
        narrow
            .into_iter()
            .flatten()
            .chain(wide.into_iter().flatten())
    }

    fn liquid_collision_shape_for_entity(
        entity: &dyn EntityBase,
        world: &Self,
        position: &BlockPos,
        state_id: BlockStateId,
    ) -> Option<BoundingBox> {
        if pumpkin_data::block_properties::WaterLikeProperties::from_state_id(state_id).level != 0 {
            return None;
        }
        let mob = entity.get_mob()?;
        let shape = mob.liquid_collision_shape()?;
        let fluid = pumpkin_data::fluid::Fluid::from_state_id(state_id)?;
        (entity.get_entity().is_above_shape(&shape, position)
            && mob.can_stand_on_fluid(fluid)
            && !world.get_fluid(&position.up()).matches_type(fluid))
        .then_some(shape)
    }

    /// Vanilla `findFreePosition`: the point in `allowed_centers` closest to `preferred_center`
    /// where a box of `size` touches no block inside the world border.
    pub fn find_free_position(
        &self,
        source: &dyn EntityBase,
        allowed_centers: &BoundingBox,
        preferred_center: Vector3<f64>,
        size: Vector3<f64>,
    ) -> Option<Vector3<f64>> {
        let (collisions, _) =
            self.get_block_collisions(allowed_centers.expand(size.x, size.y, size.z), source);
        let mut free_spots = vec![*allowed_centers];
        {
            let border = self
                .worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for shape in collisions {
                if !border.contains(shape.min.x, shape.min.z)
                    || !border.contains(shape.max.x - 1.0E-5, shape.max.z - 1.0E-5)
                {
                    continue;
                }
                let blocked = shape.expand(size.x / 2.0, size.y / 2.0, size.z / 2.0);
                free_spots = free_spots
                    .iter()
                    .flat_map(|spot| spot.subtract(&blocked))
                    .collect();
            }
        }
        free_spots
            .iter()
            .map(|spot| spot.closest_point_to(preferred_center))
            .min_by(|a, b| {
                (*a - preferred_center)
                    .length_squared()
                    .total_cmp(&(*b - preferred_center).length_squared())
            })
    }

    pub fn is_space_empty(&self, bounding_box: BoundingBox) -> bool {
        let min = bounding_box.min_block_pos();
        let max = bounding_box.max_block_pos();

        for pos in BlockPos::iterate(min, max) {
            let state = self.get_block_state(&pos);
            let collided = Self::check_collision(&bounding_box, pos, state, false, |_| ());

            if collided {
                return false;
            }
        }
        true
    }

    /// Vanilla `CollisionGetter.noBlockCollision` for `bounding_box`.
    pub fn no_block_collision(&self, bounding_box: BoundingBox) -> bool {
        // Vanilla scans one block past the box so shapes that overhang their block are found.
        let min = bounding_box
            .min_block_pos()
            .offset(Vector3::new(-1, -1, -1));
        let max = bounding_box.max_block_pos().offset(Vector3::new(1, 1, 1));
        BlockPos::iterate(min, max).all(|position| {
            self.get_block_state(&position)
                .get_block_collision_shapes_at(&position)
                .all(|shape| !shape.at_pos(position).intersects(&bounding_box))
        })
    }

    /// No other entity that blocks building overlaps `entity`, ignoring its own vehicle group.
    pub fn is_unobstructed(&self, entity: &Entity) -> bool {
        let bounds = entity.bounding_box.load();
        let root_vehicle = entity.root_vehicle_id();
        let unobstructed = |other: &dyn EntityBase| {
            let other = other.get_entity();
            !other.is_alive() || !other.blocks_building || other.root_vehicle_id() == root_vehicle
        };
        self.get_entities_at_box(&bounds)
            .iter()
            .all(|other| unobstructed(other.as_ref()))
            && self
                .get_players_at_box(&bounds)
                .iter()
                .all(|player| player.is_spectator() || unobstructed(player.as_ref()))
    }

    /// A living, non-spectator player is within `range` of `pos`; a negative range matches any.
    pub fn has_nearby_alive_player(&self, pos: Vector3<f64>, range: f64) -> bool {
        self.players.load().iter().any(|player| {
            !player.is_spectator()
                && player.get_entity().is_alive()
                && (range < 0.0
                    || player.get_entity().pos.load().squared_distance_to_vec(&pos) < range * range)
        })
    }

    pub(crate) fn loaded_and_entity_can_stand_on_face(
        &self,
        pos: &BlockPos,
        entity: &dyn EntityBase,
        face: BlockDirection,
    ) -> bool {
        let Some(state) = self.get_block_state_if_loaded(pos) else {
            return false;
        };
        if state.id.to_block() == &Block::POWDER_SNOW {
            crate::block::blocks::powder_snow::collision_shape_for_entity(entity, pos).is_some_and(
                |shape| BlockState::collision_shape_is_face_full(std::iter::once(shape), face),
            )
        } else {
            state.is_collision_face_full(face)
        }
    }

    pub fn no_collision(&self, source: &dyn EntityBase, bounding_box: BoundingBox) -> bool {
        self.is_space_empty(bounding_box)
            && self.no_entity_collision(Some(source), bounding_box)
            && self.no_border_collision(source, bounding_box)
    }

    pub fn no_entity_collision(
        &self,
        source: Option<&dyn EntityBase>,
        bounding_box: BoundingBox,
    ) -> bool {
        let average_size = ((bounding_box.max.x - bounding_box.min.x)
            + (bounding_box.max.y - bounding_box.min.y)
            + (bounding_box.max.z - bounding_box.min.z))
            / 3.0;
        if average_size < 1.0E-7 {
            return true;
        }

        let area = bounding_box.expand_all(1.0E-7);
        !self.get_all_at_box(&area).iter().any(|entity| {
            let other = entity.get_entity();
            !entity.is_spectator()
                && source.is_none_or(|source| other.entity_id != source.get_entity().entity_id)
                && entity.is_collidable(source)
                && source
                    .is_none_or(|source| !source.get_entity().is_passenger_of_same_vehicle(other))
        })
    }

    pub fn no_border_collision(&self, source: &dyn EntityBase, bounding_box: BoundingBox) -> bool {
        let border = self
            .worldborder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !border.is_inside_close_to_border(source.get_entity(), &bounding_box)
            || border.collision_shape_contains(&bounding_box)
    }

    /// Vanilla's `BlockView.getDismountHeight()`.
    /// Returns the Y surface height for dismounting at the given block position,
    /// or `f64::NEG_INFINITY` if no valid surface exists.
    pub fn get_dismount_height(&self, pos: &BlockPos) -> f64 {
        let state = self.get_block_state(pos);
        let max_y = state
            .get_block_collision_shapes_at(pos)
            .map(|s| s.max.y)
            .fold(f64::NEG_INFINITY, f64::max);
        if max_y != f64::NEG_INFINITY {
            return max_y;
        }
        // No collision at pos — check block below
        let below = BlockPos(Vector3::new(pos.0.x, pos.0.y - 1, pos.0.z));
        let below_state = self.get_block_state(&below);
        let below_max_y = below_state
            .get_block_collision_shapes_at(&below)
            .map(|s| s.max.y)
            .fold(f64::NEG_INFINITY, f64::max);
        if below_max_y >= 1.0 {
            below_max_y - 1.0
        } else {
            f64::NEG_INFINITY
        }
    }

    #[expect(clippy::too_many_arguments)]
    pub fn tick_spawning_chunk(
        self: &Arc<Self>,
        chunk_pos: Vector2<i32>,
        chunk: &Arc<ChunkData>,
        spawn_list: &Vec<&'static MobCategory>,
        spawnable: &SpawnableCategories,
        spawn_state: &Arc<SpawnState>,
        border: &Worldborder,
        thundering: bool,
    ) {
        if spawn_list.is_empty() || !border.contains_chunk(chunk_pos.x, chunk_pos.y) {
            return;
        }
        spawn_for_chunk(
            self,
            chunk_pos,
            chunk,
            spawn_state,
            spawn_list,
            spawnable.in_reach(chunk_pos),
            thundering,
        );
    }

    fn tick_chunk_weather(
        self: &Arc<Self>,
        chunk_pos: Vector2<i32>,
        random_tick_speed: i64,
        raining: bool,
        thundering: bool,
    ) {
        if !self.level.is_chunk_loaded(&chunk_pos) {
            return;
        }
        let mut rand_gen = rng();
        if raining && thundering && rand_gen.random_range(0..100_000) == 0 {
            self.tick_thunder(chunk_pos);
        }
        let samples = random_tick_speed.max(0);
        let min_x = chunk_pos.x << 4;
        let min_z = chunk_pos.y << 4;
        for _ in 0..samples {
            if rand_gen.random_range(0..48) == 0 {
                let rand_val = rand_gen.random::<i32>() >> 2;
                let random_pos =
                    BlockPos::new(min_x + (rand_val & 15), 0, min_z + ((rand_val >> 8) & 15));
                self.tick_precipitation(random_pos, raining);
            }
        }
    }

    pub fn tick_precipitation(self: &Arc<Self>, pos: BlockPos, raining: bool) {
        let top_pos = BlockPos::new(
            pos.0.x,
            self.get_heightmap_height(MotionBlocking, pos.0.x, pos.0.z) + 1,
            pos.0.z,
        );
        let below_pos = top_pos.down();
        let biome = self.get_biome(&top_pos);

        if self.should_freeze_at(biome, &below_pos) {
            crate::block::fluid::form_from_fluid(self, &below_pos, &Block::WATER, &Block::ICE);
        }

        if !raining {
            return;
        }

        let max_snow_height = self
            .level_info
            .load()
            .game_rules
            .max_snow_accumulation_height;
        if max_snow_height > 0 && self.should_snow_at(biome, &top_pos) {
            let (top_block, top_state_id) = self.get_block_and_state_id(&top_pos);
            let next_snow_state = if top_block == &Block::SNOW {
                let mut props =
                    pumpkin_data::block_properties::SnowLikeProperties::from_state_id(top_state_id);
                let cap = max_snow_height.min(8) as u8;
                (props.layers < cap).then(|| {
                    props.layers += 1;
                    props.to_state_id(&Block::SNOW)
                })
            } else {
                Some(Block::SNOW.default_state.id)
            };
            if let Some(new_state_id) = next_snow_state {
                let event = crate::plugin::api::events::block::block_form::BlockFormEvent::new(
                    self.clone(),
                    top_pos,
                    &Block::SNOW,
                    new_state_id,
                );
                if let Some(event) = self.fire_block_event(&top_pos, top_block, event) {
                    self.set_block_state_if(
                        &top_pos,
                        event.new_state_id,
                        BlockFlags::NOTIFY_ALL,
                        |id| id == top_state_id,
                    );
                }
            }
        }

        let below_biome = self.get_biome(&below_pos);
        if below_biome.weather.has_precipitation() {
            let is_rain = below_biome.weather.warm_enough_to_rain(
                below_pos.0.x,
                below_pos.0.y,
                below_pos.0.z,
                self.sea_level,
            );
            let (below_block, below_state_id) = self.get_block_and_state_id(&below_pos);
            if matches!(
                below_block.id,
                pumpkin_data::BlockId::CAULDRON
                    | pumpkin_data::BlockId::WATER_CAULDRON
                    | pumpkin_data::BlockId::POWDER_SNOW_CAULDRON
            ) {
                crate::block::blocks::cauldron::CauldronBlock::handle_precipitation(
                    self,
                    &below_pos,
                    below_block.id,
                    below_state_id,
                    is_rain,
                );
            }
        }
    }

    fn should_freeze_at(&self, biome: &pumpkin_data::biome::Biome, pos: &BlockPos) -> bool {
        if biome
            .weather
            .warm_enough_to_rain(pos.0.x, pos.0.y, pos.0.z, self.sea_level)
        {
            return false;
        }
        let max_y = self.dimension.min_y + self.dimension.height;
        if pos.0.y < self.dimension.min_y || pos.0.y >= max_y {
            return false;
        }
        if self.get_block_light_level(pos).unwrap_or(0) >= 10 {
            return false;
        }
        if self.get_block_state_id(pos) != Block::WATER.default_state.id {
            return false;
        }
        let is_water = |neighbor: BlockPos| {
            !self.level.is_chunk_loaded(&neighbor.chunk_position())
                || pumpkin_data::tag::Taggable::has_tag(
                    self.get_fluid(&neighbor),
                    &pumpkin_data::tag::Fluid::MINECRAFT_WATER,
                )
        };
        !(is_water(pos.west())
            && is_water(pos.east())
            && is_water(pos.north())
            && is_water(pos.south()))
    }

    fn should_snow_at(&self, biome: &pumpkin_data::biome::Biome, pos: &BlockPos) -> bool {
        if !biome.weather.has_precipitation()
            || biome
                .weather
                .warm_enough_to_rain(pos.0.x, pos.0.y, pos.0.z, self.sea_level)
        {
            return false;
        }
        let max_y = self.dimension.min_y + self.dimension.height;
        if pos.0.y < self.dimension.min_y || pos.0.y >= max_y {
            return false;
        }
        if self.get_block_light_level(pos).unwrap_or(0) >= 10 {
            return false;
        }
        let (block, state) = self.get_block_and_state(pos);
        (state.is_air() || block == &Block::SNOW)
            && crate::block::blocks::snow::can_place_at(self, pos)
    }

    fn tick_thunder(self: &Arc<Self>, chunk_pos: Vector2<i32>) {
        let rand_value = rng().random::<i32>() >> 2;
        let random_pos = BlockPos(Vector3::new(
            (chunk_pos.x << 4) + (rand_value & 15),
            (rand_value >> 16) & 15,
            (chunk_pos.y << 4) + ((rand_value >> 8) & 15),
        ));
        let pos = self.find_lightning_target_around(random_pos);
        if !self.is_raining_at(&pos) {
            return;
        }
        let difficulty = crate::entity::mob::equipment::RegionalDifficulty::at(self, pos.to_f64());
        let is_trap = self.level_info.load().game_rules.spawn_mobs
            && rng().random::<f64>() < f64::from(difficulty.effective_difficulty) * 0.01
            && !pumpkin_data::tag::Taggable::has_tag(
                self.get_block(&pos.down()),
                &pumpkin_data::tag::Block::MINECRAFT_LIGHTNING_RODS,
            );
        if is_trap {
            let horse = crate::entity::r#type::from_type(
                &EntityType::SKELETON_HORSE,
                Vector3::new(f64::from(pos.0.x), f64::from(pos.0.y), f64::from(pos.0.z)),
                self,
                uuid::Uuid::new_v4(),
            );
            if let Some(skeleton_horse) =
                horse
                    .cast_any()
                    .downcast_ref::<crate::entity::passive::skeleton_horse::SkeletonHorseEntity>()
            {
                skeleton_horse.set_trap(true);
                crate::entity::ageable::AgeableMob::set_age(skeleton_horse, 0);
            }
            self.spawn_entity_for(horse, CreatureSpawnReason::Lightning);
        }
        self.strike_lightning_by(
            pos.to_f64().add_raw(0.5, 0.0, 0.5),
            is_trap,
            LightningCause::Weather,
        );
    }

    fn find_lightning_target_around(&self, pos: BlockPos) -> BlockPos {
        let mut center = BlockPos(Vector3::new(
            pos.0.x,
            self.get_heightmap_height(MotionBlocking, pos.0.x, pos.0.z) + 1,
            pos.0.z,
        ));
        if let Some(rod) = self.find_lightning_rod(center) {
            return rod;
        }
        let max_y = self.dimension.min_y + self.dimension.height - 1;
        let search = BoundingBox::new(
            Vector3::new(
                f64::from(center.0.x),
                f64::from(center.0.y),
                f64::from(center.0.z),
            ),
            Vector3::new(
                f64::from(center.0.x + 1),
                f64::from(max_y + 2),
                f64::from(center.0.z + 1),
            ),
        )
        .expand(3.0, 3.0, 3.0);
        let mut targets: Vec<BlockPos> = self
            .get_entities_at_box(&search)
            .iter()
            .filter_map(|entity| entity.get_living_entity().map(|_| entity.get_entity()))
            .chain(
                self.get_players_at_box(&search)
                    .iter()
                    .map(|player| &player.living_entity.entity),
            )
            .filter(|entity| entity.is_alive() && self.can_see_sky(&entity.block_pos.load()))
            .map(|entity| entity.block_pos.load())
            .collect();
        if !targets.is_empty() {
            return targets.swap_remove(rng().random_range(0..targets.len()));
        }
        if center.0.y == self.dimension.min_y - 1 {
            center = center.up_height(2);
        }
        center
    }

    pub fn sections_to_village(&self, section: SectionPos) -> i32 {
        self.portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sections_to_village(section)
    }

    /// The village sections up to `distance` sections away from `section`.
    pub fn village_sections(&self, section: SectionPos, distance: i32) -> Vec<SectionPos> {
        self.portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .village_sections(section, distance)
    }

    pub fn is_close_to_village(&self, pos: &BlockPos, section_distance: i32) -> bool {
        section_distance <= PoiStorage::MAX_VILLAGE_DISTANCE
            && self.sections_to_village(SectionPos::of(pos)) <= section_distance
    }

    pub fn is_village(&self, pos: &BlockPos) -> bool {
        self.is_close_to_village(pos, 1)
    }

    fn find_lightning_rod(&self, center: BlockPos) -> Option<BlockPos> {
        let (rod, _) = self
            .portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .find_closest_where(center, LIGHTNING_ROD_SEARCH_RADIUS, |poi_type, rod_pos| {
                PoiType::from_name(poi_type) == Some(PoiType::LightningRod)
                    && rod_pos.squared_distance(&center)
                        <= LIGHTNING_ROD_SEARCH_RADIUS * LIGHTNING_ROD_SEARCH_RADIUS
                    && rod_pos.0.y
                        == self.get_heightmap_height(WorldSurface, rod_pos.0.x, rod_pos.0.z)
            })?;
        Some(rod.up())
    }

    pub fn get_world_age(&self) -> i64 {
        self.region_world_age()
            .unwrap_or_else(|| self.shared_world_age())
    }

    /// The age of the world as the root region counts it.
    pub(crate) fn shared_world_age(&self) -> i64 {
        self.level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .world_age
    }

    /// Vanilla `MinecraftServer.forceGameTimeSynchronization`.
    ///
    /// Sends every player the `getGameTime()` of this world with an empty clock map.
    /// Must run before [`crate::world::time::LevelTime::tick`]: the client
    /// already advanced to this number in `ClientLevel.tickTime()`. Sending the
    /// post-increment value, or a clock snapshot, makes `getGameTime()` hold
    /// for two client ticks, so `Entity.limitPistonMovement` does not reset
    /// `pistonDeltas` and clips the second honey/piston step at ±0.51.
    pub fn force_game_time_synchronization(&self) {
        let level_time = self
            .level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        level_time.send_game_time_sync(self);
    }

    pub fn get_time_of_day(&self) -> i64 {
        self.level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .time_of_day
    }

    pub fn set_time_of_day(&self, time: i64) {
        self.change_time(|_| time);
    }

    fn change_time(&self, change: impl FnOnce(i64) -> i64) -> i64 {
        let level_time = {
            let mut guard = self
                .level_time
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let time = change(guard.time_of_day);
            guard.set_time(time);
            guard.clone()
        };
        level_time.send_time(self);
        level_time.time_of_day
    }

    pub fn is_raining(&self) -> bool {
        self.weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .raining
    }

    pub fn is_raining_at(&self, pos: &BlockPos) -> bool {
        if !self.is_raining() {
            return false;
        }
        if self.get_heightmap_height(MotionBlocking, pos.0.x, pos.0.z) + 1 > pos.0.y {
            return false;
        }
        self.can_see_sky(pos)
            && self
                .get_biome(pos)
                .weather
                .is_rain_at(pos.0.x, pos.0.y, pos.0.z, self.sea_level)
    }

    pub fn has_precipitation_at(&self, pos: &BlockPos) -> bool {
        if !self.is_raining() {
            return false;
        }
        if self.get_heightmap_height(MotionBlocking, pos.0.x, pos.0.z) + 1 > pos.0.y {
            return false;
        }
        self.can_see_sky(pos) && self.get_biome(pos).weather.has_precipitation()
    }

    /// Block check matches vanilla `ServerGamePacketListenerImpl.noBlocksAround` (inflated by
    /// `0.0625`, expanded `0.55` downward). The entity scan below the subject's feet stands in
    /// for vanilla's server-side `verticalCollisionBelow` on collidable entities (boats, shulkers,
    /// happy ghasts).
    #[must_use]
    pub fn no_blocks_around(&self, subject: &dyn EntityBase, bb: BoundingBox) -> bool {
        let inflated = bb.expand_all(0.0625);
        let check_box = BoundingBox::new(
            Vector3::new(inflated.min.x, inflated.min.y - 0.55, inflated.min.z),
            inflated.max,
        );
        let min = BlockPos::floored_v(check_box.min);
        let max = BlockPos::floored_v(check_box.max);
        if !self.has_chunks_at(min.0.x, min.0.z, max.0.x, max.0.z) {
            return false;
        }
        for pos in BlockPos::iterate(min, max) {
            if !self.get_block_state(&pos).is_air() {
                return false;
            }
        }
        let support_top = bb.min.y + 0.0625;
        let support_box = BoundingBox::new(
            Vector3::new(bb.min.x, check_box.min.y, bb.min.z),
            Vector3::new(bb.max.x, support_top, bb.max.z),
        );
        let subject_id = subject.get_entity().entity_id;
        for other in self.entities.query(support_box) {
            if other.get_entity().entity_id != subject_id && other.is_collidable(Some(subject)) {
                let other_bb = other.get_entity().bounding_box.load();
                if other_bb.max.y <= support_top && other_bb.intersects(&support_box) {
                    return false;
                }
            }
        }
        true
    }

    pub fn set_raining(self: &Arc<Self>, raining: bool) {
        if let Some(server) = self.server.upgrade() {
            let mut event =
                crate::plugin::api::events::world::weather_change::WeatherChangeEvent::new(
                    self.clone(),
                    raining,
                    WeatherCause::Plugin,
                );
            event = server.plugin_manager.fire_blocking(&server, event);
            if event.cancelled {
                return;
            }
        }
        let mut weather = self
            .weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if weather.raining != raining {
            let thunder = weather.thundering;
            weather.set_weather_parameters(self, 0, 0, raining, thunder);
        }
    }

    pub fn is_thundering(&self) -> bool {
        self.weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .thundering
    }

    /// Counts the weather down and changes it when its time has come.
    fn advance_weather(self: &Arc<Self>) {
        let wanted = {
            let mut weather = self
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !self.can_have_weather() || !weather.should_advance_cycle(self) {
                return;
            }
            weather.advance_cycle()
        };
        self.change_thunder(wanted.1, WeatherCause::Natural);
        self.change_rain(wanted.0, WeatherCause::Natural);
    }

    /// Lets it rain or stops the rain. Returns `false` if a plugin is against it.
    pub fn change_rain(self: &Arc<Self>, raining: bool, cause: WeatherCause) -> bool {
        if self.is_raining() == raining {
            return true;
        }
        if let Some(server) = self.server.upgrade() {
            let event = crate::plugin::api::events::world::weather_change::WeatherChangeEvent::new(
                self.clone(),
                raining,
                cause,
            );
            if server
                .plugin_manager
                .fire_blocking(&server, event)
                .cancelled
            {
                return false;
            }
        }
        self.weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_raining(self, raining);
        true
    }

    /// Lets it thunder or stops that. Returns `false` if a plugin is against it.
    pub fn change_thunder(self: &Arc<Self>, thundering: bool, cause: WeatherCause) -> bool {
        if self.is_thundering() == thundering {
            return true;
        }
        if let Some(server) = self.server.upgrade() {
            let event = crate::plugin::api::events::world::weather_change::ThunderChangeEvent::new(
                self.clone(),
                thundering,
                cause,
            );
            if server
                .plugin_manager
                .fire_blocking(&server, event)
                .cancelled
            {
                return false;
            }
        }
        self.weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .thundering = thundering;
        true
    }

    /// Vanilla `MinecraftServer.setWeatherParameters`.
    pub fn set_weather(
        self: &Arc<Self>,
        clear_time: i32,
        weather_time: i32,
        raining: bool,
        thundering: bool,
        cause: WeatherCause,
    ) {
        let mut weather = self
            .weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        weather.clear_weather_time = clear_time;
        weather.rain_time = weather_time;
        weather.thunder_time = weather_time;
        drop(weather);
        self.change_rain(raining, cause);
        self.change_thunder(thundering, cause);
    }

    fn can_have_weather(&self) -> bool {
        self.dimension.has_skylight
            && !self.dimension.has_ceiling
            && self.dimension != Dimension::THE_END
    }

    /// Thunder only counts while it rains, in a dimension that has weather.
    pub fn is_thunderstorm(&self) -> bool {
        self.can_have_weather() && self.is_raining() && self.is_thundering()
    }

    pub fn set_thundering(self: &Arc<Self>, thundering: bool) {
        if let Some(server) = self.server.upgrade() {
            let mut event =
                crate::plugin::api::events::world::weather_change::ThunderChangeEvent::new(
                    self.clone(),
                    thundering,
                    WeatherCause::Plugin,
                );
            event = server.plugin_manager.fire_blocking(&server, event);
            if event.cancelled {
                return;
            }
        }
        let mut weather = self
            .weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if weather.thundering != thundering {
            let raining = weather.raining;
            weather.set_weather_parameters(self, 0, 0, raining, thundering);
        }
    }

    /// Returns the y to spawn at for the given column, keeping `spawn_y` in dimensions with a
    /// ceiling where the top block is the ceiling.
    fn spawn_y_at(&self, position: Vector2<i32>, spawn_y: i32) -> i32 {
        if self.dimension.has_ceiling {
            return spawn_y;
        }
        let top = self.get_top_block(position);
        if top > self.dimension.min_y {
            top + 1
        } else {
            spawn_y
        }
    }

    /// Gets the y position of the first non air block from the top down
    pub fn get_top_block(&self, position: Vector2<i32>) -> i32 {
        let chunk_pos = Vector2::new(position.x >> 4, position.y >> 4);
        let relative_x = (position.x & 15) as usize;
        let relative_z = (position.y & 15) as usize;

        self.level
            .read_chunk_sync(&chunk_pos, |chunk| {
                let height = chunk
                    .heightmap
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(
                        ChunkHeightmapType::WorldSurface,
                        position.x,
                        position.y,
                        self.dimension.min_y,
                    );

                if height >= self.dimension.min_y {
                    return height;
                }

                for y in (self.dimension.min_y..self.dimension.min_y + self.dimension.height).rev()
                {
                    if let Some(block_id) = chunk
                        .section
                        .get_block_absolute_y(relative_x, y, relative_z)
                        && !is_air(block_id)
                    {
                        return y;
                    }
                }
                self.dimension.min_y
            })
            .unwrap_or(self.dimension.min_y)
    }

    pub fn get_heightmap_height(&self, height_map: ChunkHeightmapType, x: i32, z: i32) -> i32 {
        let chunk_pos = Vector2::new(x >> 4, z >> 4);
        self.level
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .heightmap
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(height_map, x, z, self.min_y)
            })
            .unwrap_or(self.min_y)
    }

    #[allow(clippy::too_many_lines)]
    pub async fn spawn_bedrock_player(
        &self,
        base_config: &BasicConfiguration,
        player: Arc<Player>,
        server: &Arc<Server>,
    ) {
        static CREATIVE_CONTENT: std::sync::OnceLock<(
            Vec<CreativeGroupInfoPayload>,
            Vec<CreativeItemEntryPayload>,
        )> = std::sync::OnceLock::new();
        static DATA_DRIVEN_BLOCKS: std::sync::OnceLock<Vec<BlockProperty>> =
            std::sync::OnceLock::new();

        let level_info = self.folder_info.load();
        let (rain_level, lightning_level) = {
            let weather = self
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (weather.rain_level, weather.thunder_level)
        };
        let runtime_id = player.entity_id() as u64;
        let (position, yaw, pitch) = if player.keeps_place() {
            let position = player.position();
            let yaw = player.get_entity().yaw.load(); //info.spawn_angle;
            let pitch = player.get_entity().pitch.load();

            (position, yaw, pitch)
        } else {
            let spawn_position = Vector2::new(level_info.spawn_x, level_info.spawn_z);
            let chunk_pos = Vector2::new(level_info.spawn_x >> 4, level_info.spawn_z >> 4);
            self.level.get_or_fetch_chunk(chunk_pos, |_| ()).await;
            let pos_y = self.spawn_y_at(spawn_position, level_info.spawn_y);

            let position = Vector3::new(
                f64::from(level_info.spawn_x) + 0.5,
                f64::from(pos_y),
                f64::from(level_info.spawn_z) + 0.5,
            );
            (position, level_info.spawn_yaw, level_info.spawn_pitch)
        };

        // Keep the server-side transform aligned with the StartGame position. In
        // particular, this ensures an early disconnect persists the real spawn.
        player.living_entity.entity.set_pos(position);
        player.living_entity.entity.set_rotation(yaw, pitch);
        player.living_entity.entity.last_pos.store(position);

        // Todo make the data less spread
        let level_settings = LevelSettings {
            seed: self.level.seed.0,
            spawn_biome_type: 0,
            custom_biome_name: String::new(),
            dimension: VarInt(bedrock_dimension_id(&self.dimension)),
            generator_type: VarInt(1),
            world_gamemode: server
                .defaultgamemode
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .gamemode
                .into(),
            hardcore: base_config.hardcore,
            difficulty: VarInt(self.level_info.load().difficulty as i32),
            spawn_position: BlockPos::new(
                level_info.spawn_x,
                level_info.spawn_y,
                level_info.spawn_z,
            ),
            has_achievements_disabled: false,
            editor_world_type: VarInt(0),
            is_created_in_editor: false,
            is_exported_from_editor: false,
            editor_level_migration_version: 0,
            day_cycle_stop_time: VarInt(-1),
            education_edition_offer: VarUInt(0),
            has_education_features_enabled: false,
            education_product_id: String::new(),
            rain_level,
            lightning_level,
            has_confirmed_platform_locked_content: false,
            was_multiplayer_intended: true,
            was_lan_broadcasting_intended: true,
            xbox_live_broadcast_setting: GamePublishSetting::Public,
            platform_broadcast_setting: GamePublishSetting::Public,
            commands_enabled: level_info.allow_commands,
            is_texture_packs_required: false,
            rule_data: Vec::new(),
            experiments: Experiments {
                toggles: Vec::new(),
                experiments_ever_toggled: false,
            },
            bonus_chest: false,
            has_start_with_map_enabled: false,
            // TODO Bedrock permission level are different
            permission_level: 2,
            server_simulation_distance: server
                .advanced_config
                .networking
                .bedrock
                .simulation_distance
                .get()
                .into(),
            has_locked_behavior_pack: false,
            has_locked_resource_pack: false,
            is_from_locked_world_template: false,
            is_using_msa_gamertags_only: false,
            is_from_world_template: false,
            is_world_template_option_locked: false,
            is_only_spawning_v1_villagers: false,
            is_disabling_personas: false,
            is_disabling_custom_skins: false,
            emote_chat_muted: false,
            game_version: CURRENT_BEDROCK_MC_VERSION.into(),
            limited_world_width: 0,
            limited_world_height: 0,
            new_nether: true,
            edu_shared_uri_button_name: String::new(),
            edu_shared_uri_link_uri: String::new(),
            override_force_experimental_gameplay_has_value: false,
            chat_restriction_level: 0,
            disable_player_interactions: false,
            server_editor_connection_policy: VarInt(0),
            allow_anonymous_block_drops_in_editor_worlds: false,
        };
        drop(level_info);

        let Some(client) = player.client.bedrock() else {
            return;
        };

        let start_game = CStartGame {
            entity_id: VarLong(runtime_id as _),
            runtime_entity_id: VarULong(runtime_id),
            player_gamemode: player.gamemode.load().into(),
            // Bedrock represents the local player at eye height; Pumpkin stores feet position.
            position: Vector3::new(
                position.x as f32,
                position.y as f32 + player.get_entity().entity_type.eye_height,
                position.z as f32,
            ),
            pitch,
            yaw,
            level_settings,
            level_id: String::new(),
            level_name: "Phynix world".to_string(),
            premium_world_template_id: String::new(),
            is_trial: false,
            // Vanilla rewind window so a tick-tagged `SetActorMotion` can replay a jump
            rewind_history_size: VarInt(40),
            server_authoritative_block_breaking: true,
            current_level_time: self.get_world_age() as _,
            enchantment_seed: VarInt(0),
            block_properties: DATA_DRIVEN_BLOCKS
                .get_or_init(|| {
                    let data = include_bytes!("../../../../assets/bedrock/data_driven_blocks.nbt");
                    let mut blocks: Vec<_> = read_gzip_compound_tag(std::io::Cursor::new(data))
                        .into_iter()
                        .flatten()
                        .filter_map(|(name, tag)| match tag {
                            NbtTag::Compound(properties) => {
                                Some(BlockProperty::new(name, properties))
                            }
                            _ => None,
                        })
                        .collect();
                    blocks.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                    blocks
                })
                .clone(),
            // TODO Make this unique
            multiplayer_correlation_id: Uuid::default().to_string(),
            enable_itemstack_net_manager: true,
            server_version: "Phynix".to_string(),
            compound_id: 10,
            compound_len: VarUInt(0),
            compound_end: 0,
            block_registry_checksum: 0,
            world_template_id: Uuid::nil(),
            enable_clientside_generation: false,
            blocknetwork_ids_are_hashed: true,
            server_auth_sounds: true,
            server_join_information: None,
            telemetry: ServerTelemetryData {
                server_id: String::new(),
                scenario_id: String::new(),
                world_id: String::new(),
                owner_id: String::new(),
            },
        };
        client.send_packet(&CJigsawStructureData).await;
        client.send_packet(&CVoxelShapes).await;
        if let Ok(data) = client.serialize_packet(&start_game) {
            client.send_game_packet(data).await;
        }

        if let Ok(data) = client.serialize_packet(&CCreakingPropertySchema) {
            client.send_game_packet(data).await;
        }

        if let Ok(data) = client.serialize_packet(&CBiomeDefinitionList) {
            client.send_game_packet(data).await;
        }

        let item_registry = CItemRegistry {
            items: BedrockItem::ALL_BEDROCK_ITEMS
                .iter()
                .map(|b| ItemData {
                    item_name: b.registry_key.into(),
                    item_id: b.id,
                    is_component_based: b.component_based,
                    item_version: VarInt::from(match b.version {
                        BedrockItemVersion::Legacy => 0,
                        BedrockItemVersion::DataDriven => 1,
                        BedrockItemVersion::None => 2,
                    }),
                    component_data: b.definition_components.into(),
                })
                .collect::<Vec<_>>(),
        };
        if let Ok(data) = client.serialize_packet(&item_registry) {
            client.send_game_packet(data).await;
        }

        let (groups, entries) = CREATIVE_CONTENT.get_or_init(|| {
            let groups = pumpkin_data::bedrock_creative::CREATIVE_GROUPS
                .iter()
                .map(|g| {
                    let creative_category = match g.category {
                        1 => CreativeCategory::Construction,
                        2 => CreativeCategory::Nature,
                        3 => CreativeCategory::Equipment,
                        4 => CreativeCategory::Items,
                        5 => CreativeCategory::ItemCommandOnly,
                        _ => CreativeCategory::Undefined,
                    };
                    let icon_item = if g.icon_item_id != 0 {
                        NetworkItemDescriptor {
                            id: VarInt::from(g.icon_item_id),
                            stack_size: 1,
                            aux_value: VarUInt(g.icon_item_aux_value),
                            block_runtime_id: VarInt(0),
                            nbt_data: pumpkin_nbt::Nbt::default(),
                            place_on_blocks: Vec::new(),
                            destroy_blocks: Vec::new(),
                            shield_blocking_tick: 0,
                        }
                    } else {
                        NetworkItemDescriptor::default()
                    };

                    CreativeGroupInfoPayload {
                        creative_category,
                        name: g.name.to_string(),
                        group_icon_item: icon_item,
                    }
                })
                .collect::<Vec<_>>();

            let entries = pumpkin_data::bedrock_creative::CREATIVE_ENTRIES
                .iter()
                .enumerate()
                .map(|(i, e)| CreativeItemEntryPayload {
                    id: VarUInt((i + 1) as u32),
                    item: NetworkItemDescriptor {
                        id: VarInt::from(e.item_id),
                        stack_size: 1,
                        aux_value: VarUInt(e.item_aux_value),
                        block_runtime_id: VarInt(0),
                        nbt_data: pumpkin_nbt::Nbt::default(),
                        place_on_blocks: Vec::new(),
                        destroy_blocks: Vec::new(),
                        shield_blocking_tick: 0,
                    },
                    group_index: VarUInt(e.group_index),
                })
                .collect::<Vec<_>>();

            (groups, entries)
        });
        let creative_content = CCreativeContent { groups, entries };
        if let Ok(data) = client.serialize_packet(&creative_content) {
            client.send_game_packet(data).await;
        }

        let crafting_data = pumpkin_protocol::bedrock::client::CCraftingData {
            recipes: crate::net::bedrock::recipe::crafting_data(&server.recipe_manager),
            clean_recipes: true,
        };
        if let Ok(data) = client.serialize_packet(&crafting_data) {
            client.send_game_packet(data).await;
        }

        player.on_screen_handler_opened(&player.player_screen_handler);

        {
            let mut abilities = player
                .abilities
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            abilities.set_for_gamemode(player.gamemode.load());
        };

        let entity = &player.get_entity();
        let metadata = entity.bedrock_metadata();

        let actor_data = CSetActorData {
            target_runtime_id: VarULong(runtime_id),
            actor_data: metadata,
            synced_properties: PropertySyncData {
                int_entries_list: HashMap::new(),
                float_entries_list: HashMap::new(),
            },
            tick: VarULong(0),
        };
        if let Ok(data) = client.serialize_packet(&actor_data) {
            client.send_game_packet(data).await;
        }
        player.send_abilities_update();

        {
            let command_dispatcher = server.command_dispatcher.load();
            client_suggestions::send_commands(&player, server, &command_dispatcher);
        };

        client
            .enqueue_client_packet(&CUpdateAttributes {
                target_runtime_id: VarULong(runtime_id),
                attribute_list: vec![
                    AttributeData {
                        min_value: 0.0,
                        max_value: 3.402_823_5E38,
                        current_value: 0.1,
                        default_min_value: 0.0,
                        default_max_value: 3.402_823_5E38,
                        default_value: 0.1,
                        name: "minecraft:movement".to_string(),
                        modifiers: Vec::new(),
                    },
                    AttributeData {
                        min_value: 0.0,
                        max_value: 3.402_823_5E38,
                        current_value: 0.02,
                        default_min_value: 0.0,
                        default_max_value: 3.402_823_5E38,
                        default_value: 0.02,
                        name: "minecraft:underwater_movement".to_string(),
                        modifiers: Vec::new(),
                    },
                    AttributeData {
                        min_value: 0.0,
                        max_value: 1.0,
                        current_value: 0.08,
                        default_min_value: 0.0,
                        default_max_value: 1.0,
                        default_value: 0.08,
                        name: "minecraft:gravity".to_string(),
                        modifiers: Vec::new(),
                    },
                    AttributeData {
                        min_value: 0.0,
                        max_value: 400.0,
                        current_value: 400.0,
                        default_min_value: 0.0,
                        default_max_value: 400.0,
                        default_value: 400.0,
                        name: "minecraft:air".to_string(),
                        modifiers: Vec::new(),
                    },
                    AttributeData {
                        min_value: 0.0,
                        max_value: 20.0,
                        current_value: player.living_entity.health.load(),
                        default_min_value: 0.0,
                        default_max_value: 20.0,
                        default_value: 20.0,
                        name: "minecraft:health".to_string(),
                        modifiers: Vec::new(),
                    },
                    AttributeData {
                        min_value: 0.0,
                        max_value: 20.0,
                        current_value: player.hunger_manager.level.load().into(),
                        default_min_value: 0.0,
                        default_max_value: 20.0,
                        default_value: 20.0,
                        name: "minecraft:player.hunger".to_string(),
                        modifiers: Vec::new(),
                    },
                ],
                tick: VarULong(0),
            })
            .await;

        let gameprofile = &player.gameprofile;
        self.broadcast_new_player(&player, Some(gameprofile.id));

        // Vanilla `level.addNewPlayer`: in-range viewers get the spawn from the tracker.
        self.entity_tracker
            .add_entity(&(player.clone() as Arc<dyn EntityBase>), self);

        self.send_player_equipment(&player);
        player
            .living_entity
            .send_current_equipment_attribute_modifiers();

        // Broadcast metadata to Java players so they can correctly interact with the new player
        let skin_parts = player.config.load().skin_parts;

        self.broadcast_skin_parts(
            &[gameprofile.id],
            runtime_id as i32,
            skin_parts,
            &actor_data,
        );

        let players = server.player_list();
        for existing in players.iter().filter(|p| {
            p.gameprofile.id != gameprofile.id && p.tab_list_listed.load(Ordering::Relaxed)
        }) {
            Self::enqueue_bedrock_player_list_entry(
                server,
                client,
                existing,
                &existing.bedrock_player_list(),
            );
        }
        // Actors come from the tracker, in range only.
        self.pair_new_player_with_tracked_entities(&player);
        player.has_played_before.store(true, Ordering::Relaxed);

        self.announce_player_join(&player, server).await;
    }

    /// Fires the join event after a player has entered this world.
    pub async fn announce_player_join(&self, player: &Arc<Player>, server: &Arc<Server>) {
        // The connection may have ended while the player was being spawned.
        if server
            .get_player_by_uuid(player.gameprofile.id)
            .is_none_or(|online| !Arc::ptr_eq(&online, player))
        {
            return;
        }
        let msg_comp = TextComponent::translate_cross(
            translation::java::MULTIPLAYER_PLAYER_JOINED,
            translation::bedrock::MULTIPLAYER_PLAYER_JOINED,
            [TextComponent::text(player.gameprofile.name.clone())],
        )
        .color_named(NamedColor::Yellow);

        let mut event = PlayerJoinEvent::new(player.clone(), msg_comp.clone());
        event = server.plugin_manager.fire(server, event).await;

        // A plugin may have kicked the player.
        if !event.cancelled
            && !player.client.closed()
            && event.join_message != TextComponent::empty()
        {
            Self::announce(&event.join_message, &msg_comp, server.player_list().iter());
            info!("{}", event.join_message.to_pretty_console());
        }
        server.notify_update_if_op(player);
    }

    #[expect(clippy::too_many_lines)]
    pub async fn spawn_java_player(
        &self,
        base_config: &BasicConfiguration,
        player: &Arc<Player>,
        server: &Arc<Server>,
    ) {
        let dimensions: Vec<ResourceLocation> = server
            .dimensions
            .iter()
            .map(|d| ResourceLocation::from(d.minecraft_name))
            .collect();

        // This code follows the vanilla packet order
        let entity_id = player.entity_id();
        let gamemode = player.gamemode.load();
        debug!(
            "spawning player {}, entity id {}",
            player.gameprofile.name, entity_id
        );

        let Some(client) = player.client.java() else {
            return;
        };
        // A world change that begins now has to find the player in their place. Nothing in here
        // waits for the client: the time limit for its answers only begins afterwards.
        let moving = player.moving.lock().await;
        let placed = player.while_placed();
        let last_death_location = player
            .last_death_location
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        // The settings can change at any time, `chunker::follow_settings` tells the client then.
        let distances = (self.view_distances().0, self.simulation_distance());
        player.known_distances.store(Some(distances));
        let rules = self.level_info.load().game_rules.clone();
        // Send the login packet for our new player
        client
            .enqueue_client_packet(&CLogin::new(
                entity_id,
                base_config.hardcore,
                &dimensions,
                server.max_players().try_into().unwrap_or(u16::MAX.into()),
                distances.0.get().into(),
                distances.1.get().into(),
                rules.reduced_debug_info,
                !rules.immediate_respawn,
                rules.limited_crafting,
                PlayerSpawnData::new(
                    self.dimension.clone(),
                    biome::hash_seed(self.level.seed.0), // seed
                    gamemode as u8,
                    player
                        .previous_gamemode
                        .load()
                        .map_or(-1, |gamemode| gamemode as i8),
                    false,
                    self.is_flat(),
                    last_death_location,
                    VarInt(player.get_entity().portal_cooldown.load(Ordering::Relaxed) as i32),
                    self.sea_level.into(),
                ),
                server.advanced_config.networking.java.online_mode,
                // This should stay true even when reports are disabled.
                // It prevents the annoying popup when joining the server.
                true,
            ))
            .await;

        // tab list before `level.addNewPlayer`.
        // Java drops a player spawn whose info entry is missing and never retries,
        // so this must precede entity tracking and the first chunks.
        self.broadcast_new_player(player, None);

        let mut players = server.player_list();
        players.retain(|p| p.gameprofile.id != player.gameprofile.id);
        Self::enqueue_java_player_list_snapshot(
            server,
            client,
            &players,
            base_config.allow_chat_reports,
        );

        // Send the current ticking state to the new player so they are in sync.
        server.tick_rate_manager.update_joining_player(player).await;

        // Permissions
        player.send_permission_lvl_update();

        // Difficulty of the world
        player.send_difficulty_update();
        {
            let command_dispatcher = server.command_dispatcher.load();

            client_suggestions::send_commands(player, server, &command_dispatcher);
        };
        if client.version.load() < JavaMinecraftVersion::V_1_20_2
            && client.version.load() >= JavaMinecraftVersion::V_1_13
        {
            let version = client.version.load();
            let mut tags = Vec::new();
            for &key in pumpkin_data::tag::RegistryKey::NETWORK_KEYS {
                if pumpkin_data::tag::get_registry_key_tags(version, key)
                    .is_some_and(|map| !map.is_empty())
                {
                    tags.push(key);
                }
            }
            let packet = pumpkin_protocol::java::client::play::CUpdateTagsPlay::new(&tags);
            client.enqueue_client_packet(&packet).await;
        }

        let (position, yaw, pitch) = if player.keeps_place() {
            let position = player.position();
            let yaw = player.get_entity().yaw.load(); //info.spawn_angle;
            let pitch = player.get_entity().pitch.load();

            (position, yaw, pitch)
        } else {
            let info = &self.folder_info.load();
            let spawn_position = Vector2::new(info.spawn_x, info.spawn_z);
            let chunk_pos = Vector2::new(info.spawn_x >> 4, info.spawn_z >> 4);
            self.level.get_or_fetch_chunk(chunk_pos, |_| ()).await;
            let pos_y = self.spawn_y_at(spawn_position, info.spawn_y);

            let position = Vector3::new(
                f64::from(info.spawn_x) + 0.5,
                f64::from(pos_y),
                f64::from(info.spawn_z) + 0.5,
            );
            (position, info.spawn_yaw, info.spawn_pitch)
        };

        // Load chunks around the real spawn position before teleporting the client there.
        player.living_entity.entity.set_pos(position);
        player.living_entity.entity.set_rotation(yaw, pitch);
        player.living_entity.entity.last_pos.store(position);
        chunker::update_position(player);
        if !self.send_center_chunk(player).await {
            return;
        }

        debug!("Sending player teleport to {}", player.gameprofile.name);
        player.request_teleport_to(position, Some(yaw), Some(pitch), TeleportCause::Spawn);

        // Vanilla pairs after the teleport; range, watched section and chunk readiness need the spawn position.
        self.pair_new_player_with_tracked_entities(player);

        // Vanilla `level.addNewPlayer`: in-range viewers get the spawn from the tracker.
        self.entity_tracker
            .add_entity(&(player.clone() as Arc<dyn EntityBase>), self);

        // Broadcast metadata to Java players so they can correctly interact with the new player
        let skin_parts = player.config.load().skin_parts;

        self.broadcast_skin_parts(
            &[player.gameprofile.id],
            entity_id,
            skin_parts,
            &CSetActorData {
                target_runtime_id: VarULong(entity_id as u64),
                actor_data: player.get_entity().bedrock_metadata(),
                synced_properties: PropertySyncData {
                    int_entries_list: HashMap::new(),
                    float_entries_list: HashMap::new(),
                },
                tick: VarULong(0),
            },
        );

        // Sync existing players' world-local entity data.
        let id = player.gameprofile.id;
        for existing_player in self
            .players
            .load()
            .iter()
            .filter(|c| c.gameprofile.id != id)
        {
            let config = existing_player.config.load();
            let mut buf = Vec::new();
            {
                let meta = Metadata::new(
                    pumpkin_data::tracked_data::player::PLAYER_MODE_CUSTOMISATION,
                    config.skin_parts,
                );
                let _ = meta.write(&mut buf, &CURRENT_MC_VERSION);
            };
            {
                let meta = Metadata::new(
                    pumpkin_data::tracked_data::player::PLAYER_MODE_CUSTOMIZATION_ID,
                    config.skin_parts,
                );
                let _ = meta.write(&mut buf, &CURRENT_MC_VERSION);
            };
            drop(config);
            // END
            buf.put_u8(255);
            client
                .enqueue_client_packet(&CSetEntityMetadata::new(
                    existing_player.get_entity().entity_id.into(),
                    buf.into(),
                ))
                .await;

            {
                let held_item = existing_player.inventory.held_item();
                let equipment_list = {
                    let mut equipment_list =
                        vec![(EquipmentSlot::MAIN_HAND.discriminant(), held_item.clone())];

                    let equipment_guard = existing_player
                        .inventory
                        .entity_equipment
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    for (slot, item_stack) in &equipment_guard.equipment {
                        equipment_list.push((slot.discriminant(), item_stack.clone()));
                    }
                    equipment_list
                };

                let equipment: Vec<(i8, ItemStackSerializer)> = equipment_list
                    .iter()
                    .map(|(slot, stack)| (*slot, ItemStackSerializer::from(stack.clone())))
                    .collect();

                let je_packet = CSetEquipment::new(existing_player.entity_id().into(), equipment);

                let be_mob_equipment = pumpkin_protocol::bedrock::client::CMobEquipment {
                    target_runtime_id: (existing_player.entity_id() as u64).into(),
                    item: (&held_item).into(),
                    slot: 0,
                    selected_slot: 0,
                    container_id: 0,
                };

                player
                    .client
                    .enqueue_packet_editioned(&je_packet, &be_mob_equipment)
                    .await;
            }
        }
        player.send_client_information();

        player.send_abilities_update();

        // Sync selected slot
        player.enqueue_set_held_item_packet(&CSetSelectedSlot::new(
            player.get_inventory().get_selected_slot() as i8,
        ));

        if client.version.load() >= JavaMinecraftVersion::V_1_20_2 {
            // Start waiting for level chunks. Sets the "Loading Terrain" screen (Added in 1.20.2)
            debug!("Sending waiting chunks to {}", player.gameprofile.name);
            client
                .enqueue_client_packet(&CGameEvent::new(GameEvent::StartWaitingChunks, 0.0))
                .await;
        }

        self.worldborder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .init_client(client);

        // Sends initial time
        player.send_time(self);

        // Sends initial scoreboard state
        server.initialize_scoreboard(player);

        let (spawn_block_pos, yaw, pitch, spawn_dimension) = {
            let level_info_lock = self.folder_info.load();
            (
                BlockPos::new(
                    level_info_lock.spawn_x,
                    level_info_lock.spawn_y,
                    level_info_lock.spawn_z,
                ),
                level_info_lock.spawn_yaw,
                level_info_lock.spawn_pitch,
                level_info_lock.spawn_dimension.clone(),
            )
        };

        client
            .enqueue_client_packet(&CPlayerSpawnPosition::new(
                spawn_block_pos,
                yaw,
                pitch,
                spawn_dimension,
            ))
            .await;

        // A new client has no rain.
        if self.is_raining() {
            self.send_weather(player);
        }

        let player_bossbars = server
            .bossbars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_player_bars(&player.gameprofile.id)
            .map(|bars| bars.into_iter().cloned().collect::<Vec<_>>());
        if let Some(bossbars) = player_bossbars {
            for bossbar in &bossbars {
                player.send_bossbar(bossbar);
            }
        }

        player.has_played_before.store(true, Ordering::Relaxed);
        player.on_screen_handler_opened(&player.player_screen_handler);

        player.send_active_effects();
        player.breath_manager.send_air_supply(player);
        self.send_player_equipment(player);
        player
            .living_entity
            .send_current_equipment_attribute_modifiers();

        if let crate::net::ClientPlatform::Java(java_client) = player.client.as_ref()
            && server.advanced_config.recipe.send_recipes
            && java_client.version.load() >= JavaMinecraftVersion::V_1_21_2
        {
            let settings_packet = CRecipeBookSettings::default_closed();
            if let Ok(data) = java_client.serialize_packet(&settings_packet) {
                java_client.enqueue_packet(data).await;
            }
            let dynamic_recipes = server.recipe_manager.get_dynamic_recipes();
            let add_packet = CRecipeBookAdd::new(true, &dynamic_recipes);
            if let Ok(data) = java_client.serialize_packet(&add_packet) {
                java_client.enqueue_packet(data).await;
            }
        }
        // Listeners of the join may teleport the player.
        drop(placed);
        drop(moving);
        self.announce_player_join(player, server).await;
    }

    fn send_player_equipment(&self, from: &Player) {
        let held_item = from.inventory.held_item();
        let mut equipment_list = vec![(EquipmentSlot::MAIN_HAND.discriminant(), held_item.clone())];

        let equipment_guard = from
            .inventory
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (slot, item_stack) in &equipment_guard.equipment {
            equipment_list.push((slot.discriminant(), item_stack.clone()));
        }
        drop(equipment_guard);

        let equipment: Vec<(i8, ItemStackSerializer)> = equipment_list
            .iter()
            .map(|(slot, stack)| (*slot, ItemStackSerializer::from(stack.clone())))
            .collect();
        let je_packet = CSetEquipment::new(from.entity_id().into(), equipment);

        let be_mob_equipment = pumpkin_protocol::bedrock::client::CMobEquipment {
            target_runtime_id: (from.entity_id() as u64).into(),
            item: (&held_item).into(),
            slot: 0,
            selected_slot: 0,
            container_id: 0,
        };
        let be_offhand_equipment = pumpkin_protocol::bedrock::client::CMobEquipment {
            target_runtime_id: (from.entity_id() as u64).into(),
            item: (&from.inventory.get_slot(
                pumpkin_inventory::player::player_inventory::PlayerInventory::OFF_HAND_SLOT,
            ))
                .into(),
            slot: 0,
            selected_slot: 0,
            container_id: 119,
        };
        let be_armor_equipment = from.living_entity.bedrock_armor_packet(&[]);

        self.send_to_tracking_players_editioned(from.get_entity(), &je_packet, &be_mob_equipment);
        self.send_to_tracking_players_bedrock(from.get_entity(), &be_offhand_equipment);
        self.send_to_tracking_players_bedrock(from.get_entity(), &be_armor_equipment);
    }

    fn send_weather(&self, player: &Player) {
        let (raining, rain_level, thunder_level) = if self.can_have_weather() {
            let weather = self
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (weather.raining, weather.rain_level, weather.thunder_level)
        } else {
            (false, 0.0, 0.0)
        };
        let change = if raining {
            GameEvent::BeginRaining
        } else {
            GameEvent::EndRaining
        };
        // The client sets a level of its own for the first one, so the levels come after it.
        player.try_send_client_packet(&CGameEvent::new(change, 0.0));
        player.try_send_client_packet(&CGameEvent::new(GameEvent::RainLevelChange, rain_level));
        player.try_send_client_packet(&CGameEvent::new(
            GameEvent::ThunderLevelChange,
            thunder_level,
        ));
    }

    /// Tells the client one of the game rules that it follows itself.
    fn send_client_rule(&self, player: &Player, rule: &GameRule) {
        let rules = &self.level_info.load().game_rules;
        let (event, on) = match rule {
            GameRule::ReducedDebugInfo => {
                player.send_own_status(if rules.reduced_debug_info {
                    EntityStatus::ReducedDebugInfo
                } else {
                    EntityStatus::FullDebugInfo
                });
                return;
            }
            GameRule::ImmediateRespawn => {
                (GameEvent::EnabledRespawnScreen, rules.immediate_respawn)
            }
            GameRule::LimitedCrafting => (GameEvent::LimitedCrafting, rules.limited_crafting),
            _ => return,
        };
        player.try_send_client_packet(&CGameEvent::new(event, f32::from(u8::from(on))));
    }

    /// Everything about a world that a client doesn't take along from another one.
    pub fn send_world_info(&self, player: &Arc<Player>) {
        if let ClientPlatform::Java(client) = player.client.as_ref() {
            self.worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .init_client(client);
        }

        // TODO: World spawn (compass stuff)

        player.send_time(self);
        self.send_weather(player);
        for rule in [
            GameRule::ReducedDebugInfo,
            GameRule::ImmediateRespawn,
            GameRule::LimitedCrafting,
        ] {
            self.send_client_rule(player, &rule);
        }

        if let ClientPlatform::Java(client) = player.client.as_ref()
            && client.version.load() >= JavaMinecraftVersion::V_1_20_2
        {
            player.try_send_client_packet(&CGameEvent::new(GameEvent::StartWaitingChunks, 0.0));
        }

        player.send_client_information();
        // The client just re-created the player entity (respawn or dimension change), so
        // it dropped its entity data; push it again or things like the second skin layer
        // stay hidden until the next change.
        player.get_entity().refresh_synced_data();

        chunker::update_position(player);
        player.send_health();
    }

    pub fn explode(
        self: &Arc<Self>,
        position: Vector3<f64>,
        power: f32,
        interaction: ExplosionInteraction,
    ) {
        let explosion = Explosion::new(power, position, self.get_block_interaction(interaction));
        self.run_explosion(&explosion);
    }

    /// Explodes at `position` with `source` as the entity that exploded, see
    /// [`Entity::may_explode`] for the power and the fire.
    pub fn explode_from(
        self: &Arc<Self>,
        source: &dyn EntityBase,
        position: Vector3<f64>,
        (power, fire): (f32, bool),
        interaction: ExplosionInteraction,
    ) {
        let explosion = Explosion::new(power, position, self.get_block_interaction(interaction))
            .with_source(source)
            .with_fire(fire);
        self.run_explosion(&explosion);
    }

    pub fn explode_with_calculator(
        self: &Arc<Self>,
        position: Vector3<f64>,
        power: f32,
        interaction: ExplosionInteraction,
        damage_calculator: Option<Arc<dyn ExplosionDamageCalculator>>,
    ) {
        let mut explosion =
            Explosion::new(power, position, self.get_block_interaction(interaction));
        if let Some(calc) = damage_calculator {
            explosion = explosion.with_damage_calculator(calc);
        }
        self.run_explosion(&explosion);
    }

    #[must_use]
    pub fn get_block_interaction(&self, interaction: ExplosionInteraction) -> BlockInteraction {
        let game_rules = &self.level_info.load().game_rules;
        match interaction {
            ExplosionInteraction::None => BlockInteraction::Keep,
            ExplosionInteraction::Block => {
                Self::get_destroy_type(game_rules.block_explosion_drop_decay)
            }
            ExplosionInteraction::Mob => {
                if game_rules.mob_griefing {
                    Self::get_destroy_type(game_rules.mob_explosion_drop_decay)
                } else {
                    BlockInteraction::Keep
                }
            }
            ExplosionInteraction::Tnt => {
                Self::get_destroy_type(game_rules.tnt_explosion_drop_decay)
            }
            ExplosionInteraction::Trigger => BlockInteraction::TriggerBlock,
        }
    }

    #[must_use]
    pub const fn get_destroy_type(drop_decay: bool) -> BlockInteraction {
        if drop_decay {
            BlockInteraction::DestroyWithDecay
        } else {
            BlockInteraction::Destroy
        }
    }

    /// Returns `false` if a plugin is against the explosion.
    pub fn run_explosion(self: &Arc<Self>, explosion: &Explosion<'_>) -> bool {
        let position = explosion.center();
        let power = explosion.power();
        let Some(block_count) = explosion.explode_inner(self) else {
            return false;
        };
        let particle = explosion.particle();
        let sound = IdOr::<SoundEvent>::Id(explosion.sound() as u16);
        for player in self.players.load().iter() {
            if player.position().squared_distance_to_vec(&position) > 4096.0 {
                continue;
            }
            player.try_send_client_packet(&CExplosion::new(
                position,
                power,
                block_count as i32,
                None,
                VarInt(particle as i32),
                sound.clone(),
            ));
        }
        true
    }

    pub(crate) fn despawn_dead_java_player_for_bedrock(&self, subject: &Entity) {
        let Some(player) = self.get_player_by_id(subject.entity_id) else {
            return;
        };
        if matches!(player.client.as_ref(), ClientPlatform::Java(_)) {
            self.broadcast_to_chunk_bedrock(
                subject.chunk_pos.load(),
                &CRemoveActor::new(VarLong(subject.entity_id.into())),
            );
        }
    }

    fn refresh_java_player_for_bedrock(&self, subject: &Player) {
        if !matches!(subject.client.as_ref(), ClientPlatform::Java(_)) {
            return;
        }

        let (player_list, add_player) = subject.bedrock_spawn_packets();
        let remove = CRemoveActor::new(VarLong(subject.entity_id().into()));

        let Some(tracked) = self.entity_tracker.get_tracked_entity(subject.entity_id()) else {
            return;
        };
        for recipient in self.players.load().iter() {
            if tracked.is_seen_by(&recipient.gameprofile.id)
                && let ClientPlatform::Bedrock(client) = recipient.client.as_ref()
            {
                client.try_enqueue_client_packet(&remove);
                client.try_enqueue_client_packet(&player_list);
                client.try_enqueue_client_packet(&add_player);
                if !subject.tab_list_listed.load(Ordering::Relaxed)
                    && let Ok(data) =
                        client.serialize_packet(&subject.bedrock_player_list_removal())
                {
                    let id = subject.gameprofile.id;
                    client.try_enqueue_packet_data_filtering(
                        data,
                        |_| {
                            let visibility = subject
                                .tab_list_visibility
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            (!subject.tab_list_listed.load(Ordering::Relaxed)).then_some(visibility)
                        },
                        |extra| {
                            entity_tracker::TrackedEntity::without_list_entry(
                                extra,
                                id,
                                CPlayerList::ACTION_REMOVE,
                            )
                        },
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) async fn respawn_player(
        self: &Arc<Self>,
        player: &Arc<Player>,
        alive: bool,
        respawning: Respawning,
    ) {
        let last_death_location = player
            .last_death_location
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();

        let data_kept = u8::from(alive);

        let server = self.server.upgrade();
        let default_world = server
            .as_ref()
            .map_or_else(|| self.clone(), |s| s.find_respawn_dimension());

        // The world of the death decided whether the items dropped.
        let keep_inventory = self.level_info.load().game_rules.keep_inventory;

        let mut place = RespawnPlace::WorldSpawn;
        // Several worlds can have the same dimension.
        let respawn = player.calculate_respawn_point().await;
        // Otherwise the bed may be back in a minute.
        let is_known = respawn.is_ok();
        let mut anchor = None;
        let (position, yaw, pitch, respawn_world) = if let Ok(Some(respawn)) = respawn {
            place = respawn.place;
            anchor = respawn.anchor;
            (respawn.position, respawn.yaw, respawn.pitch, respawn.world)
        } else {
            // No valid respawn point - send notification if player had one set
            if is_known
                && player
                    .respawn_point
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_some()
            {
                place = RespawnPlace::MissingBlock;
                player
                    .send_client_packet(&CGameEvent::new(GameEvent::NoRespawnBlockAvailable, 0.0))
                    .await;
                let mut guard = player
                    .respawn_point
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(point) = guard.as_ref()
                    && !point.force
                    && server
                        .as_ref()
                        .is_some_and(|server| server.world_of_respawn_point(point).is_some())
                {
                    *guard = None;
                }
            }

            let (position, yaw, pitch) = default_world.spawn_place().await;
            (position, yaw, pitch, default_world.clone())
        };

        let mut spawn_loc_event = crate::plugin::api::events::player::player_spawn_location::PlayerSpawnLocationEvent::new(
            player.clone(),
            position,
        );
        if let Some(ref s) = server {
            spawn_loc_event = s.plugin_manager.fire(s, spawn_loc_event).await;
        }
        let position = spawn_loc_event.spawn_pos;

        let candidate_world = (!Arc::ptr_eq(&respawn_world, self)).then_some(respawn_world);

        // Fire PlayerChangeWorldEvent (cancellable) before the transfer; it runs before
        // the non-cancellable PlayerRespawnEvent, which observes the resolved world.
        let (resolved_world, position, yaw, pitch) = if let Some(new_world) = candidate_world {
            if let Some(ref s) = server {
                let mut event = PlayerChangeWorldEvent {
                    player: player.clone(),
                    previous_world: self.clone(),
                    new_world: new_world.clone(),
                    position,
                    yaw,
                    pitch,
                    cancelled: false,
                };
                event = s.plugin_manager.fire(s, event).await;

                if event.cancelled {
                    // The bed or the anchor is in the other world.
                    place = RespawnPlace::WorldSpawn;
                    anchor = None;
                    let (position, yaw, pitch) = self.spawn_place().await;
                    (None, position, yaw, pitch)
                } else {
                    let destination = event.new_world;
                    if destination.uuid != new_world.uuid {
                        place = RespawnPlace::WorldSpawn;
                        anchor = None;
                    }
                    let position = event.position;
                    let yaw = event.yaw;
                    let pitch = event.pitch;

                    // Skip the transfer if redirected back to the current world.
                    if destination.uuid != self.uuid {
                        let Some(_entering) = destination.can_enter_chunk(player, position).await
                        else {
                            return;
                        };
                        debug!(
                            "Respawn in another world: {} -> {}",
                            self.own_name(),
                            destination.own_name()
                        );

                        if !Self::move_respawning_player(player, self, &destination).await {
                            return;
                        }
                    }

                    (Some(destination), position, yaw, pitch)
                }
            } else {
                warn!("Server dropped during cross-dimension respawn");
                (None, position, yaw, pitch)
            }
        } else {
            (None, position, yaw, pitch)
        };

        // Cancelled or unresolved cross-dimension respawns fall back to the current
        // world's spawn below; otherwise the resolved values from the event apply.
        let (target_world, position, yaw, pitch) = resolved_world.as_ref().map_or_else(
            || (self.clone(), position, yaw, pitch),
            |new_world| (new_world.clone(), position, yaw, pitch),
        );

        if target_world.uuid == self.uuid
            && target_world
                .can_enter_chunk(player, position)
                .await
                .is_none()
        {
            return;
        }

        if let Some(anchor) = anchor {
            anchor.use_charge();
        }

        // Plugins can choose another place, but not prevent the respawn.
        let mut respawn = PlayerRespawnEvent::new(
            player.clone(),
            self.clone(),
            target_world.clone(),
            position,
            yaw,
            pitch,
            alive,
            place,
        );
        if let Some(server) = self.server.upgrade() {
            respawn = server.plugin_manager.fire(&server, respawn).await;
        }
        let (position, yaw, pitch) = (respawn.position, respawn.yaw, respawn.pitch);
        let respawn_world = respawn.respawned_world;
        player.respawn_decided.store(true, Ordering::Release);
        let target_world = if Arc::ptr_eq(&respawn_world, &target_world) {
            target_world
        } else {
            let current_world = player.world();
            let Some(_entering) = respawn_world.can_enter_chunk(player, position).await else {
                return;
            };
            if !Self::move_respawning_player(player, &current_world, &respawn_world).await {
                return;
            }
            respawn_world
        };

        // Queued like everything that follows, so the order stays
        player
            .send_client_packet(&CRespawn::new(
                PlayerSpawnData::new(
                    target_world.dimension.clone(),
                    biome::hash_seed(target_world.level.seed.0),
                    player.gamemode.load() as u8,
                    player.gamemode.load() as i8,
                    false,
                    target_world.is_flat(),
                    last_death_location,
                    VarInt(player.get_entity().portal_cooldown.load(Ordering::Relaxed) as i32),
                    target_world.sea_level.into(),
                ),
                data_kept,
            ))
            .await;
        let rules = target_world.level_info.load_full();
        player.send_difficulty(rules.difficulty, rules.difficulty_locked);

        // Inform the client of the default spawn position so the client doesn't
        // fall back to (0, 2, 0) while the world reloads (fixes rubberbanding).
        // This must be sent after the CRespawn packet for proper client positioning.
        let spawn_block_pos = BlockPos(Vector3::new(
            position.x.round() as i32,
            position.y.round() as i32,
            position.z.round() as i32,
        ));
        let bedrock_dimension = bedrock_dimension_id(&target_world.dimension);
        player
            .enqueue_packet_editioned(
                &CPlayerSpawnPosition::new(
                    spawn_block_pos,
                    yaw,
                    pitch,
                    target_world.dimension.minecraft_name.to_string(),
                ),
                &pumpkin_protocol::bedrock::client::CSetSpawnPosition {
                    spawn_position_type:
                        pumpkin_protocol::bedrock::client::SpawnPositionType::WorldRespawn,
                    block_position: spawn_block_pos,
                    dimension_type: bedrock_dimension.into(),
                    spawn_block_pos,
                },
            )
            .await;

        // Vanilla `restartClientLoadTimerAfterRespawn`: invulnerable and still until loaded
        player.set_client_loaded(false);
        player.reset_sent_info();
        match player.after_death.take() {
            Some(after) if !after.keep_level => {
                player.total_experience.store(0, Ordering::Relaxed);
                player.set_experience(after.level, 0.0, 0);
                player.add_experience_points(after.exp);
            }
            None if !keep_inventory => {
                player.total_experience.store(0, Ordering::Relaxed);
                player.set_experience(0, 0.0, 0);
            }
            // The new player of the client has none, so it is told what is kept.
            _ => player.last_sent_xp.store(-1, Ordering::Relaxed),
        }

        player.get_entity().set_pos(position);
        player.get_entity().set_rotation(yaw, pitch);
        player.get_entity().last_pos.store(position);
        player.left_respawn_place.store(false, Ordering::Release);
        // Restore health last so pickups only resume at the respawn position.
        player.living_entity.reset_state();
        // What follows can wait for other clients, and the player can die again meanwhile.
        drop(respawning);

        player.send_permission_lvl_update();

        player.hunger_manager.restart();

        // TODO: difficulty, exp bar, status effect

        // Registered after positioning; a same-dimension respawn keeps its client entities.
        if target_world.uuid == self.uuid {
            // Clients never remove a dead entity themselves, so viewers would keep the corpse.
            target_world
                .entity_tracker
                .respawn_entity(&(player.clone() as Arc<dyn EntityBase>), &target_world);
        } else {
            target_world.add_arriving_player(player);
            target_world
                .entity_tracker
                .repair_respawned_player(player, &target_world);
        }

        player
            .living_entity
            .send_current_equipment_attribute_modifiers();
        player
            .living_entity
            .apply_and_send_equipment_attribute_modifiers(&[(
                pumpkin_data::data_component_impl::EquipmentSlot::MAIN_HAND,
                player.inventory.held_item(),
            )]);

        // Load chunks and send world info FIRST (before teleport packet)
        target_world.send_world_info(player);
        if !target_world.send_center_chunk(player).await {
            return;
        }

        // Send teleport packet after at least the center chunk was delivered
        player.finish_respawn(position, yaw, pitch);

        target_world.refresh_java_player_for_bedrock(player);
    }

    /// Where players without a bed come to life, with yaw and pitch.
    pub(crate) async fn spawn_place(self: &Arc<Self>) -> (Vector3<f64>, f32, f32) {
        let info = self.folder_info.load_full();
        // FIXME: This spawn position calculation is incorrect. Should use vanilla's
        // proper spawn position calculation (see #1381). The y-level calculation
        // needs to account for spawn radius and find a safe spawn position.
        let chunk_pos = Vector2::new(info.spawn_x >> 4, info.spawn_z >> 4);
        self.level.get_or_fetch_chunk(chunk_pos, |_| ()).await;
        let column = Vector2::new(info.spawn_x, info.spawn_z);
        let y = self.spawn_y_at(column, info.spawn_y);
        let position = Vector3::new(
            f64::from(info.spawn_x) + 0.5,
            f64::from(y),
            f64::from(info.spawn_z) + 0.5,
        );
        (position, info.spawn_yaw, info.spawn_pitch)
    }

    /// Puts a dead player into the list of another world. Returns false if it is gone.
    async fn move_respawning_player(
        player: &Arc<Player>,
        from: &Arc<Self>,
        to: &Arc<Self>,
    ) -> bool {
        // Detach from the old world before publishing into the new one, so no observer sees the
        // player in a world whose chunk manager doesn't match.
        if from.remove_player(player, false).await.is_none() {
            return false;
        }
        player.unload_watched_chunks(from);
        player.change_world_chunks(&from.level, to);
        player.living_entity.entity.set_world(to.clone());
        to.players.rcu(|current_list| {
            let mut new_list = (**current_list).clone();
            new_list.push(player.clone());
            new_list
        });
        to.update_sleeping_player_list();
        true
    }

    /// Returns true if enough players are sleeping and we should skip the night.
    pub fn should_skip_night(&self) -> bool {
        let percentage = self.players_sleeping_percentage();
        let status = self
            .sleep_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.are_enough_sleeping(percentage)
            && status.are_enough_deep_sleeping(percentage, &self.players.load())
    }

    fn players_sleeping_percentage(&self) -> i64 {
        self.level_info
            .load()
            .game_rules
            .players_sleeping_percentage
    }

    /// Vanilla `ServerLevel.wakeUpAllPlayers`.
    fn wake_up_all_players(&self) {
        self.sleep_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_all_sleepers();
        for player in self.players.load().iter() {
            if player.is_sleeping() {
                player.stop_sleep_in_bed(false, false);
            }
        }
    }

    #[must_use]
    pub fn can_sleep_through_nights(&self) -> bool {
        self.players_sleeping_percentage() <= 100
    }

    /// Recounts sleeping players and announces the change, as vanilla
    /// `ServerLevel.updateSleepingPlayerList` does.
    pub fn update_sleeping_player_list(&self) {
        let players = self.players.load();
        if players.is_empty() {
            return;
        }
        let percentage = self.players_sleeping_percentage();
        let message = {
            let mut status = self
                .sleep_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !status.update(&players) || !self.can_sleep_through_nights() {
                return;
            }
            if status.are_enough_sleeping(percentage) {
                TextComponent::translate(translation::java::SLEEP_SKIPPING_NIGHT, [])
            } else {
                TextComponent::translate(
                    translation::java::SLEEP_PLAYERS_SLEEPING,
                    [
                        TextComponent::text(status.amount_sleeping().to_string()),
                        TextComponent::text(status.sleepers_needed(percentage).to_string()),
                    ],
                )
            }
        };
        for player in players.iter() {
            player.send_system_message_raw(&message, true);
        }
    }

    // NOTE: This function doesn't actually await on anything, it just spawns two tokio tasks
    /// IMPORTANT: Chunks have to be non-empty
    fn spawn_world_entity_chunks(self: &Arc<Self>, player: Arc<Player>, chunks: Vec<Vector2<i32>>) {
        #[cfg(debug_assertions)]
        let inst = Instant::now();

        // Note: `chunks` originates from `Cylindrical::changed_chunks`, which is
        // already ordered from closest to farthest from center by the precompiled
        // cylindrical chunk view LUT. No re-sorting needed.

        let mut entity_receiver = self.level.receive_entity_chunks(chunks);
        let level = self.level.clone();
        let world = self.clone();

        player.clone().spawn_task(async move {
            'main: loop {
                let recv_result = tokio::select! {
                    () = player.client.await_close_interrupt() => {
                        debug!("Canceling player packet processing");
                        None
                    },
                    recv_result = entity_receiver.recv() => {
                        recv_result
                    }
                };

                let Some((chunk_weak, _first_load)) = recv_result else {
                    break;
                };

                let Some(chunk) = chunk_weak.upgrade() else {
                    continue;
                };

                let position = Vector2::new(chunk.x, chunk.z);

                if !level.is_chunk_watched(&position) {
                    // No longer watched: don't make its entities live. Leave the
                    // serialized data untouched so the normal unload path persists
                    // it as-is (nothing went live, so there is nothing to save).
                    trace!(
                        "Received entity chunk {:?}, but it is no longer watched; leaving it for the unload path",
                        &position
                    );
                    continue 'main;
                }

                if let Some(entities) = world.activate_entity_chunk(&chunk) {
                    for entity in entities {
                        player.try_restore_vehicle(&entity);
                    }
                } else {
                    // Already live for other watchers: pair this player now so
                    // spawn packets and vehicle restore do not wait on a tracker tick.
                    world
                        .entity_tracker
                        .update_player_chunks(&player, &world, &[position]);
                }
            }

            #[cfg(debug_assertions)]
            debug!("Chunks queued after {}ms", inst.elapsed().as_millis());
        });
    }

    /// Keeps loaded entity chunks in range of non-stopped raids from being evicted while
    /// simulation distance holds their block chunks open outside player view distance.
    pub(crate) fn retain_active_raid_entity_chunks(&self, chunks_to_clean: &mut Vec<Vector2<i32>>) {
        if chunks_to_clean.is_empty() {
            return;
        }
        let centers: Vec<Vector2<i32>> = {
            let _raids_tick = self
                .raids_tick_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let raids = self
                .raids
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            raids
                .raid_map
                .values()
                .filter(|raid| !raid.is_stopped())
                .map(|raid| raid.center.chunk_position())
                .collect()
        };
        if centers.is_empty() {
            return;
        }
        chunks_to_clean.retain(|pos| {
            let retained = self.level.is_chunk_loaded(pos)
                && centers.iter().any(|center| {
                    (pos.x - center.x).abs() <= raid::RAID_CHUNK_RADIUS
                        && (pos.y - center.y).abs() <= raid::RAID_CHUNK_RADIUS
                });
            if retained {
                // Flush block-entity state into the loaded chunk before tickets can release it.
                self.save_block_entities(*pos);
            }
            !retained
        });
    }

    /// Raids and scheduled ticks can need entities beyond player view distance.
    /// Load asynchronously to avoid re-entering `raids_tick_lock`.
    pub(crate) fn request_entity_chunk(self: &Arc<Self>, pos: Vector2<i32>) {
        if self
            .level
            .get_entity_chunk_sync(&pos)
            .is_some_and(|chunk| chunk.live.load(Ordering::Acquire))
        {
            return;
        }
        {
            let mut pending = self
                .pending_entity_chunks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !pending.start(pos) {
                return;
            }
        }
        let world = self.clone();
        if self
            .level
            .spawn_task(async move {
                let chunk = world.level.load_entity_chunk(pos).await;
                if world.level.is_chunk_loaded(&pos)
                    && let Some(chunk) = &chunk
                {
                    world.activate_entity_chunk(chunk);
                }
                world
                    .pending_entity_chunks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .finish(pos, chunk.is_some());
            })
            .is_none()
        {
            self.pending_entity_chunks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .finish(pos, true);
        }
    }

    /// Makes saved entities in a loaded chunk live once.
    // TODO: vanilla adds loaded entities between ticks (`processPendingLoads`). Here a task
    // adds them at once, so code running mid-tick, like entity ticks or block ticks in a
    // neighboring chunk, can see them a tick early. Scheduled ticks wait for the next tick.
    pub(crate) fn activate_entity_chunk(
        self: &Arc<Self>,
        chunk: &pumpkin_world::level::SyncEntityChunk,
    ) -> Option<Vec<Arc<dyn EntityBase>>> {
        // The records stay in the chunk, which can be written before the next snapshot replaces
        // them.
        let entity_nbts = chunk
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if chunk.live.load(Ordering::Acquire) {
            return None;
        }

        let outdated = self
            .dormant_records()
            .remove(&Vector2::new(chunk.x, chunk.z))
            .unwrap_or_default();
        let mut entities = Vec::new();
        for entity_nbt in entity_nbts.iter() {
            if is_record_of(entity_nbt, &outdated) {
                continue;
            }
            let Some(root) = load_entity_from_nbt(entity_nbt, Vector3::default(), self) else {
                continue;
            };
            for entity in self_and_passengers(&root) {
                init_loaded_data_tracker(entity.as_ref());

                entity.clear_motion_on_chunk_load();
                let is_restored_raider = entity
                    .get_mob()
                    .and_then(|mob| mob.as_raider())
                    .is_some_and(|raider| raider.get_raider_data().raid_id.load().is_some());
                if is_restored_raider {
                    let _raids_tick = self
                        .raids_tick_lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if self.add_entity_silent(entity.clone()) {
                        if let Some(raider) = entity.get_mob().and_then(|mob| mob.as_raider()) {
                            raider.register_restored_raid_membership();
                        }
                        entities.push(entity);
                    }
                } else if self.add_entity_silent(entity.clone()) {
                    entities.push(entity);
                }
            }
        }
        chunk.live.store(true, Ordering::Release);
        self.level
            .queue_entity_tick_update(Vector2::new(chunk.x, chunk.z));
        Some(entities)
    }

    /// Gets a `Player` by an entity id
    pub fn get_player_by_id(&self, id: i32) -> Option<Arc<Player>> {
        self.player_index
            .by_id(&self.players.load_full(), id)
            .inspect(|_| entity_islands::check_reached(id))
    }

    /// Fires the event built by `event`, or returns `None` without building it when no plugin listens.
    pub fn plugin_event<E: Payload + 'static>(&self, event: impl FnOnce() -> E) -> Option<E> {
        let server = self.server.upgrade()?;
        if !server.plugin_manager.has_handlers::<E>() {
            return None;
        }
        Some(server.plugin_manager.fire_blocking(&server, event()))
    }

    /// Whether a plugin cancelled the event, see [`Self::plugin_event`].
    pub fn cancelled_by_plugin<E: Payload + Cancellable + 'static>(
        &self,
        event: impl FnOnce() -> E,
    ) -> bool {
        self.plugin_event(event)
            .is_some_and(|event| event.cancelled())
    }

    pub(crate) fn get_entity_or_part(&self, id: i32) -> Option<Arc<dyn EntityBase>> {
        self.get_entity_by_id(id)
            .or_else(|| self.entities.part_by_id(id))
    }

    /// Gets an entity by an entity id
    pub fn get_entity_by_id(&self, id: i32) -> Option<Arc<dyn EntityBase>> {
        if let Some(entity) = self.entities.by_id(id) {
            entity_islands::check_reached(id);
            return Some(entity);
        }
        if let Some(player) = self.player_index.by_id(&self.players.load_full(), id) {
            entity_islands::check_reached(id);
            return Some(player as Arc<dyn EntityBase>);
        }
        None
    }

    /// Gets a `Player` by a username
    pub fn get_player_by_name(&self, name: &str) -> Option<Arc<Player>> {
        for player in self.players.load().iter() {
            if player.gameprofile.name.eq_ignore_ascii_case(name) {
                return Some(player.clone());
            }
        }
        None
    }

    // Gets all entities at a Box
    pub fn get_all_at_box(&self, aabb: &BoundingBox) -> Vec<Arc<dyn EntityBase>> {
        self.entities
            .query(*aabb)
            .chain(
                self.player_index
                    .query(self.players.load_full(), *aabb)
                    .map(|p| p as Arc<dyn EntityBase>),
            )
            .inspect(|entity| entity_islands::check_reached(entity.get_entity().entity_id))
            .collect()
    }

    // Gets all non Player entities at a Box
    pub fn get_entities_at_box(&self, aabb: &BoundingBox) -> Vec<Arc<dyn EntityBase>> {
        self.entities
            .query(*aabb)
            .inspect(|entity| entity_islands::check_reached(entity.get_entity().entity_id))
            .collect()
    }

    /// Non-player entities at a box whose type passes `matches`, in list order.
    pub fn get_entities_of_type_at_box(
        &self,
        aabb: &BoundingBox,
        matches: impl Fn(&'static EntityType) -> bool,
    ) -> Vec<Arc<dyn EntityBase>> {
        self.entities
            .query_types(*aabb, matches)
            .inspect(|entity| entity_islands::check_reached(entity.get_entity().entity_id))
            .collect()
    }

    // Gets all Player entities at a Box
    pub fn get_players_at_box(&self, aabb: &BoundingBox) -> Vec<Arc<Player>> {
        self.player_index
            .query(self.players.load_full(), *aabb)
            .inspect(|player| entity_islands::check_reached(player.entity_id()))
            .collect()
    }

    /// Retrieves a player by their unique UUID.
    ///
    /// This function searches the world's active player list for a player with the specified UUID.
    /// If found, it returns an `Arc<Player>` reference to the player. Otherwise, it returns `None`.
    ///
    /// # Arguments
    ///
    /// * `id`: The UUID of the player to retrieve.
    ///
    /// # Returns
    ///
    /// An `Option<Arc<Player>>` containing the player if found, or `None` if not.
    pub fn get_player_by_uuid(&self, id: uuid::Uuid) -> Option<Arc<Player>> {
        self.player_index
            .by_uuid(&self.players.load_full(), id)
            .inspect(|player| entity_islands::check_reached(player.entity_id()))
    }

    /// Retrieves an entity by their unique UUID.
    ///
    /// This function searches the world's entities for one with the specified UUID.
    /// If found, it returns an `Arc<dyn EntityBase>` reference to that entity. Otherwise, it returns `None`.
    ///
    /// # Arguments
    ///
    /// * `id`: The UUID of the entity to retrieve.
    ///
    /// # Returns
    ///
    /// An `Option<Arc<dyn EntityBase>>` containing the player if found, or `None` if not.
    pub fn get_entity_by_uuid(&self, id: uuid::Uuid) -> Option<Arc<dyn EntityBase>> {
        self.entities
            .by_uuid(id)
            .inspect(|entity| entity_islands::check_reached(entity.get_entity().entity_id))
            .or_else(|| {
                self.get_player_by_uuid(id)
                    .map(|player| player as Arc<dyn EntityBase>)
            })
    }

    /// Gets a list of players whose location equals the given position in the world.
    ///
    /// It iterates through the players in the world and checks their location. If the player's location matches the
    /// given position, it will add this to a `Vec` which it later returns. If no
    /// player was found in that position, it will just return an empty `Vec`.
    ///
    /// # Arguments
    ///
    /// * `position`: The position the function will check.
    pub fn get_players_by_pos(&self, position: BlockPos) -> Vec<Arc<Player>> {
        self.players
            .load()
            .iter()
            .filter_map(|player| {
                let player_block_pos = player.get_entity().block_pos.load().0;
                (position.0.x == player_block_pos.x
                    && position.0.y == player_block_pos.y
                    && position.0.z == player_block_pos.z)
                    .then(|| Arc::clone(player))
            })
            .collect::<_>()
    }

    /// Gets the nearby players around a given world position.
    /// It "creates" a sphere and checks if whether players are inside
    /// and returns a `HashMap` where the UUID is the key and the `Player`
    /// object is the value.
    ///
    /// # Arguments
    /// * `pos`: The center of the sphere.
    /// * `radius`: The radius of the sphere. The higher the radius, the more area will be checked (in every direction).
    pub fn get_nearby_players(&self, pos: Vector3<f64>, radius: f64) -> Vec<Arc<Player>> {
        let radius_squared = radius.powi(2);

        self.players
            .load()
            .iter()
            .filter_map(|player| {
                let player_pos = player.get_entity().pos.load();
                (player_pos.squared_distance_to_vec(&pos) <= radius_squared).then(|| {
                    entity_islands::check_reached(player.entity_id());
                    player.clone()
                })
            })
            .collect()
    }

    pub fn get_nearby_entities(
        &self,
        pos: Vector3<f64>,
        radius: f64,
    ) -> HashMap<uuid::Uuid, Arc<dyn EntityBase>> {
        let radius_squared = radius.powi(2);

        self.entities
            .near(&pos, radius)
            .into_iter()
            .filter_map(|entity| {
                let entity_pos = entity.get_entity().pos.load();
                (entity_pos.squared_distance_to_vec(&pos) <= radius_squared).then(|| {
                    entity_islands::check_reached(entity.get_entity().entity_id);
                    (entity.get_entity().entity_uuid, entity)
                })
            })
            .collect()
    }

    /// Closest player that satisfies `predicate`. Unlike [`Self::get_closest_player`], a nearer
    /// player failing the predicate does not hide a farther one that passes it.
    pub fn get_nearest_player(
        &self,
        pos: Vector3<f64>,
        radius: f64,
        predicate: impl Fn(&Arc<Player>) -> bool,
    ) -> Option<Arc<Player>> {
        self.get_nearby_players(pos, radius)
            .into_iter()
            .filter(|player| predicate(player))
            .min_by(|a, b| {
                a.get_entity()
                    .pos
                    .load()
                    .squared_distance_to_vec(&pos)
                    .total_cmp(&b.get_entity().pos.load().squared_distance_to_vec(&pos))
            })
    }

    /// Closest entity that satisfies `predicate`. See [`Self::get_nearest_player`] for why this is
    /// not [`Self::get_closest_entity`] followed by a check.
    pub fn get_nearest_entity(
        &self,
        pos: Vector3<f64>,
        radius: f64,
        entity_types: Option<&[&'static EntityType]>,
        predicate: impl Fn(&Arc<dyn EntityBase>) -> bool,
    ) -> Option<Arc<dyn EntityBase>> {
        self.get_nearby_entities(pos, radius)
            .into_values()
            .filter(|entity| {
                entity_types.is_none_or(|types| types.contains(&entity.get_entity().entity_type))
                    && predicate(entity)
            })
            .min_by(|a, b| {
                a.get_entity()
                    .pos
                    .load()
                    .squared_distance_to_vec(&pos)
                    .total_cmp(&b.get_entity().pos.load().squared_distance_to_vec(&pos))
            })
    }

    pub fn get_closest_player(&self, pos: Vector3<f64>, radius: f64) -> Option<Arc<Player>> {
        self.get_nearest_player(pos, radius, |_| true)
    }

    /// Gets the closest entity to a position, with optional filtering by entity type.
    ///
    /// # Arguments
    ///
    /// * `pos` - The position to search around.
    /// * `radius` - The radius to search within.
    /// * `entity_types` - Optional array of entity types to filter by. If None, all entity types are included.
    ///
    /// # Returns
    ///
    /// The closest entity that matches the filter criteria, or None if no entities are found.
    pub fn get_closest_entity(
        &self,
        pos: Vector3<f64>,
        radius: f64,
        entity_types: Option<&[&'static EntityType]>,
    ) -> Option<Arc<dyn EntityBase>> {
        self.get_nearest_entity(pos, radius, entity_types, |_| true)
    }

    /// Adds entities to the provided [`Vec`] that satisfy a particular condition and are
    /// present in the provided [`BoundingBox`].
    ///
    /// # Arguments
    ///
    /// * `list`: The `Vec` to add to.
    /// * `max_list_capacity`: The maximum capacity of `list` for adding entities. If this limit is reached, no more
    ///   entities will be added to the list. If `list` already reaches this limit, nothing happens.
    /// * `bounding_box`: The bounding box to filter any added entities.
    /// * `predicate`: A predicate function, which has to be `true` for an entity to be added to the list.
    pub fn extend_entities_in_box_where(
        &self,
        list: &mut Vec<Arc<dyn EntityBase>>,
        max_list_capacity: usize,
        bounding_box: BoundingBox,
        predicate: impl Fn(&dyn EntityBase) -> bool,
    ) {
        if list.len() >= max_list_capacity {
            return;
        }
        for player in self
            .player_index
            .query(self.players.load_full(), bounding_box)
        {
            if predicate(player.as_ref()) {
                entity_islands::check_reached(player.entity_id());
                list.push(player);
                if list.len() > max_list_capacity {
                    return;
                }
            }
        }
        for entity in self.entities.query(bounding_box) {
            if predicate(entity.as_ref()) {
                entity_islands::check_reached(entity.get_entity().entity_id);
                list.push(entity);
                if list.len() > max_list_capacity {
                    return;
                }
            }
        }
    }

    /// Adds entities to the provided [`Vec`] that satisfy a particular condition.
    ///
    /// # Arguments
    ///
    /// * `list`: The `Vec` to add to.
    /// * `max_list_capacity`: The maximum capacity of `list` for adding entities. If this limit is reached, no more
    ///   entities will be added to the list. If `list` already reaches this limit, nothing happens.
    /// * `predicate`: A predicate function, which has to be `true` for an entity to be added to the list.
    pub fn extend_entities_where(
        &self,
        list: &mut Vec<Arc<dyn EntityBase>>,
        max_list_capacity: usize,
        predicate: impl Fn(&dyn EntityBase) -> bool,
    ) {
        if list.len() >= max_list_capacity {
            return;
        }
        // Loop the players.
        for player in self.players.load().iter() {
            if !predicate(player.as_ref()) {
                continue;
            }
            entity_islands::check_reached(player.entity_id());
            // We add the player to the list.
            list.push(player.clone());
            // Check if the list is too big.
            if list.len() > max_list_capacity {
                return;
            }
        }
        // Same with entities.
        for entity in self.entities.load().iter() {
            if !predicate(entity.as_ref()) {
                continue;
            }
            entity_islands::check_reached(entity.get_entity().entity_id);
            list.push(entity.clone());
            if list.len() > max_list_capacity {
                return;
            }
            // TODO: Implement ender dragon handling
        }
    }

    /// Adds a player to the world and broadcasts a join message if enabled.
    ///
    /// This function takes a player's UUID and an `Arc<Player>` reference.
    /// It inserts the player into the world's `current_players` map using the UUID as the key.
    /// Additionally, it broadcasts a join message to all connected players in the world.
    ///
    /// # Arguments
    ///
    /// * `player`: An `Arc<Player>` reference to the player object.
    pub fn add_player(&self, player: &Arc<Player>) -> Result<(), String> {
        self.players.rcu(|current_list| {
            let mut new_list = (**current_list).clone();
            new_list.push(player.clone());
            new_list
        });
        // `Server::unload_world` sets the flag before it looks for players, so one of both notices.
        if !self.is_open() {
            Self::take_from_list(&self.players, player);
            return Err("The world is being loaded or unloaded".to_owned());
        }
        self.update_sleeping_player_list();
        // Entity tracking starts in the spawn path, after the tab list reached viewers.
        if matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_)) {
            self.broadcast_new_player(player, Some(player.gameprofile.id));
            self.entity_tracker
                .add_entity(&(player.clone() as Arc<dyn EntityBase>), self);
        }
        Ok(())
    }

    fn broadcast_new_player(&self, player: &Player, except: Option<Uuid>) {
        let profile = &player.gameprofile;
        let properties = profile.properties.load();
        let tab_list_name = player.get_tab_list_name();
        let actions = [
            PlayerAction::AddPlayer {
                name: &profile.name,
                properties: &properties,
            },
            PlayerAction::UpdateGameMode(VarInt(player.gamemode.load() as i32)),
            PlayerAction::UpdateListed(player.tab_list_listed.load(Ordering::Relaxed)),
            PlayerAction::UpdateLatency(VarInt(player.tab_list_latency.load(Ordering::Relaxed))),
            PlayerAction::UpdateDisplayName(tab_list_name.as_ref()),
            PlayerAction::UpdateListOrder(VarInt(player.tab_list_order.load(Ordering::Relaxed))),
            PlayerAction::UpdateHat(true),
        ];
        let entry = [pumpkin_protocol::java::client::play::Player {
            uuid: profile.id,
            actions: &actions,
        }];
        let java = CPlayerInfoUpdate::new(Self::TAB_LIST_ADD_FLAGS, &entry);
        if let Some(server) = self.server.upgrade() {
            let players = server.player_list();
            let recipients = players.iter().filter(|p| Some(p.gameprofile.id) != except);
            Self::broadcast_java_players(&java, recipients.clone());
            Self::send_bedrock_tab_list_visibility(&server, player, recipients);
        } else {
            Self::broadcast_editioned_to(
                &java,
                &player.bedrock_tab_list_update(),
                self.players
                    .load()
                    .iter()
                    .filter(|p| Some(p.gameprofile.id) != except),
            );
        }
    }

    /// Starts tracking a player whose tab entry remains present during a dimension change.
    pub fn add_arriving_player(&self, player: &Arc<Player>) {
        player.forget_place_left_in(self);
        self.entity_tracker
            .add_entity(&(player.clone() as Arc<dyn EntityBase>), self);
    }

    pub(crate) fn broadcast_bedrock_tab_list_visibility(&self, player: &Player) {
        if let Some(server) = self.server.upgrade() {
            Self::send_bedrock_tab_list_visibility(&server, player, server.player_list().iter());
        } else {
            self.broadcast_bedrock_all(&player.bedrock_tab_list_update());
        }
    }

    fn send_bedrock_tab_list_visibility<'a>(
        server: &Server,
        player: &Player,
        recipients: impl Iterator<Item = &'a Arc<Player>>,
    ) {
        let packet = player.bedrock_tab_list_update();
        for client in recipients.filter_map(|recipient| recipient.client.bedrock()) {
            Self::enqueue_bedrock_player_list_entry(server, client, player, &packet);
        }
    }

    /// `None` if the player can't enter. Keep the result until they are in the world.
    // A kick can be cancelled, so check the destination before detaching from the old world.
    pub(crate) async fn can_enter_chunk(
        self: &Arc<Self>,
        player: &Player,
        position: Vector3<f64>,
    ) -> Option<Entering> {
        let entering = self.let_in()?;
        let chunk = BlockPos::floored_v(position).chunk_position();
        let loaded = !matches!(player.client.as_ref(), ClientPlatform::Java(_))
            || tokio::select! {
                biased;
                chunk = self.level.try_get_or_fetch_chunk(chunk, |_| ()) => chunk.is_some(),
                // The player leaves only after this, and a chunk can take long.
                () = player.client.await_close_interrupt() => false,
            };
        loaded.then_some(entering)
    }

    /// Queues the centre chunk ahead of the teleport. Doesn't wait for the writer: a client that
    /// reads nothing would keep the plugin waiting that sent the player here.
    pub async fn send_center_chunk(&self, player: &Player) -> bool {
        let ClientPlatform::Java(java_client) = player.client.as_ref() else {
            return true;
        };
        let world = player.world();
        let center_chunk = player.get_entity().chunk_pos.load();
        let epoch = player.chunk_send_epoch.load(Ordering::Relaxed);
        let Some(chunk) = self
            .level
            .try_get_or_fetch_chunk(center_chunk, Arc::clone)
            .await
        else {
            error!(
                "{} can't enter {} at chunk ({}, {}), because it can't be read. The error above says why",
                player.gameprofile.name,
                self.get_world_name(),
                center_chunk.x,
                center_chunk.y
            );
            player.kick(
                crate::net::DisconnectReason::Kicked,
                &TextComponent::text(
                    "The part of the world you are in can't be read at the moment. Try again in a minute, or tell the owner of the server.",
                ),
            );
            return false;
        };
        let Some(server) = self.server.upgrade() else {
            return false;
        };
        // A cancelled or deferred center send keeps the chunk pending. The batch path
        // fires `ChunkSend` again and parks the chunk for a later retry if cancelled there.
        let Some(encoded) = java_client.encode_chunk(&server, &world, chunk).await else {
            return true;
        };
        let commit = {
            let mut sender = player
                .chunk_sender
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // A world change resets the sender under this lock, after bumping the epoch,
            // so the chunk of the old world is not recorded in the new world's sender
            if player.chunk_send_epoch.load(Ordering::Relaxed) != epoch {
                return true;
            }
            let commit = sender.commit_out_of_band(&encoded, java_client);
            if !commit.sent.is_empty() || !commit.awaiting.is_empty() {
                // Block changes made while the chunk was on its way are missing in it.
                sender.enqueue_chunk(center_chunk);
            }
            commit
        };
        player.settle_when_written(&world, commit);
        true
    }

    /// Must only be called after the player's own `CLogin` packet has been sent.
    pub fn pair_new_player_with_tracked_entities(&self, player: &Arc<Player>) {
        self.entity_tracker
            .pair_new_player_with_tracked_entities(player, self);
    }

    /// What the others read when `player` leaves.
    pub(crate) fn leave_message(player: &Player) -> TextComponent {
        TextComponent::translate_cross(
            translation::java::MULTIPLAYER_PLAYER_LEFT,
            translation::bedrock::MULTIPLAYER_PLAYER_LEFT,
            [TextComponent::text(player.gameprofile.name.clone())],
        )
        .color_named(NamedColor::Yellow)
    }

    /// Detaches the player from this world. On disconnect, also removes their server-wide
    /// tab entry and fires the leave event. Transfers keep the entry.
    pub async fn remove_player(
        &self,
        player: &Arc<Player>,
        fire_event: bool,
    ) -> Option<Arc<Player>> {
        // Plugins hear of it while the player is still there, so they can kill or hit them.
        let leave = if fire_event
            && let Some(server) = self.server.upgrade()
            && self
                .get_online_player_by_uuid(player.gameprofile.id)
                .is_some_and(|online| Arc::ptr_eq(&online, player))
        {
            let mut event = PlayerLeaveEvent::new(player.clone(), Self::leave_message(player));
            let kicked = player
                .leave_message_after_kick
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(leave_message) = kicked {
                event.leave_message = leave_message;
                event.kicked = true;
            }
            let fired = server.plugin_manager.fire(&server, event);
            Some((server.clone(), player.during_leave_event(fired).await))
        } else {
            None
        };
        if fire_event {
            player.leave_vehicle_on_disconnect();
        }

        let mut removed_player = Self::take_from_list(&self.players, player);
        // Out of the level already, so only the tab list entry goes.
        let left_credits = removed_player.is_none() && self.leave_credits(player);
        if left_credits {
            removed_player = Some(player.clone());
        } else if let Some(ref player) = removed_player {
            self.entity_tracker
                .remove_entity(player.as_ref() as &dyn EntityBase, self);
            self.broadcast_editioned(
                &CRemoveEntities::new(&[player.entity_id().into()]),
                &CRemoveActor::new(VarLong(i64::from(player.entity_id()))),
            );
        }
        if let Some(ref player) = removed_player {
            if fire_event {
                self.broadcast_player_list_removal(player);
            }
            if let Some((server, event)) = leave
                && !event.cancelled
                && event.leave_message != TextComponent::empty()
            {
                Self::announce(
                    &event.leave_message,
                    &Self::leave_message(player),
                    server
                        .player_list()
                        .iter()
                        .filter(|p| p.gameprofile.id != player.gameprofile.id),
                );
                info!("{}", event.leave_message.to_pretty_console());
            }
            self.update_sleeping_player_list();
        }
        removed_player
    }

    /// Tells `viewer` alone that `player` is there.
    pub(crate) fn add_to_player_list_of(
        server: &Server,
        viewer: &Arc<Player>,
        player: &Arc<Player>,
    ) {
        match viewer.client.as_ref() {
            ClientPlatform::Java(client) => Self::enqueue_java_player_list_snapshot(
                server,
                client,
                std::slice::from_ref(player),
                server.basic_config.allow_chat_reports,
            ),
            ClientPlatform::Bedrock(_) => {
                Self::send_bedrock_tab_list_visibility(server, player, std::iter::once(viewer));
            }
            ClientPlatform::SimulatedPlayer(_) => {}
        }
    }

    pub(crate) fn remove_from_player_list_of(viewer: &Player, player: &Player) {
        match viewer.client.as_ref() {
            ClientPlatform::Java(client) => {
                client.try_send_packet(&CRemovePlayerInfo::new(&[player.gameprofile.id]));
            }
            ClientPlatform::Bedrock(client) => {
                if let Ok(data) = client.serialize_packet(&player.bedrock_player_list_removal()) {
                    client.try_enqueue_packet_data(data);
                }
            }
            ClientPlatform::SimulatedPlayer(_) => {}
        }
    }

    fn enqueue_java_player_list_snapshot(
        server: &Server,
        client: &JavaClient,
        players: &[Arc<Player>],
        allow_chat_reports: bool,
    ) {
        let mut data = Vec::with_capacity(players.len());
        for player in players {
            let properties = player.gameprofile.properties.load();
            let display_name = player.get_tab_list_name();
            let chat = allow_chat_reports.then(|| {
                let session = player
                    .chat_session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (session.session_id != Uuid::nil()
                    && !session.public_key.is_empty()
                    && !session.signature.is_empty())
                .then(|| InitChat {
                    session_id: session.session_id,
                    expires_at: session.expires_at,
                    public_key: session.public_key.clone(),
                    signature: session.signature.clone(),
                })
            });
            data.push((player, properties, display_name, chat));
        }
        // Login snapshots take these locks in UUID order and release them after enqueue.
        let mut subjects: Vec<_> = players.iter().collect();
        subjects.sort_unstable_by_key(|player| player.gameprofile.id);
        let _visibility: Vec<_> = subjects
            .iter()
            .map(|player| {
                player
                    .tab_list_visibility
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            })
            .collect();
        let actions: Vec<_> = data
            .iter_mut()
            .map(|(player, properties, display_name, chat)| {
                let mut actions = vec![PlayerAction::AddPlayer {
                    name: &player.gameprofile.name,
                    properties,
                }];
                if let Some(chat) = chat.take() {
                    actions.push(PlayerAction::InitializeChat(chat));
                }
                actions.extend([
                    PlayerAction::UpdateGameMode(VarInt(player.gamemode.load() as i32)),
                    PlayerAction::UpdateListed(player.tab_list_listed.load(Ordering::Relaxed)),
                    PlayerAction::UpdateLatency(VarInt(
                        player.tab_list_latency.load(Ordering::Relaxed),
                    )),
                    PlayerAction::UpdateDisplayName(display_name.as_ref()),
                    PlayerAction::UpdateListOrder(VarInt(
                        player.tab_list_order.load(Ordering::Relaxed),
                    )),
                    PlayerAction::UpdateHat(true),
                ]);
                actions
            })
            .collect();

        let flags = if allow_chat_reports {
            Self::TAB_LIST_ADD_FLAGS | PlayerInfoFlags::INITIALIZE_CHAT.bits()
        } else {
            Self::TAB_LIST_ADD_FLAGS
        };

        let entries: Vec<_> = players
            .iter()
            .zip(&actions)
            .filter(|(player, _)| server.is_player_list_entry_current(player))
            .map(|(player, actions)| java::client::play::Player {
                uuid: player.gameprofile.id,
                actions,
            })
            .collect();
        if !entries.is_empty() {
            client.try_send_packet(&CPlayerInfoUpdate::new(flags, &entries));
        }
    }

    fn enqueue_bedrock_player_list_entry(
        server: &Server,
        client: &BedrockClient,
        player: &Player,
        packet: &CPlayerList,
    ) {
        let data = match client.serialize_packet(packet) {
            Ok(data) => data,
            Err(err) => {
                error!("Failed to serialize Bedrock player list entry: {err}");
                return;
            }
        };
        let id = player.gameprofile.id;
        client.try_enqueue_packet_data_filtering(
            data,
            |_| {
                let visibility = player
                    .tab_list_visibility
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let listed = player.tab_list_listed.load(Ordering::Relaxed);
                (listed == (packet.action == CPlayerList::ACTION_ADD)
                    && server.is_player_list_entry_current(player))
                .then_some(visibility)
            },
            |extra| entity_tracker::TrackedEntity::without_list_entry(extra, id, packet.action),
        );
    }

    pub(crate) fn broadcast_player_list_removal(&self, player: &Player) {
        let server = self.server.upgrade();
        {
            // Order removal against a login snapshot that is about to enqueue this entry.
            let _visibility = player
                .tab_list_visibility
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(server) = &server {
                server.forget_player(player);
            }
        }
        let ids = [player.gameprofile.id];
        let java = CRemovePlayerInfo::new(&ids);
        let bedrock = player.bedrock_player_list_removal();
        if let Some(server) = server {
            let recipients = server.player_list();
            for recipient in &recipients {
                recipient.forget_hidden(&ids[0]);
            }
            if recipients
                .iter()
                .any(|recipient| recipient.gameprofile.id == ids[0])
            {
                return;
            }
            Self::broadcast_editioned_to(
                &java,
                &bedrock,
                recipients.iter().filter(|p| p.gameprofile.id != ids[0]),
            );
        } else {
            self.broadcast_packet_except_editioned(&ids, &java, &bedrock);
        }
    }

    fn take_from_list(list: &ArcSwap<Vec<Arc<Player>>>, player: &Player) -> Option<Arc<Player>> {
        let mut removed = None;
        list.rcu(|current_list| {
            let mut new_list = (**current_list).clone();
            removed = new_list
                .iter()
                .position(|p| std::ptr::eq(p.as_ref(), player))
                .map(|pos| new_list.remove(pos));
            new_list
        });
        removed
    }

    /// Vanilla `ServerPlayer.showEndCredits` -> `removePlayerImmediately`: the player
    /// leaves the level for the credits, but keeps its tab list entry. Returns false if
    /// it was not in this world.
    pub fn take_player_out_for_credits(&self, player: &Arc<Player>) -> bool {
        let Some(player) = Self::take_from_list(&self.players, player) else {
            return false;
        };
        self.entity_tracker
            .remove_entity(player.as_ref() as &dyn EntityBase, self);
        self.broadcast_editioned(
            &CRemoveEntities::new(&[player.entity_id().into()]),
            &CRemoveActor::new(VarLong(i64::from(player.entity_id()))),
        );
        self.players_in_credits.rcu(|current_list| {
            let mut new_list = (**current_list).clone();
            new_list.push(player.clone());
            new_list
        });
        true
    }

    /// Puts a player watching the credits back into this world where it stands, when
    /// the credits did not take it elsewhere. Returns false if it was not watching them.
    pub fn bring_back_from_credits(&self, player: &Arc<Player>) -> bool {
        if !self.leave_credits(player) {
            return false;
        }
        self.players.rcu(|current_list| {
            let mut new_list = (**current_list).clone();
            new_list.push(player.clone());
            new_list
        });
        self.add_arriving_player(player);
        // Leaving the level dropped every entity from its client.
        self.pair_new_player_with_tracked_entities(player);
        true
    }

    /// Takes `player` off the credits list; it no longer watches them.
    fn leave_credits(&self, player: &Player) -> bool {
        let left = Self::take_from_list(&self.players_in_credits, player).is_some();
        if left {
            player.won_game.store(false, Ordering::Relaxed);
        }
        left
    }

    /// The player with this UUID, in the level or watching the credits.
    pub fn get_online_player_by_uuid(&self, id: Uuid) -> Option<Arc<Player>> {
        self.get_player_by_uuid(id).or_else(|| {
            self.players_in_credits
                .load()
                .iter()
                .find(|player| player.gameprofile.id == id)
                .cloned()
        })
    }

    fn note_origin(&self, entity: &Entity) {
        entity.origin.get_or_init(|| (self.uuid, entity.pos.load()));
    }

    #[expect(clippy::needless_pass_by_value)]
    pub fn spawn_entity_non_save(&self, entity: Arc<dyn EntityBase>) {
        self.note_origin(entity.get_entity());
        self.entity_tracker.add_entity(&entity, self);
        self.spawn_state_of(entity.get_entity())
            .add_entity(self, entity.as_ref());

        self.entities.insert(entity.clone());
        self.record_tick_spawn(entity.get_entity().entity_id);
        self.add_pending_riders(&entity);
    }

    /// The mob counts of the region the entity is in.
    pub(crate) fn spawn_state_of(&self, entity: &Entity) -> Arc<SpawnState> {
        self.region_at(entity.chunk_pos.load())
            .spawn_state
            .load_full()
    }

    /// Records the sequential order of an entity spawned while an entity ticks.
    fn record_tick_spawn(&self, entity_id: i32) {
        if let Some(order) = order::next_entity_order() {
            self.current_region()
                .tick_spawns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((order, entity_id));
        }
    }

    /// Moves entities spawned by islands into sequential order, which is their next tick order.
    fn order_tick_spawns(&self, region: &RegionState) {
        let mut spawns = std::mem::take(
            &mut *region
                .tick_spawns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        if spawns.len() < 2 {
            return;
        }
        spawns.sort_unstable();
        self.entities
            .move_to_end(spawns.into_iter().map(|(_, entity_id)| entity_id));
    }

    /// Adds the riders a mob queued while being finalized (vanilla `addFreshEntityWithPassengers`).
    fn add_pending_riders(&self, vehicle: &Arc<dyn EntityBase>) {
        let Some(mob) = vehicle.get_mob() else {
            return;
        };
        if let Some(own_vehicle) = mob.get_mob_entity().take_pending_vehicle() {
            // Taken first so this mob mounts before the vehicle's other riders.
            let riders = own_vehicle
                .get_mob()
                .map(|vehicle| vehicle.get_mob_entity().take_pending_riders())
                .unwrap_or_default();
            // A jockey can mount a mob that is already in the world.
            let in_world = self
                .get_entity_by_id(own_vehicle.get_entity().entity_id)
                .is_some()
                || Self::add_part_of_group(&own_vehicle, CreatureSpawnReason::Mount);
            if in_world {
                own_vehicle
                    .get_entity()
                    .add_passenger(own_vehicle.clone(), vehicle.clone());
                for rider in riders {
                    if Self::add_part_of_group(&rider, CreatureSpawnReason::Jockey) {
                        own_vehicle
                            .get_entity()
                            .add_passenger(own_vehicle.clone(), rider);
                    }
                }
            }
        }
        for rider in mob.get_mob_entity().take_pending_riders() {
            if Self::add_part_of_group(&rider, CreatureSpawnReason::Jockey) {
                vehicle.get_entity().add_passenger(vehicle.clone(), rider);
            }
        }
    }

    fn add_part_of_group(entity: &Arc<dyn EntityBase>, reason: CreatureSpawnReason) -> bool {
        let world = entity.get_entity().world.load_full();
        entity.init_data_tracker();
        world.approves_spawn(entity, reason) && world.add_entity_silent(entity.clone())
    }

    /// Returns `false` when the entity limits leave no room or a plugin cancels the
    /// [`EntitySpawnEvent`].
    pub fn spawn_entity(self: &Arc<Self>, entity: Arc<dyn EntityBase>) -> bool {
        if entity.get_entity().entity_type == &EntityType::ITEM {
            let held_back = MINED_DROPS.with_borrow_mut(|drops| {
                let item = entity.clone();
                let drops = drops.as_mut().filter(|held| held.world == self.uuid);
                drops.map(|drops| {
                    drops.items.push(MinedDrop {
                        item,
                        exemptions: entity_limits::exemptions(),
                    });
                })
            });
            if held_back.is_some() {
                return true;
            }
        }
        self.spawn_entity_for(entity, CreatureSpawnReason::Default)
    }

    /// Like [`Self::spawn_entity`], telling plugins why.
    pub fn spawn_entity_for(
        self: &Arc<Self>,
        entity: Arc<dyn EntityBase>,
        reason: CreatureSpawnReason,
    ) -> bool {
        self.spawn_entity_with(entity, reason, || true)
    }

    /// Like [`Self::spawn_entity_for`], but a mob gets no equipment beyond what it has.
    pub fn spawn_entity_as_is(
        self: &Arc<Self>,
        entity: Arc<dyn EntityBase>,
        reason: CreatureSpawnReason,
    ) -> bool {
        self.admits_spawn(entity.as_ref())
            && self.approves_spawn(&entity, reason)
            && self.add_entity_silent(entity)
    }

    /// Runs the final placement check after plugin approval and before tracking the entity.
    pub(crate) fn spawn_entity_with(
        self: &Arc<Self>,
        entity: Arc<dyn EntityBase>,
        reason: CreatureSpawnReason,
        before_spawn: impl FnOnce() -> bool,
    ) -> bool {
        if !self.admits_spawn(entity.as_ref()) {
            return false;
        }
        // Before the event, because it gives a mob the equipment that plugins change.
        entity.init_data_tracker();
        if !self.approves_spawn(&entity, reason)
            || (crate::entity::vehicle::vehicle::is_vehicle(entity.get_entity().entity_type)
                && self.cancelled_by_plugin(|| VehicleCreateEvent {
                    vehicle_id: entity.get_entity().entity_id,
                    vehicle: Some(entity.clone()),
                    cancelled: false,
                }))
        {
            return false;
        }
        self.add_entity_with(entity, before_spawn)
    }

    /// Fires [`EntitySpawnEvent`] and returns whether no plugin cancelled it.
    pub(crate) fn approves_spawn(
        self: &Arc<Self>,
        entity: &Arc<dyn EntityBase>,
        reason: CreatureSpawnReason,
    ) -> bool {
        let Some(server) = self.server.upgrade() else {
            return true;
        };
        let base = entity.get_entity();
        let event = EntitySpawnEvent::new(
            base.entity_id,
            base.entity_type.id.to_string(),
            base.pos.load(),
            self.clone(),
        )
        .with_entity(entity.clone(), reason);
        !server
            .plugin_manager
            .fire_blocking(&server, event)
            .cancelled
    }

    /// Fires [`CreatureSpawnEvent`], then spawns the entity; `false` if either event is cancelled.
    ///
    /// [`CreatureSpawnEvent`]: crate::plugin::api::events::entity::creature_spawn::CreatureSpawnEvent
    pub fn spawn_creature(
        self: &Arc<Self>,
        entity: Arc<dyn EntityBase>,
        reason: CreatureSpawnReason,
        player: Option<Arc<Player>>,
    ) -> bool {
        let base = entity.get_entity();
        let mut event = crate::plugin::api::events::entity::creature_spawn::CreatureSpawnEvent::new(
            base.entity_id,
            base.entity_type.resource_name.to_string(),
            base.pos.load(),
            self.clone(),
            reason,
            player,
        );
        if let Some(server) = self.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        if event.cancelled {
            return false;
        }
        self.spawn_entity_for(entity, reason)
    }

    pub fn add_entity_silent(&self, entity: Arc<dyn EntityBase>) -> bool {
        self.add_entity_with(entity, || true)
    }

    #[expect(clippy::needless_pass_by_value)]
    fn add_entity_with(
        &self,
        entity: Arc<dyn EntityBase>,
        before_spawn: impl FnOnce() -> bool,
    ) -> bool {
        let base_entity = entity.get_entity();
        if base_entity.removed.load(Ordering::Acquire) {
            return false;
        }

        // Atomically reserve the UUID against concurrent spawns, existing entities, and online
        // players before touching `spawn_state` or `entity_tracker`. Keeping insertion into
        // `self.entities` last guarantees `remove_entity` cannot outrun tracker registration.
        let Some(pending_guard) = self.entities.try_claim_uuid(base_entity.entity_uuid, || {
            self.players
                .load()
                .iter()
                .any(|p| p.get_entity().entity_uuid == base_entity.entity_uuid)
        }) else {
            return false;
        };

        if !before_spawn() {
            return false;
        }

        // The entity stays live-only: it is written to its chunk's saved data on
        // unload (see `save_entities_by_chunk`), never at spawn, so it can't be both live and
        // serialized at once (which would double it on the next reload).
        self.note_origin(base_entity);
        self.spawn_state_of(entity.get_entity())
            .add_entity(self, entity.as_ref());
        self.entity_tracker.add_entity(&entity, self);
        self.entities.insert(entity.clone());
        drop(pending_guard);
        self.record_tick_spawn(base_entity.entity_id);
        self.add_pending_riders(&entity);
        true
    }

    pub fn remove_entity(&self, entity: &dyn EntityBase) {
        self.discard_entity(entity);
    }

    /// Returns whether this call claimed the entity's removal.
    pub(crate) fn discard_entity(&self, entity: &dyn EntityBase) -> bool {
        self.remove_entity_with_reason(entity, RemovalReason::Discarded)
    }

    pub(crate) fn remove_entity_with_reason(
        &self,
        entity: &dyn EntityBase,
        reason: RemovalReason,
    ) -> bool {
        // Entity::remove passes its base projection; retain the registered living owner.
        let registered = self.get_entity_by_id(entity.get_entity().entity_id);
        let entity = registered.as_deref().unwrap_or(entity);
        let base_entity = entity.get_entity();
        if base_entity
            .removal_reason
            .compare_exchange(None, Some(reason))
            .is_err()
        {
            return false;
        }
        entity.on_remove(reason);
        base_entity.removed.store(true, Ordering::Release);

        if let Some(vehicle) = base_entity.get_vehicle() {
            vehicle
                .get_entity()
                .remove_passenger_on_disconnect(base_entity.entity_id);
        }
        let passengers = base_entity
            .passengers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for passenger in passengers {
            let passenger_id = passenger.get_entity().entity_id;
            // A plugin may cancel the dismount, but nobody rides what is gone.
            if !base_entity.remove_passenger(passenger_id) {
                base_entity.remove_passenger_on_disconnect(passenger_id);
            }
        }

        self.spawn_state_of(base_entity).remove_entity(self, entity);
        self.entity_tracker.remove_entity(entity, self);
        self.entities.remove(base_entity.entity_id);
        if let Some(mob) = entity.get_mob() {
            mob.get_mob_entity().finish_removal(mob);
        }
        true
    }

    /// Locks the active chunks. Until the guard drops, no other chunk starts to tick.
    fn lock_active_chunks(
        &self,
    ) -> (
        std::sync::MutexGuard<'_, ActiveChunkTracker>,
        Arc<FxHashSet<Vector2<i32>>>,
    ) {
        let tracker = self
            .active_chunk_tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let active = self
            .active_chunks
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        (tracker, active)
    }

    /// Whether something ticks in the chunk: with the `active` chunks of the world, or in a tick
    /// that its region started before they changed.
    fn retain_ticking_entities(&self, pos: Vector2<i32>, active: &FxHashSet<Vector2<i32>>) -> bool {
        let ticks = |active: &FxHashSet<Vector2<i32>>| {
            active.contains(&pos)
                || (Level::in_block_ticking_range(pos, active) && self.level.is_chunk_loaded(&pos))
        };
        ticks(active) || ticks(&self.region_at(pos).settled_view().active_chunks)
    }

    pub(crate) fn entity_chunks_to_clean(&self) -> Vec<Vector2<i32>> {
        let active = self
            .active_chunks
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut chunks = self.level.clean_memory();
        chunks.retain(|pos| !self.retain_ticking_entities(*pos, &active));
        // Worldgen can spawn mobs before their entity chunk has ever been loaded.
        let mut missing = FxHashSet::default();
        for pos in self
            .entities
            .occupied_chunks(|section| self.regions.is_fully_active(section))
        {
            if !active.contains(&pos)
                && !self.level.is_chunk_loaded(&pos)
                && self.level.get_entity_chunk_sync(&pos).is_none()
                && !self.level.is_chunk_retained(&pos)
            {
                missing.insert(pos);
            }
        }
        chunks.extend(missing);
        chunks
    }

    /// Saves and unloads the entities of chunks that nobody watches any more. Waits for a save of
    /// this world, so a player must never wait for this.
    pub(crate) async fn unload_unwatched_entities(self: &Arc<Self>, mut chunks: Vec<Vector2<i32>>) {
        self.retain_active_raid_entity_chunks(&mut chunks);
        if !chunks.is_empty() {
            self.remove_entities_in_chunks(&chunks).await;
            self.level.clean_entity_chunks(&chunks);
        }
    }

    pub async fn remove_entities_in_chunks(
        self: &Arc<Self>,
        chunks: impl IntoIterator<Item = impl std::borrow::Borrow<Vector2<i32>>>,
    ) {
        // A snapshot must see the entities either in the registry or in the chunk records.
        let save_guard = self.dimension_data_save_lock.lock().await;
        let (chunks_set, entities_to_remove) = {
            let (_tracker, active) = self.lock_active_chunks();
            let chunks_set: FxHashSet<_> = chunks
                .into_iter()
                .map(|c| *c.borrow())
                .filter(|pos| {
                    !self.retain_ticking_entities(*pos, &active)
                        && !self.level.is_chunk_retained(pos)
                })
                .collect();
            let entities = self.take_entities_saved_in(&chunks_set);
            (chunks_set, entities)
        };
        if chunks_set.is_empty() {
            return;
        }

        self.save_entities_by_chunk(&entities_to_remove, chunks_set.iter().copied(), true)
            .await;
        drop(save_guard);

        for entity in entities_to_remove {
            let base = entity.get_entity();
            if self.entities.by_id(base.entity_id).is_some() {
                // It left the chunks before they were saved.
                continue;
            }
            if base.removal_reason.load() == Some(RemovalReason::UnloadedToChunk) {
                base.removed.store(true, Ordering::Release);
            }
            self.entity_tracker.remove_entity(entity.as_ref(), self);
            self.spawn_state_of(base)
                .remove_entity(self, entity.as_ref());
            if let Some(mob) = entity.get_mob() {
                mob.get_mob_entity().finish_removal(mob);
            }
        }

        for chunk_pos in &chunks_set {
            // A watcher may have activated the chunk while its entities were being saved.
            if self.level.is_chunk_watched(chunk_pos) {
                if let Some(chunk) = self.level.get_entity_chunk_sync(chunk_pos) {
                    self.activate_entity_chunk(&chunk);
                }
                continue;
            }
            // Something may have activated it since.
            let (_tracker, active) = self.lock_active_chunks();
            if self.retain_ticking_entities(*chunk_pos, &active) {
                continue;
            }
            self.level.read_chunk_sync(chunk_pos, |chunk| {
                self.sync_block_entities_to_chunk(chunk, true);
            });
        }
    }

    /// Takes the entities that are saved in these chunks out of the world.
    fn take_entities_saved_in(&self, chunks: &FxHashSet<Vector2<i32>>) -> Vec<Arc<dyn EntityBase>> {
        let saved_there = |entity: &Arc<dyn EntityBase>| {
            chunks.contains(&saving_root(entity.clone()).get_entity().chunk_pos.load())
        };
        let sections: Vec<_> = chunks
            .iter()
            .map(|pos| pumpkin_region::section_of(pos.x, pos.y))
            .collect();
        // A passenger is saved with its vehicle, but can sit across the border of the sections.
        self.entities
            .in_sections(&sections)
            .iter()
            .filter(|entity| saved_there(entity))
            .flat_map(self_and_passengers)
            .filter(saved_there)
            .filter_map(|entity| self.entities.remove(entity.get_entity().entity_id))
            .collect()
    }

    pub(crate) fn set_block_breaking(
        &self,
        from: &Entity,
        location: BlockPos,
        progress: BlockBreakingProgress,
    ) {
        let chunk_pos = location.chunk_position(); // pumpkin's BlockPos already has this method
        let (stage, bedrock_event) = match progress {
            BlockBreakingProgress::Start { stage, speed } => (
                stage,
                Some((
                    LevelEvent::BlockStartBreak,
                    bedrock_block_breaking_rate(speed),
                )),
            ),
            BlockBreakingProgress::Update { stage, speed } => (
                stage,
                speed.map(|speed| {
                    (
                        LevelEvent::BlockUpdateBreak,
                        bedrock_block_breaking_rate(speed),
                    )
                }),
            ),
            BlockBreakingProgress::Stop => (-1, Some((LevelEvent::BlockStopBreak, 0))),
        };
        let je_packet = CSetBlockDestroyStage::new(from.entity_id.into(), location, stage as i8);

        if let Some((event_id, data)) = bedrock_event {
            let be_packet = CLevelEvent {
                event_id: VarInt(event_id as i32),
                position: Vector3::new(
                    location.0.x as f32,
                    location.0.y as f32,
                    location.0.z as f32,
                ),
                data: VarInt(data),
            };

            if let Some(player) = self.get_player_by_uuid(from.entity_uuid)
                && let ClientPlatform::Bedrock(client) = player.client.as_ref()
                && let Ok(packet_data) = client.serialize_packet(&be_packet)
            {
                client.try_enqueue_packet(packet_data);
            }

            self.broadcast_to_chunk_except_editioned(
                chunk_pos,
                &[from.entity_uuid],
                &je_packet,
                &be_packet,
            );
        } else {
            self.broadcast_to_chunk_except(chunk_pos, &[from.entity_uuid], &je_packet);
        }
    }

    pub fn set_block_state(
        self: &Arc<Self>,
        position: &BlockPos,
        block_state_id: BlockStateId,
        flags: BlockFlags,
    ) -> BlockStateId {
        if !self.is_in_build_limit(*position) {
            return Block::AIR.default_state.id;
        }
        let replaced_block_state_id = self
            .write_block_state_if(position, block_state_id, |_| true)
            .unwrap_or(BlockChange {
                previous: Block::AIR.default_state.id,
                outgoing_entity: None,
            });
        self.on_block_state_set(position, replaced_block_state_id, block_state_id, flags)
    }

    /// Defers block entity removal and shape updates until every summon cell is cleared.
    pub(crate) fn clear_summon_blocks(
        self: &Arc<Self>,
        cells: &[(BlockPos, BlockStateId)],
    ) -> bool {
        // Competing summons must claim the same solid cell first, regardless of orientation.
        let mut ordered = cells.to_vec();
        ordered.sort_unstable_by_key(|(pos, _)| (pos.0.x, pos.0.y, pos.0.z));
        let air = BlockStateId::AIR;
        let mut changes: Vec<(BlockPos, BlockChange)> = Vec::with_capacity(ordered.len());
        for (pos, expected) in ordered {
            let Some(change) = self.write_block_state_if(&pos, air, |state| state == expected)
            else {
                // No callbacks have run. Leave any intervening placement alone.
                for (pos, change) in changes {
                    self.write_block_state_if(&pos, change.previous, |state| state == air);
                }
                return false;
            };
            changes.push((pos, change));
        }
        // A shape update can run plugins that place a new block entity in a cleared cell.
        let flags = BlockFlags::NOTIFY_LISTENERS;
        for (pos, change) in changes {
            self.on_block_state_set(&pos, change, air, flags | BlockFlags::UPDATE_KNOWN_SHAPE);
        }
        for &(pos, previous) in cells {
            if previous != air && self.get_block_state_id_if_loaded(&pos) == Some(air) {
                self.update_block_neighbors(&pos, previous, air, flags);
            }
        }
        true
    }

    /// `set_block_state`, but only when `condition` accepts the current state. The check and
    /// the write are atomic, so a block another task placed in between is never overwritten.
    /// Returns the replaced state, or `None` when nothing was written.
    pub fn set_block_state_if(
        self: &Arc<Self>,
        position: &BlockPos,
        block_state_id: BlockStateId,
        flags: BlockFlags,
        condition: impl Fn(BlockStateId) -> bool,
    ) -> Option<BlockStateId> {
        if !self.is_in_build_limit(*position) {
            return None;
        }
        let replaced_block_state_id =
            self.write_block_state_if(position, block_state_id, condition)?;
        Some(self.on_block_state_set(position, replaced_block_state_id, block_state_id, flags))
    }

    /// Puts the block of a player there, with its block entity, and tells nobody yet.
    /// [`Self::announce_placed_block`] does that, unless [`Self::take_placed_block_back`] is called.
    /// Returns whether `replaced` was still there.
    pub(crate) fn put_placed_block(
        self: &Arc<Self>,
        position: &BlockPos,
        replaced: BlockStateId,
        placed: BlockStateId,
    ) -> bool {
        self.set_block_state_if(position, placed, SILENT_PLACEMENT, |current| {
            current == replaced && current != placed
        })
        .is_some()
    }

    /// Does nothing if there is another block by now. Its state may be another one, because the
    /// neighbours change it.
    pub(crate) fn take_placed_block_back(
        self: &Arc<Self>,
        position: &BlockPos,
        replaced: BlockStateId,
    ) {
        // The clients may have been told of what a listener has put there.
        self.set_block_state(
            position,
            replaced,
            SILENT_PLACEMENT | BlockFlags::NOTIFY_LISTENERS,
        );
    }

    pub(crate) fn announce_placed_block(
        self: &Arc<Self>,
        position: &BlockPos,
        replaced: BlockStateId,
        placed: BlockStateId,
    ) {
        let change = BlockChange {
            previous: replaced,
            outgoing_entity: None,
        };
        self.on_block_state_set(position, change, placed, BlockFlags::NOTIFY_ALL);
    }

    /// Replaces the moving block at `position` with the state from `final_state` and removes its
    /// block entity in the same chunk access. If the chunk unloads first, both stay saved and
    /// the move finishes after the reload. Returns whether the block was replaced.
    pub(crate) fn finish_moving_block(
        self: &Arc<Self>,
        position: &BlockPos,
        flags: BlockFlags,
        final_state: impl FnOnce() -> BlockStateId,
    ) -> bool {
        let is_moving = |id: BlockStateId| id.to_block() == &Block::MOVING_PISTON;
        let Some(current) = self.get_block_state_id_if_loaded(position) else {
            return false;
        };
        let state = is_moving(current).then(final_state);
        // Only a broken save moves a moving block. Without a block change the write below
        // would keep its entity.
        if state.is_none_or(is_moving) {
            self.remove_block_entity(position);
        }
        let Some(state) = state else {
            return false;
        };
        self.set_block_state_if(position, state, flags, is_moving)
            .is_some()
    }

    /// Writes the state into the loaded chunk
    fn write_block_state_if(
        &self,
        position: &BlockPos,
        block_state_id: BlockStateId,
        condition: impl Fn(BlockStateId) -> bool,
    ) -> Option<BlockChange> {
        self.write_block_state_checked(position, block_state_id, condition, |_| true, false)
    }

    /// Takes the block out of the world together with its block entity, so only one of several
    /// breakers gets its drops. The caller finishes with [`Self::on_block_state_set`].
    fn claim_block(
        &self,
        position: &BlockPos,
        expected: BlockStateId,
        replacement: BlockStateId,
    ) -> Option<BlockChange> {
        if expected.to_block().has_block_entity() {
            // A saved one only gets its world when it goes live.
            self.get_block_entity(position);
        }
        self.write_block_state_checked(position, replacement, |id| id == expected, |_| true, true)
    }

    fn write_block_state_checked(
        &self,
        position: &BlockPos,
        block_state_id: BlockStateId,
        condition: impl Fn(BlockStateId) -> bool,
        matches_heart: impl Fn(Option<&Arc<dyn BlockEntity>>) -> bool,
        detach: bool,
    ) -> Option<BlockChange> {
        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        let change = self
            .level
            .read_chunk_sync(&chunk_coordinate, |chunk| {
                let mut outgoing_entity = None;
                let replaced_block_state_id = chunk.set_block_absolute_y_if(
                    relative.x as usize,
                    relative.y,
                    relative.z as usize,
                    block_state_id,
                    |old| {
                        if !condition(old) {
                            return false;
                        }
                        let old_block = old.to_block();
                        let new_block = block_state_id.to_block();
                        // A later placement can install another entity of the same type
                        // before the callbacks run. Claim the outgoing one with the write.
                        if old_block != new_block
                            && ((detach && old_block.has_block_entity())
                                || detach_before_callbacks(old_block, new_block))
                            && !self
                                .block_registry
                                .get_pumpkin_block(new_block.id)
                                .is_some_and(|block| {
                                    block.should_changed_state_keep_block_entity(old_block)
                                })
                        {
                            let mut pending = chunk
                                .pending_block_entities
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let mut live = self.block_entities.get_mut(&chunk_coordinate);
                            if !matches_heart(
                                live.as_ref().and_then(|entities| entities.get(position)),
                            ) {
                                return false;
                            }
                            let saved = pending.remove(position);
                            let removed =
                                live.as_mut().and_then(|entities| entities.remove(position));
                            if let Some(ref entity) = removed
                                && entity.is_ticking()
                            {
                                self.untrack_ticking_block_entity(chunk_coordinate, position);
                            }
                            drop(live);
                            if removed.is_some() {
                                self.block_entities
                                    .remove_if(&chunk_coordinate, |_, entities| {
                                        entities.is_empty()
                                    });
                            }
                            outgoing_entity =
                                removed.or_else(|| saved.as_ref().and_then(block_entity_from_nbt));
                            self.custom_block_entity_data.remove(position);
                        }
                        true
                    },
                )?;
                // Mark chunk dirty if it isn't already
                if replaced_block_state_id != block_state_id && !chunk.is_dirty() {
                    chunk.mark_dirty(true);
                }
                Some(BlockChange {
                    previous: replaced_block_state_id,
                    outgoing_entity,
                })
            })
            .flatten();
        if let Some(change) = &change {
            CHANGES.with_borrow_mut(|changes| {
                if let Some(changes) = changes {
                    changes.blocks.push(ChangedBlock {
                        position: *position,
                        old: change.previous,
                        new: block_state_id,
                    });
                }
            });
        }
        change
    }

    /// Runs `work` and returns the blocks that it has changed on this thread. The items that it
    /// drops are up to the caller.
    pub(crate) fn recording_changes<R>(work: impl FnOnce() -> R) -> (R, RecordedChanges) {
        let _outer = OuterChanges(CHANGES.replace(Some(RecordedChanges::default())));
        let result = work();
        (result, CHANGES.take().unwrap_or_default())
    }

    /// Adds changes to an outer [`Self::recording_changes`], if there is one.
    pub(crate) fn record_changes(changes: Vec<ChangedBlock>) {
        CHANGES.with_borrow_mut(|outer| {
            if let Some(outer) = outer {
                outer.blocks.extend(changes);
            }
        });
    }

    /// Lets an outer [`Self::recording_changes`] know that plugins were against a part of it.
    pub(crate) fn record_refusal() {
        CHANGES.with_borrow_mut(|outer| {
            if let Some(outer) = outer {
                outer.refused = true;
            }
        });
    }

    /// Undoes changes, except where there is another block by now, and tells nobody.
    pub(crate) fn take_changes_back(self: &Arc<Self>, changes: &[ChangedBlock]) {
        let outer = CHANGES.take();
        for change in changes.iter().rev() {
            self.set_block_state_if(&change.position, change.old, SILENT_PLACEMENT, |current| {
                current == change.new
            });
        }
        CHANGES.set(outer);
    }

    /// Does the changes again that [`Self::take_changes_back`] has undone, and tells nobody.
    pub(crate) fn make_changes_again(self: &Arc<Self>, changes: &[ChangedBlock]) {
        let outer = CHANGES.take();
        for change in changes {
            self.set_block_state_if(&change.position, change.new, SILENT_PLACEMENT, |current| {
                current == change.old
            });
        }
        CHANGES.set(outer);
    }

    /// Tells the clients that changes are undone.
    pub(crate) fn send_changes_back(&self, changes: &[ChangedBlock]) {
        for change in changes {
            if let Some(current) = self.get_block_state_id_if_loaded(&change.position) {
                self.send_block_updated(&change.position, change.new, current);
            }
        }
    }

    /// Everything `set_block_state` does after the chunk write: callbacks, neighbour updates,
    /// client sync, POI and lighting.
    fn update_poi(
        &self,
        position: &BlockPos,
        old_state_id: BlockStateId,
        new_state_id: BlockStateId,
    ) {
        let old = PoiType::from_state_id(old_state_id.as_u16());
        let new = PoiType::from_state_id(new_state_id.as_u16());
        if old == new {
            return;
        }
        let mut poi = self
            .portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if old.is_some() {
            poi.remove(position);
        }
        if let Some(poi_type) = new {
            poi.add_poi(*position, poi_type);
        }
    }

    fn drop_block_entity_contents(
        self: &Arc<Self>,
        entity: &Arc<dyn BlockEntity>,
        position: &BlockPos,
        replaced: BlockStateId,
    ) {
        let _exempt = ExemptionScope::enter(Exemption::Items);
        entity.pre_remove_side_effects(self, replaced);
        crate::block::blocks::chests::unpack_loot_table(self, entity.as_ref(), None);
        entity.clone().on_block_replaced(self, position);
    }

    fn on_block_state_set(
        self: &Arc<Self>,
        position: &BlockPos,
        change: BlockChange,
        mut block_state_id: BlockStateId,
        flags: BlockFlags,
    ) -> BlockStateId {
        let replaced_block_state_id = change.previous;
        if change
            .outgoing_entity
            .as_deref()
            .is_some_and(MovingBlocks::is_moving_block)
        {
            self.moving_blocks.untrack(position);
        }
        if !flags.contains(BlockFlags::FORCE_STATE) && replaced_block_state_id == block_state_id {
            return block_state_id;
        }

        let old_block = Block::from_state_id(replaced_block_state_id);
        let new_block = Block::from_state_id(block_state_id);
        let is_new_block = old_block != new_block;
        let block_moved = flags.contains(BlockFlags::MOVED);

        if let Some(entity) = change.outgoing_entity {
            if !flags.contains(BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK) {
                self.drop_block_entity_contents(&entity, position, replaced_block_state_id);
            }
            entity.set_removed(self);
            let Some(current) = self.get_block_state_id_if_loaded(position) else {
                return replaced_block_state_id;
            };
            if current.to_block() != new_block
                || (new_block.has_block_entity() && self.get_block_entity(position).is_some())
            {
                // The nested write only saw the intermediate state, not the departing block entity.
                if flags.contains(BlockFlags::NOTIFY_LISTENERS) {
                    self.send_block_updated(position, replaced_block_state_id, current);
                }
                self.update_block_neighbors(position, replaced_block_state_id, current, flags);
                self.update_block_lighting(position, replaced_block_state_id, current);
                if flags.contains(BlockFlags::NOTIFY_NEIGHBORS) || block_moved {
                    self.update_neighbour_for_output_signal(position, old_block);
                }
                return replaced_block_state_id;
            }
            // A same-block update skips placement, so finish it with the latest state.
            block_state_id = current;
        }
        if is_new_block
            && old_block.has_block_entity()
            && !detach_before_callbacks(old_block, new_block)
            && let Some(entity) = self.get_block_entity(position)
        {
            if !flags.contains(BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK) {
                self.drop_block_entity_contents(&entity, position, replaced_block_state_id);
            }
            self.remove_block_entity(position);
        }

        if is_new_block && (flags.contains(BlockFlags::NOTIFY_NEIGHBORS) || block_moved) {
            self.block_registry.on_state_replaced(
                self,
                old_block,
                position,
                replaced_block_state_id,
                block_moved,
                flags,
            );
        }

        if !flags.contains(BlockFlags::SKIP_BLOCK_ADDED_CALLBACK) && is_new_block {
            self.on_block_placed(
                position,
                new_block,
                block_state_id,
                replaced_block_state_id,
                block_moved,
            );
        } else if flags.contains(BlockFlags::SKIP_BLOCK_ADDED_CALLBACK)
            && is_new_block
            && new_block.has_block_entity()
            && self.get_block_entity(position).is_none()
            && let Some(entity) =
                crate::block::entities::create_block_entity_for_state(block_state_id, *position)
        {
            self.add_block_entity(entity);
        }

        // Level.java setBlock
        if self.get_block_state_id(position) == block_state_id {
            if flags.contains(BlockFlags::NOTIFY_LISTENERS) {
                self.send_block_updated(position, replaced_block_state_id, block_state_id);
            }

            self.update_block_neighbors(position, replaced_block_state_id, block_state_id, flags);
            self.update_poi(position, replaced_block_state_id, block_state_id);
        }

        self.update_block_lighting(position, replaced_block_state_id, block_state_id);
        replaced_block_state_id
    }

    fn update_block_lighting(
        &self,
        position: &BlockPos,
        previous: BlockStateId,
        current: BlockStateId,
    ) {
        // Redstone re-routing, fences connecting, leaves updating their distance: most
        // block changes leave every light property alone and never reach the engine.
        let old_state = previous.to_state();
        let new_state = current.to_state();
        if pumpkin_world::lighting::LightEngine::has_different_light_properties(
            old_state, new_state,
        ) {
            self.level.light_engine.update_lighting_at(*position);
        }
    }

    /// Runs the placed callbacks for a block and its fluid, like vanilla `BlockState.onPlace`.
    pub(crate) fn on_block_placed(
        self: &Arc<Self>,
        position: &BlockPos,
        new_block: &Block,
        block_state_id: BlockStateId,
        replaced_block_state_id: BlockStateId,
        moved: bool,
    ) {
        self.block_registry.on_placed(
            self,
            new_block,
            block_state_id,
            position,
            replaced_block_state_id,
            moved,
        );
        let new_fluid = self.get_fluid(position);
        self.block_registry.on_placed_fluid(
            self,
            new_fluid,
            block_state_id,
            position,
            replaced_block_state_id,
            moved,
        );
    }

    pub fn break_block(
        self: &Arc<Self>,
        position: &BlockPos,
        cause: Option<&Arc<Player>>,
        flags: BlockFlags,
    ) -> Option<BlockStateId> {
        self.break_block_inner(position, cause, flags, None, None, None)
    }

    /// Direct player mining, excluding secondary breaks such as the other half of a door.
    pub(crate) fn mine_block(
        self: &Arc<Self>,
        position: &BlockPos,
        player: &Arc<Player>,
        flags: BlockFlags,
        tool: &ItemStack,
    ) -> Option<BlockStateId> {
        self.break_block_inner(
            position,
            Some(player),
            flags,
            None,
            Some(player.as_ref()),
            Some(tool),
        )
    }

    /// Breaks a block on behalf of a non-player only if it still matches the
    /// expected state after the break event. Loot requires a successful write.
    pub(crate) fn break_block_if_state(
        self: &Arc<Self>,
        position: &BlockPos,
        expected: BlockStateId,
        flags: BlockFlags,
        breaker: Option<&dyn EntityBase>,
    ) -> Option<BlockStateId> {
        if !self.is_in_build_limit(*position) {
            return None;
        }
        self.break_block_inner(position, None, flags, Some(expected), breaker, None)
    }

    fn reject_protected_break(&self, cause: Option<&Arc<Player>>, position: &BlockPos) -> bool {
        if let Some(player) = cause
            && self.is_in_spawn_protection(player, position)
        {
            player.send_system_message(&TextComponent::translate_cross(
                pumpkin_data::translation::java::BUILD_SPAWN_PROTECTION,
                pumpkin_data::translation::java::BUILD_SPAWN_PROTECTION,
                [TextComponent::text(player.gameprofile.name.clone())],
            ));
            return true;
        }

        false
    }

    fn player_will_destroy(
        self: &Arc<Self>,
        position: &BlockPos,
        broken_block: &'static Block,
        broken_block_state: &'static BlockState,
        cause: Option<&Arc<Player>>,
        mining: bool,
    ) -> Option<&'static BlockState> {
        let broken_block_state =
            crate::block::blocks::decorated_pot::DecoratedPotBlock::player_will_destroy(
                self,
                position,
                broken_block,
                broken_block_state,
                cause,
            );
        let broken_block_state = cause
            .filter(|_| mining)
            .map_or(broken_block_state, |player| {
                TripwireBlock::player_will_destroy(self, position, broken_block_state, player)
            });

        // Block.playerWillDestroy runs after the break veto and before removal.
        if let Some(player) = cause.filter(|_| mining) {
            self.emit_game_event_with_context(
                pumpkin_data::game_event::GameEvent::BlockDestroy.name(),
                position.to_centered_f64(),
                &game_event::GameEventContext::new(Some(player.as_ref()), Some(broken_block_state)),
            );
            if self.get_block_state_id(position) != broken_block_state.id
                || !Arc::ptr_eq(&player.world(), self)
            {
                return None;
            }
        }
        Some(broken_block_state)
    }

    #[expect(clippy::too_many_lines)]
    fn break_block_inner(
        self: &Arc<Self>,
        position: &BlockPos,
        cause: Option<&Arc<Player>>,
        flags: BlockFlags,
        expected: Option<BlockStateId>,
        breaker: Option<&dyn EntityBase>,
        mining_tool: Option<&ItemStack>,
    ) -> Option<BlockStateId> {
        if self.reject_protected_break(cause, position) {
            return None;
        }

        let (broken_block, broken_block_state) = self.get_block_and_state(position);
        if broken_block_state.is_air() || expected.is_some_and(|id| id != broken_block_state.id) {
            return None;
        }

        let mut flags = flags;
        let heart = if broken_block == &Block::CREAKING_HEART {
            match self.get_block_entity_if_chunk_loaded(position) {
                BlockEntityLookup::Loaded(heart) => heart,
                BlockEntityLookup::Unloaded => return None,
            }
        } else {
            None
        };
        let state_id = broken_block_state.id;
        let had_drops = !flags.contains(BlockFlags::SKIP_DROPS);
        let (experience, is_empty) = self.fire_block_break_event(
            position,
            broken_block,
            state_id,
            cause,
            mining_tool,
            &mut flags,
        )?;
        let is_forbidden = had_drops && flags.contains(BlockFlags::SKIP_DROPS);
        let refused_drops = is_empty.then(|| {
            let mut drops = MinedDrops::hold(self, position);
            drops.is_refused = true;
            drops
        });
        let mined_drops = cause
            .filter(|_| mining_tool.is_some() && !is_forbidden && !is_empty)
            .filter(|_| self.asks_about_mined_drops())
            .map(|player| (MinedDrops::hold(self, position), player));
        let state = self.player_will_destroy(
            position,
            broken_block,
            broken_block_state,
            cause,
            mining_tool.is_some(),
        )?;
        let infested = broken_block.id.host_by_infested().is_some();
        let tool = mining_tool
            .cloned()
            .or_else(|| cause.map(|player| player.inventory().held_item()));
        let drops = !flags.contains(BlockFlags::SKIP_DROPS);
        let release = infested && drops && !cause.is_some_and(|player| player.is_creative());
        let params =
            self.break_loot_params(position, state, tool.clone(), breaker, cause.is_some());
        let player = cause.filter(|player| !player.is_creative());
        let evacuating_player = player.filter(|_| {
            tool.as_ref()
                .is_some_and(|tool| BeehiveBlock::releases_bees_when_mined(broken_block, tool))
        });
        let source = breaker.filter(|_| drops);
        if !BeehiveBlock::evacuate_for_drop(self, position, state_id, source, evacuating_player) {
            return None;
        }
        // Level.destroyBlock rolls against the live block. Player mining rolls after removal.
        let mut rolled = (infested && cause.is_none() && drops)
            .then(|| crate::block::roll_loot(self, broken_block, &params));
        let block_entity = cause
            .filter(|player| !player.is_creative())
            .filter(|_| broken_block != &Block::CREAKING_HEART && broken_block.has_block_entity())
            .and_then(|player| {
                self.get_block_entity(position)
                    .map(|entity| (player, entity))
            });
        let creative_beehive_drop = if drops && cause.is_some_and(|player| player.is_creative()) {
            BeehiveBlock::creative_drop_stack(self, position, broken_block, state.id)
        } else {
            None
        };
        let drops = drops && creative_beehive_drop.is_none();
        let replacement = Fluid::fluid_state_of(state.id).1.block_state_id;
        let mut claimed = None;
        // Publish the removal before a drop listener can refill a hive or replace the air.
        let removed = if broken_block == &Block::CREAKING_HEART {
            Some(self.remove_creaking_heart(position, state_id, flags, heart.as_ref(), |entity| {
                if let Some(player) = cause {
                    crate::block::blocks::creaking_heart::CreakingHeartBlock::player_will_destroy(
                        self, position, entity, player, experience,
                    );
                }
            })?)
        } else if infested || evacuating_player.is_some() {
            Some(self.remove_block_before_loot(position, state.id, flags)?)
        } else {
            // A pot's sherds come from the block entity, which leaves with the block.
            rolled = drops.then(|| crate::block::roll_loot(self, broken_block, &params));
            claimed = Some(self.claim_block(position, state.id, replacement)?);
            None
        };

        if drops {
            let entity = claimed
                .as_ref()
                .and_then(|change| change.outgoing_entity.as_deref());
            let items =
                rolled.unwrap_or_else(|| crate::block::roll_loot(self, broken_block, &params));
            crate::block::drop_rolled_loot(
                self,
                broken_block,
                position,
                mining_tool.is_none(),
                &params,
                entity,
                items,
            );
        }

        let (broken_state_id, new_state_id) = if let Some(change) = claimed {
            let broken = self.on_block_state_set(position, change, replacement, flags);
            (broken, replacement)
        } else {
            removed?
        };
        if let Some(stack) = creative_beehive_drop {
            self.drop_creative_hive(position, stack);
        }
        if release {
            let spawn_tool = tool.as_ref().unwrap_or(ItemStack::EMPTY);
            InfestedBlock::spawn_after_break(self, position, spawn_tool);
        }
        if let Some((player, entity)) = block_entity
            && let Some(tool) = tool
        {
            entity.on_player_destroyed(self, broken_state_id, player, &tool);
        }
        self.notify_block_broken(position, broken_state_id, new_state_id, cause);
        if let Some(player) = cause.filter(|_| mining_tool.is_some())
            && let Some(server) = self.server.upgrade()
        {
            // Completes the block (other door half...) even if an event moved the player.
            let (block, state) = BlockState::from_id_with_block(broken_state_id);
            self.block_registry
                .broken(self, block, player, position, &server, state);
        }
        // What a plugin puts in the place of the block stays, so nothing else comes after it.
        drop(refused_drops);
        if let Some((drops, player)) = mined_drops {
            drops.ask(player, position, state_id);
        }
        // The heart drops its experience itself.
        if broken_block != &Block::CREAKING_HEART {
            crate::block::drop_experience(self, position, experience, true);
        }
        Some(broken_state_id)
    }

    fn asks_about_mined_drops(&self) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| server.plugin_manager.has_handlers::<BlockDropItemEvent>())
    }

    /// Spawns an item that a player has got out of a block, unless a plugin is against it.
    pub(crate) fn spawn_mined_item(
        self: &Arc<Self>,
        player: &Arc<Player>,
        position: &BlockPos,
        state: BlockStateId,
        item: Arc<ItemEntity>,
    ) {
        let drops = self
            .asks_about_mined_drops()
            .then(|| MinedDrops::hold(self, position));
        self.spawn_entity(item);
        if let Some(drops) = drops {
            drops.ask(player, position, state);
        }
    }

    /// Whether this thread asks the plugins about all items of a block at once.
    pub(crate) fn holds_drops_back(&self) -> bool {
        MINED_DROPS.with_borrow(|held| held.as_ref().is_some_and(|held| held.world == self.uuid))
    }

    fn drop_creative_hive(self: &Arc<Self>, position: &BlockPos, stack: ItemStack) {
        // The stack already owns the outgoing hive's components.
        for item in crate::block::fire_block_drop_event(self, position, vec![stack]) {
            self.spawn_item_at(position.to_f64(), item);
        }
    }

    fn break_loot_params<'a>(
        &'a self,
        position: &BlockPos,
        broken_block_state: &'static BlockState,
        tool: Option<ItemStack>,
        breaker: Option<&'a dyn EntityBase>,
        player_break: bool,
    ) -> loot::LootContextParameters<'a> {
        loot::LootContextParameters {
            world: Some(self),
            tool: tool.filter(|item| !item.is_empty()),
            block_state: Some(broken_block_state),
            position: Some(if breaker.is_some() {
                position.to_centered_f64()
            } else {
                position.to_f64()
            }),
            this_entity: breaker,
            killed_by_player: Some(player_break),
            ..Default::default()
        }
    }

    pub(crate) fn remove_creaking_heart(
        self: &Arc<Self>,
        position: &BlockPos,
        expected: BlockStateId,
        flags: BlockFlags,
        heart: Option<&Arc<dyn BlockEntity>>,
        on_removed: impl FnOnce(&dyn BlockEntity),
    ) -> Option<(BlockStateId, BlockStateId)> {
        let replacement = Fluid::fluid_state_of(expected).1.block_state_id;
        let change = self.write_block_state_checked(
            position,
            replacement,
            |id| id == expected,
            |live| match (heart, live) {
                (Some(expected), Some(current)) => Arc::ptr_eq(expected, current),
                (None, None) => true,
                _ => false,
            },
            false,
        )?;
        // A death or drop listener can place a new heart, even with the same state.
        if let Some(entity) = change.outgoing_entity.as_deref() {
            on_removed(entity);
        }
        Some((
            self.on_block_state_set(position, change, replacement, flags),
            replacement,
        ))
    }

    fn remove_block_before_loot(
        self: &Arc<Self>,
        position: &BlockPos,
        expected: BlockStateId,
        flags: BlockFlags,
    ) -> Option<(BlockStateId, BlockStateId)> {
        let replacement = Fluid::fluid_state_of(expected).1.block_state_id;
        let previous =
            self.set_block_state_if(position, replacement, flags, |id| id == expected)?;
        Some((previous, replacement))
    }

    /// The experience, and whether nothing at all may drop. `None`: the block stays.
    fn fire_block_break_event(
        self: &Arc<Self>,
        position: &BlockPos,
        broken_block: &'static Block,
        state: BlockStateId,
        cause: Option<&Arc<Player>>,
        mining_tool: Option<&ItemStack>,
        flags: &mut BlockFlags,
    ) -> Option<(u32, bool)> {
        // The flag says that the player has the wrong tool or is creative.
        let mined = mining_tool.filter(|_| !flags.contains(BlockFlags::SKIP_DROPS));
        if flags.contains(BlockFlags::SKIP_DROPS)
            && cause.is_some_and(|p| p.gamemode.load() == pumpkin_util::GameMode::Creative)
            && (self
                .get_block_entity(position)
                .is_some_and(|entity| entity.drops_for_creative_player())
                || BeehiveBlock::creative_drop_stack(self, position, broken_block, state).is_some())
        {
            flags.remove(BlockFlags::SKIP_DROPS);
        }

        let mut event = BlockBreakEvent::new(
            self.clone(),
            cause.cloned(),
            broken_block,
            *position,
            match cause {
                Some(player) if broken_block == &Block::CREAKING_HEART => {
                    crate::block::blocks::creaking_heart::CreakingHeartBlock::break_experience(
                        self, state, player,
                    )
                }
                _ => mined.map_or(0, |tool| {
                    crate::block::roll_experience(broken_block, Some(tool))
                }),
            },
            !flags.contains(BlockFlags::SKIP_DROPS),
        );
        if let Some(server) = self.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        // handlers may also replace the block or move the player
        if event.cancelled
            || self.get_block_state_id(position) != state
            || cause.is_some_and(|player| !Arc::ptr_eq(&player.world(), self))
        {
            return None;
        }
        if event.drop {
            flags.remove(BlockFlags::SKIP_DROPS);
        } else {
            flags.insert(BlockFlags::SKIP_DROPS);
        }
        Some((event.exp, !event.drop_contents))
    }

    fn destroy_particles_event(block: &Block) -> WorldEvent {
        if block == &Block::STRAW_BED {
            WorldEvent::ParticlesDestroyBlock
        } else {
            WorldEvent::ParticlesAndSoundDestroyBlock
        }
    }

    fn notify_block_broken(
        self: &Arc<Self>,
        position: &BlockPos,
        broken_state_id: BlockStateId,
        new_state_id: BlockStateId,
        cause: Option<&Arc<Player>>,
    ) {
        let broken_block = Block::from_state_id(broken_state_id);
        if !broken_block.is_air() && broken_state_id != new_state_id {
            let event = if cause.is_some() {
                WorldEvent::ParticlesAndSoundDestroyBlock
            } else {
                Self::destroy_particles_event(broken_block)
            };
            // Java predicts its own break effect; Bedrock needs the server event.
            self.sync_world_event_from(
                cause.map(AsRef::as_ref),
                event,
                *position,
                broken_state_id.as_u16().into(),
            );
            let be_packet = CLevelEvent {
                event_id: VarInt(LevelEvent::ParticlesDestroyBlock as i32),
                position: position.to_centered_f64().to_f32_lossy(),
                data: VarInt(BlockState::to_be_network_id(broken_state_id) as i32),
            };
            self.broadcast_to_chunk_bedrock(position.chunk_position(), &be_packet);
        }
        if broken_state_id != new_state_id {
            crate::entity::mob::piglin_ai::PiglinAi::on_guarded_block_broken(
                self,
                broken_block,
                cause,
            );
        }
    }

    #[must_use]
    pub fn get_block_drops(
        self: &Arc<Self>,
        position: &BlockPos,
        tool: Option<ItemStack>,
        entity: Option<&dyn EntityBase>,
    ) -> Vec<ItemStack> {
        let (block, state) = self.get_block_and_state(position);
        if state.is_air() {
            return Vec::new();
        }
        if state.tool_required()
            && !tool
                .as_ref()
                .is_some_and(|stack| stack.is_correct_for_drops(block))
        {
            return Vec::new();
        }
        let Some(loot_table) = block.loot_table.and_then(|key| self.get_loot_table(key)) else {
            return Vec::new();
        };
        let seed: i64 = rand::random();
        let params = crate::world::loot::LootContextParameters {
            world: Some(self),
            tool: Some(tool.unwrap_or_else(|| ItemStack::EMPTY.clone())),
            block_state: Some(state),
            position: Some(position.to_f64()),
            this_entity: entity,
            ..Default::default()
        };
        let mut items = crate::world::loot::generate_loot_from_handle(&loot_table, seed, &params);
        let tool_for_components = params.tool.as_ref();
        if !items.is_empty()
            && let Some(block_entity) = self.get_block_entity(position)
        {
            for stack in &mut items {
                if block_entity.is_loot_item(block, stack) {
                    block_entity.collect_loot_components(stack, tool_for_components);
                }
            }
        }
        items
    }

    pub fn break_block_naturally(
        self: &Arc<Self>,
        position: &BlockPos,
        tool: Option<ItemStack>,
        trigger_effect: bool,
        mut flags: BlockFlags,
    ) -> bool {
        let (broken_block, broken_block_state) = self.get_block_and_state(position);
        if broken_block_state.is_air() {
            return false;
        }

        let infested = broken_block.id.host_by_infested().is_some();
        let can_harvest = !broken_block_state.tool_required()
            || tool
                .as_ref()
                .is_none_or(|stack| stack.is_correct_for_drops(broken_block));
        let claims_drops = !flags.contains(BlockFlags::SKIP_DROPS) && can_harvest;
        // Copied first: the loot context below takes `tool`.
        let spawn_tool = (infested && claims_drops)
            .then(|| tool.clone().unwrap_or_else(|| ItemStack::EMPTY.clone()));

        let params = loot::LootContextParameters {
            world: Some(self),
            tool: tool.filter(|item| !item.is_empty()),
            block_state: Some(broken_block_state),
            position: Some(position.to_f64()),
            ..Default::default()
        };
        let items = claims_drops.then(|| crate::block::roll_loot(self, broken_block, &params));
        flags.insert(BlockFlags::SKIP_DROPS);
        let broken_state_id = broken_block_state.id;
        let new_state_id = Fluid::fluid_state_of(broken_state_id).1.block_state_id;
        let mut claimed = None;
        let removed = if infested {
            self.remove_block_before_loot(position, broken_state_id, flags)
                .is_some()
        } else {
            claimed = self.claim_block(position, broken_state_id, new_state_id);
            claimed.is_some()
        };
        if !removed {
            return false;
        }

        if let Some(items) = items {
            let entity = claimed
                .as_ref()
                .and_then(|change| change.outgoing_entity.as_deref());
            crate::block::drop_rolled_loot(
                self,
                broken_block,
                position,
                true,
                &params,
                entity,
                items,
            );
        }
        if let Some(change) = claimed {
            self.on_block_state_set(position, change, new_state_id, flags);
        }
        if let Some(spawn_tool) = spawn_tool {
            InfestedBlock::spawn_after_break(self, position, &spawn_tool);
        }
        let broken_block = Block::from_state_id(broken_state_id);
        if trigger_effect && !broken_block.is_air() && broken_state_id != new_state_id {
            let je_packet = CWorldEvent::new(
                Self::destroy_particles_event(broken_block) as i32,
                *position,
                broken_state_id.as_u16().into(),
                false,
            );
            let be_packet = CLevelEvent {
                event_id: VarInt(LevelEvent::ParticlesDestroyBlock as i32),
                position: position.to_centered_f64().to_f32_lossy(),
                data: VarInt(BlockState::to_be_network_id(broken_state_id) as i32),
            };
            self.broadcast_to_chunk_editioned(position.chunk_position(), &je_packet, &be_packet);
        }

        broken_state_id != new_state_id || !broken_block.is_air()
    }

    #[must_use]
    pub const fn environment_attributes(&self) -> EnvironmentAttributes<'_> {
        EnvironmentAttributes::new(self)
    }

    #[must_use]
    pub fn get_sky_darken(&self) -> i32 {
        let sky_light_level = self.environment_attributes().get_dimension_value_f32(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplaySkyLightLevel,
        );
        (15.0 - sky_light_level).clamp(0.0, 15.0) as i32
    }

    #[must_use]
    pub fn is_bright_outside(&self) -> bool {
        !self.dimension.has_fixed_time && self.get_sky_darken() < 4
    }

    #[must_use]
    pub fn is_dark_outside(&self) -> bool {
        !self.dimension.has_fixed_time && !self.is_bright_outside()
    }

    /// Checks if daylight burns undead monsters (`EnvironmentAttributes.MONSTERS_BURN`).
    #[must_use]
    pub fn monsters_burn(&self, pos: &BlockPos) -> bool {
        self.environment_attributes().get_value_bool(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayMonstersBurn,
            pos,
        )
    }

    /// Checks if water evaporates here (`EnvironmentAttributes.WATER_EVAPORATES`).
    #[must_use]
    pub fn water_evaporates(&self, pos: &BlockPos) -> bool {
        self.environment_attributes().get_value_bool(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayWaterEvaporates,
            pos,
        )
    }

    /// Checks if bees should stay inside beehives/nests (`EnvironmentAttributes.BEES_STAY_IN_HIVE`).
    #[must_use]
    pub fn bees_stay_in_hive(&self, pos: &BlockPos) -> bool {
        self.environment_attributes().get_value_bool(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayBeesStayInHive,
            pos,
        )
    }

    /// Checks if a creaking heart is active (`EnvironmentAttributes.CREAKING_ACTIVE`).
    #[must_use]
    pub fn creaking_active(&self, pos: &BlockPos) -> bool {
        self.environment_attributes().get_value_bool(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayCreakingActive,
            pos,
        )
    }

    /// Checks if an eyeblossom flower should be open (`EnvironmentAttributes.EYEBLOSSOM_OPEN`).
    #[must_use]
    pub fn eyeblossom_open(&self, pos: &BlockPos) -> Option<bool> {
        self.environment_attributes().get_value_tri_state(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayEyeblossomOpen,
            pos,
        )
    }

    #[must_use]
    pub fn get_effective_sky_brightness(&self, pos: &BlockPos) -> i32 {
        self.effective_sky_brightness_from(self.get_sky_light_level(pos))
    }

    fn effective_sky_brightness_from(&self, sky_light: u8) -> i32 {
        (i32::from(sky_light) - self.get_sky_darken()).max(0)
    }

    #[must_use]
    pub fn get_sun_angle(&self, pos: &BlockPos) -> f32 {
        let sun_angle_deg = self.environment_attributes().get_value_f32(
            pumpkin_data::environment_attribute::EnvironmentAttribute::VisualSunAngle,
            pos,
        );
        sun_angle_deg * (std::f32::consts::PI / 180.0)
    }

    #[must_use]
    pub fn get_moon_phase(&self) -> MoonPhase {
        self.environment_attributes()
            .get_dimension_value_moon_phase()
    }

    #[must_use]
    pub fn get_moon_brightness(&self, pos: &BlockPos) -> f32 {
        let moon_phase = self.environment_attributes().get_value_moon_phase(pos);
        MOON_BRIGHTNESS_PER_PHASE[usize::from(moon_phase.index())]
    }

    #[must_use]
    pub fn can_pillager_patrol_spawn(&self, pos: &BlockPos) -> bool {
        self.environment_attributes().get_value_bool(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplayCanPillagerPatrolSpawn,
            pos,
        )
    }

    #[must_use]
    pub fn surface_slime_spawn_chance(&self, pos: &BlockPos) -> f32 {
        self.environment_attributes().get_value_f32(
            pumpkin_data::environment_attribute::EnvironmentAttribute::GameplaySurfaceSlimeSpawnChance,
            pos,
        )
    }

    #[must_use]
    pub fn villager_activity(&self, pos: &BlockPos, baby: bool) -> Activity {
        self.environment_attributes().get_value_activity(baby, pos)
    }

    pub fn get_raw_brightness(&self, pos: &BlockPos, sky_darken: u8) -> u8 {
        let sky_light = self.get_sky_light_level(pos).saturating_sub(sky_darken);
        let block_light = self.get_block_light_level(pos).unwrap_or(0);
        sky_light.max(block_light)
    }

    pub fn get_max_local_raw_brightness(&self, pos: &BlockPos) -> u8 {
        self.get_raw_brightness(pos, self.get_sky_darken() as u8)
    }

    /// local brightness through the dimension curve.
    #[must_use]
    pub fn get_light_level_dependent_magic_value(&self, pos: &BlockPos) -> f32 {
        self.light_level_dependent_magic_value_with_sky(pos, self.get_sky_light_level(pos))
    }

    #[must_use]
    pub fn get_pathfinding_cost_from_light_levels(&self, pos: &BlockPos) -> f32 {
        self.get_light_level_dependent_magic_value(pos) - 0.5
    }

    /// [`Self::get_light_level_dependent_magic_value`] for a sky light the caller already read.
    #[must_use]
    pub fn light_level_dependent_magic_value_with_sky(&self, pos: &BlockPos, sky_light: u8) -> f32 {
        let sky_light = sky_light.saturating_sub(self.get_sky_darken() as u8);
        let block_light = self.get_block_light_level(pos).unwrap_or(0);
        brightness::light_level_curve(sky_light.max(block_light), self.dimension.ambient_light)
    }

    pub fn get_block_light_level(&self, position: &BlockPos) -> Option<u8> {
        self.level
            .light_engine
            .get_block_light_level(&self.level, position)
    }

    pub fn get_sky_light_level(&self, position: &BlockPos) -> u8 {
        self.level
            .light_engine
            .get_sky_light_level(&self.level, position)
    }

    #[must_use]
    pub fn can_see_sky(&self, position: &BlockPos) -> bool {
        self.is_within_build_height(position)
            && self.get_sky_light_level(position) >= MAX_LIGHT_LEVEL
    }

    /// [`Self::can_see_sky`] for a sky light the caller already read.
    #[must_use]
    pub const fn can_see_sky_with_light(&self, position: &BlockPos, sky_light: u8) -> bool {
        self.is_within_build_height(position) && sky_light >= MAX_LIGHT_LEVEL
    }

    const fn is_within_build_height(&self, position: &BlockPos) -> bool {
        position.0.y >= self.dimension.min_y
            && position.0.y < self.dimension.min_y + self.dimension.height
    }

    pub fn set_block_light_level(&self, position: &BlockPos, light_level: u8) {
        let _ = self
            .level
            .light_engine
            .set_block_light_level(&self.level, position, light_level);
    }

    pub fn set_sky_light_level(&self, position: &BlockPos, light_level: u8) {
        let _ = self
            .level
            .light_engine
            .set_sky_light_level(&self.level, position, light_level);
    }

    pub fn get_biome(&self, position: &BlockPos) -> &'static Biome {
        self.level.try_get_biome(position).unwrap_or(&Biome::PLAINS)
    }

    pub fn schedule_block_tick(
        &self,
        block: &Block,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
    ) {
        self.level
            .schedule_block_tick(block, block_pos, delay, priority);
    }

    pub fn schedule_fluid_tick(
        &self,
        fluid: &'static Fluid,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
    ) {
        self.level
            .schedule_fluid_tick(fluid, block_pos, delay, priority);
    }

    pub fn is_block_tick_scheduled(&self, block_pos: &BlockPos, block: &Block) -> bool {
        self.level.is_block_tick_scheduled(block_pos, block)
    }

    /// Returns whether `(block_pos, block)` is queued to run later in the current tick
    /// (vanilla `LevelTicks.willTickThisTick`).
    pub fn will_block_tick_this_tick(&self, block_pos: &BlockPos, block: &Block) -> bool {
        self.region_at(block_pos.chunk_position())
            .lock_block_ticks()
            .contains(*block_pos, block.id)
    }

    pub fn is_fluid_tick_scheduled(&self, block_pos: &BlockPos, fluid: &Fluid) -> bool {
        self.level.is_fluid_tick_scheduled(block_pos, fluid)
    }

    /// Close container screens for all players who have a container open at the given block position.
    pub fn close_container_screens_at(&self, position: &BlockPos) {
        let players = self.players.load();
        for player in players.iter() {
            if player.open_container_pos.load() == Some(*position) {
                player.close_screen(crate::plugin::player::InventoryCloseReason::CantUse);
            }
        }
    }

    pub(crate) fn fire_item_spawn_event(&self, entity: &Entity, stack: &ItemStack) -> bool {
        let mut item_event = crate::plugin::api::events::entity::item_spawn::ItemSpawnEvent::new(
            entity.entity_id,
            entity.pos.load(),
            stack.item.registry_key.to_string(),
        );
        if let Some(server) = self.server.upgrade() {
            item_event = server.plugin_manager.fire_blocking(&server, item_event);
        }
        !item_event.cancelled
    }

    pub fn drop_stack(self: &Arc<Self>, pos: &BlockPos, stack: ItemStack) {
        if stack.is_empty() {
            return;
        }

        let half_height = f64::from(EntityType::ITEM.dimension[1]) / 2.0;
        // TODO: vanilla `popResource` rolls from `level.random`; not seed-reproducible.
        let spawn_pos = {
            let mut r = rand::rng();
            Vector3::new(
                f64::from(pos.0.x) + 0.5 + r.random_range(-0.25..0.25),
                f64::from(pos.0.y) + 0.5 + r.random_range(-0.25..0.25) - half_height,
                f64::from(pos.0.z) + 0.5 + r.random_range(-0.25..0.25),
            )
        };
        self.spawn_item_at(spawn_pos, stack);
    }

    /// Spawns `stack` as an item entity at exactly `spawn_pos`, unless a plugin cancels it.
    pub fn spawn_item_at(self: &Arc<Self>, spawn_pos: Vector3<f64>, stack: ItemStack) {
        if stack.is_empty() {
            return;
        }
        let recorded = CHANGES.with_borrow_mut(|changes| {
            changes
                .as_mut()
                .map(|changes| changes.drops.push((spawn_pos, stack.clone())))
        });
        if recorded.is_some() {
            return;
        }
        let entity = Entity::new(self.clone(), spawn_pos, &EntityType::ITEM);
        if !self.fire_item_spawn_event(&entity, &stack) {
            return;
        }

        let item_entity = Arc::new(ItemEntity::new(entity, stack));
        self.spawn_entity(item_entity);
    }

    pub fn drop_stack_from_face(
        self: &Arc<Self>,
        pos: &BlockPos,
        face: BlockDirection,
        stack: ItemStack,
    ) {
        if stack.is_empty() {
            return;
        }

        let offset = face.to_offset();
        let step_x = offset.x;
        let step_y = offset.y;
        let step_z = offset.z;

        let half_width = f64::from(EntityType::ITEM.dimension[0]) / 2.0;
        let half_height = f64::from(EntityType::ITEM.dimension[1]) / 2.0;

        let (spawn_pos, velocity) = {
            let mut r = rand::rng();
            let x = f64::from(pos.0.x)
                + 0.5
                + if step_x == 0 {
                    r.random_range(-0.25..0.25)
                } else {
                    f64::from(step_x) * (0.5 + half_width)
                };
            let y = f64::from(pos.0.y)
                + 0.5
                + if step_y == 0 {
                    r.random_range(-0.25..0.25)
                } else {
                    f64::from(step_y) * (0.5 + half_height)
                }
                - half_height;
            let z = f64::from(pos.0.z)
                + 0.5
                + if step_z == 0 {
                    r.random_range(-0.25..0.25)
                } else {
                    f64::from(step_z) * (0.5 + half_width)
                };

            let delta_x = if step_x == 0 {
                r.random_range(-0.1..0.1)
            } else {
                f64::from(step_x) * 0.1
            };
            let delta_y = if step_y == 0 {
                r.random_range(0.0..0.1)
            } else {
                f64::from(step_y) * 0.1 + 0.1
            };
            let delta_z = if step_z == 0 {
                r.random_range(-0.1..0.1)
            } else {
                f64::from(step_z) * 0.1
            };

            (
                Vector3::new(x, y, z),
                Vector3::new(delta_x, delta_y, delta_z),
            )
        };

        let entity = Entity::new(self.clone(), spawn_pos, &EntityType::ITEM);
        if !self.fire_item_spawn_event(&entity, &stack) {
            return;
        }

        let item_entity = Arc::new(ItemEntity::new_with_velocity(entity, stack, velocity, 10));
        self.spawn_entity(item_entity);
    }

    pub fn strike_lightning(self: &Arc<Self>, pos: Vector3<f64>, effect_only: bool) {
        self.strike_lightning_by(pos, effect_only, LightningCause::Custom);
    }

    /// Whether the plugins allow a lightning bolt.
    pub fn may_strike(
        self: &Arc<Self>,
        pos: Vector3<f64>,
        effect_only: bool,
        cause: LightningCause,
    ) -> bool {
        !self.cancelled_by_plugin(|| {
            LightningStrikeEvent::new(self.clone(), pos, effect_only, cause)
        })
    }

    /// Lets a lightning bolt strike. Returns `false` if a plugin is against it.
    pub fn strike_lightning_by(
        self: &Arc<Self>,
        pos: Vector3<f64>,
        effect_only: bool,
        cause: LightningCause,
    ) -> bool {
        if !self.may_strike(pos, effect_only, cause) {
            return false;
        }

        let lightning = crate::entity::r#type::from_type(
            &EntityType::LIGHTNING_BOLT,
            pos,
            self,
            uuid::Uuid::new_v4(),
        );
        if let Some(bolt) = lightning
            .cast_any()
            .downcast_ref::<crate::entity::lightning::LightningBoltEntity>()
        {
            bolt.set_visual_only(effect_only);
        }
        self.spawn_entity(lightning);
        true
    }

    /* ItemScatterer.java */
    pub fn scatter_inventory(
        self: &Arc<Self>,
        position: &BlockPos,
        inventory: &Arc<dyn Inventory>,
    ) {
        for i in 0..inventory.size() {
            self.scatter_stack(
                f64::from(position.0.x),
                f64::from(position.0.y),
                f64::from(position.0.z),
                inventory.remove_stack(i),
            );
        }
    }
    pub fn scatter_stack(self: &Arc<Self>, x: f64, y: f64, z: f64, mut stack: ItemStack) {
        const TRIANGULAR_DEVIATION: f64 = 0.114_850_001_711_398_36;

        const XZ_MODE: f64 = 0.0;
        const Y_MODE: f64 = 0.2;

        let _exempt = ExemptionScope::enter(Exemption::Items);
        let width = f64::from(EntityType::ITEM.dimension[0]);
        let half_width = width / 2.0;
        let spawn_area = 1.0 - width;

        let mut rng = Xoroshiro::from_seed(get_seed());

        // TODO: Use world random here: world.random.nextDouble()
        let x = rng.next_f64().mul_add(spawn_area, x.floor()) + half_width;
        let y = rng.next_f64().mul_add(spawn_area, y.floor());
        let z = rng.next_f64().mul_add(spawn_area, z.floor()) + half_width;

        while !stack.is_empty() {
            let item = stack.split((rng.next_bounded_i32(21) + 10) as u8);
            let velocity = Vector3::new(
                rng.next_triangular(XZ_MODE, TRIANGULAR_DEVIATION),
                rng.next_triangular(Y_MODE, TRIANGULAR_DEVIATION),
                rng.next_triangular(XZ_MODE, TRIANGULAR_DEVIATION),
            );

            let entity = Entity::new(self.clone(), Vector3::new(x, y, z), &EntityType::ITEM);
            let entity = Arc::new(ItemEntity::new_with_velocity(entity, item, velocity, 10));
            self.spawn_entity(entity);
        }
    }
    /* End ItemScatterer.java */

    pub fn sync_world_event(&self, world_event: WorldEvent, position: BlockPos, data: i32) {
        self.sync_world_event_from(None, world_event, position, data);
    }

    /// Like [`Self::sync_world_event`], but skips `source`, whose client already played it.
    pub fn sync_world_event_from(
        &self,
        source: Option<&Player>,
        world_event: WorldEvent,
        position: BlockPos,
        data: i32,
    ) {
        let packet = CWorldEvent::new(world_event as i32, position, data, false);
        let origin = position.0.to_f64();
        let players = self.players.load();
        let recipients = players.iter().filter(|p| {
            source.is_none_or(|source| source.entity_id() != p.entity_id())
                && p.get_entity().pos.load().squared_distance_to_vec(&origin)
                    < WORLD_EVENT_RANGE * WORLD_EVENT_RANGE
        });
        Self::broadcast_java_players(&packet, recipients);
    }

    /// Sends a world event every player hears when `global_sound_events` is on, and a
    /// normal world event otherwise.
    pub fn sync_global_world_event(&self, world_event: WorldEvent, position: BlockPos, data: i32) {
        if !self.level_info.load().game_rules.global_sound_events {
            self.sync_world_event(world_event, position, data);
            return;
        }
        let Some(server) = self.server.upgrade() else {
            return;
        };
        let center = position.to_centered_f64();
        for player in server.get_all_players() {
            let player_pos = player.get_entity().pos.load();
            // Far players get it 32 blocks away in its direction, other dimensions on themselves.
            let sound_pos = if !std::ptr::eq(player.world().as_ref(), self) {
                player_pos
            } else if player_pos.squared_distance_to_vec(&center) < GLOBAL_EVENT_DISTANCE.powi(2) {
                center
            } else {
                player_pos + (center - player_pos).normalize() * GLOBAL_EVENT_DISTANCE
            };
            let packet = CWorldEvent::new(
                world_event as i32,
                BlockPos::floored_v(sound_pos),
                data,
                true,
            );
            Self::broadcast_java_players(&packet, std::iter::once(&player));
        }
    }

    pub fn set_block_destroy_stage(&self, entity_id: i32, location: BlockPos, stage: i8) {
        let chunk_pos = location.chunk_position();
        let packet = CSetBlockDestroyStage::new(entity_id.into(), location, stage);
        self.broadcast_to_chunk(chunk_pos, &packet);
    }
    #[must_use]
    pub fn is_valid(dest: BlockPos) -> bool {
        Self::is_valid_horizontally(dest) && Self::is_valid_vertically(dest.0.y)
    }
    #[must_use]
    pub fn is_valid_horizontally(dest: BlockPos) -> bool {
        // Note: 30_000_000 is not valid, but -30_000_000 is.
        let valid = -Self::MAX_HORIZONTAL..Self::MAX_HORIZONTAL;
        valid.contains(&dest.0.x) && valid.contains(&dest.0.z)
    }
    #[must_use]
    pub fn is_valid_vertically(y: i32) -> bool {
        // Note: 20_000_000 is not valid, but -20_000_000 is.
        (-20_000_000..20_000_000).contains(&y)
    }
    #[must_use]
    pub fn is_in_build_limit(&self, dest: BlockPos) -> bool {
        self.is_in_height_limit(dest.0.y) && Self::is_valid_horizontally(dest)
    }
    #[must_use]
    pub fn is_in_height_limit(&self, y: i32) -> bool {
        (self.get_bottom_y()..=self.get_top_y()).contains(&y)
    }
    pub const fn get_bottom_y(&self) -> i32 {
        self.dimension.min_y
    }
    pub const fn get_top_y(&self) -> i32 {
        self.dimension.min_y + self.dimension.height - 1
    }
    /// Gets a `Block` from the block registry. Returns `Block::AIR` if the block was not found.
    pub fn get_block(&self, position: &BlockPos) -> &'static Block {
        self.get_block_state_id_if_loaded(position)
            .map_or(&Block::AIR, Block::from_state_id)
    }

    #[must_use]
    pub fn get_block_state_id_if_loaded(&self, position: &BlockPos) -> Option<BlockStateId> {
        if !self.is_in_build_limit(*position) {
            return None;
        }

        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        self.level.read_chunk_sync(&chunk_coordinate, |chunk| {
            chunk
                .section
                .get_block_absolute_y(relative.x as usize, relative.y, relative.z as usize)
        })?
    }

    #[must_use]
    pub fn get_block_state_if_loaded(&self, position: &BlockPos) -> Option<&'static BlockState> {
        self.get_block_state_id_if_loaded(position)
            .map(BlockState::from_id)
    }

    #[must_use]
    pub fn is_loaded(&self, position: &BlockPos) -> bool {
        self.get_block_state_id_if_loaded(position).is_some()
    }

    /// Whether every chunk touching the block rectangle is loaded.
    #[must_use]
    pub fn has_chunks_at(&self, x0: i32, z0: i32, x1: i32, z1: i32) -> bool {
        (x0 >> 4..=x1 >> 4).all(|chunk_x| {
            (z0 >> 4..=z1 >> 4)
                .all(|chunk_z| self.level.is_chunk_loaded(&Vector2::new(chunk_x, chunk_z)))
        })
    }

    /// Whether `pos` lies in a piece of a generated structure from the `structures` tag.
    #[must_use]
    pub fn has_structure_piece_at(
        &self,
        pos: BlockPos,
        structures: &pumpkin_data::tag::Tag,
    ) -> bool {
        let wanted: Vec<_> = structures
            .0
            .iter()
            .filter_map(|name| pumpkin_data::structures::StructureKeys::from_name(name))
            .collect();
        self.level
            .world_gen
            .load()
            .has_structure_piece_at(pos, &wanted)
    }

    /// A random living player in this world.
    #[must_use]
    pub fn get_random_player(&self) -> Option<Arc<Player>> {
        let players: Vec<_> = self
            .players
            .load()
            .iter()
            .filter(|player| player.living_entity.entity.is_alive())
            .cloned()
            .collect();
        players.choose(&mut rng()).cloned()
    }

    pub fn get_fluid(&self, position: &BlockPos) -> &'static pumpkin_data::fluid::Fluid {
        let id = self.get_block_state_id(position);
        Fluid::of_block_state(id)
    }

    pub fn get_block_and_fluid(
        &self,
        position: &BlockPos,
    ) -> (
        &'static pumpkin_data::Block,
        &'static pumpkin_data::fluid::Fluid,
    ) {
        let id = self.get_block_state_id(position);
        (id.to_block(), Fluid::of_block_state(id))
    }

    pub fn get_fluid_and_fluid_state(&self, position: &BlockPos) -> (&'static Fluid, FluidState) {
        Fluid::fluid_state_of(self.get_block_state_id(position))
    }

    /// Whether the fluid at `position` is in `tag`, with a source counting as the still fluid.
    pub fn fluid_state_has_tag(
        &self,
        position: &BlockPos,
        tag: &'static pumpkin_data::tag::Tag,
    ) -> bool {
        use pumpkin_data::tag::Taggable;
        let (fluid, state) = self.get_fluid_and_fluid_state(position);
        let fluid = if !state.is_source {
            fluid
        } else if fluid.matches_type(&Fluid::WATER) {
            &Fluid::WATER
        } else if fluid.matches_type(&Fluid::LAVA) {
            &Fluid::LAVA
        } else {
            fluid
        };
        fluid.has_tag(tag)
    }

    /// `FluidState#getHeight` includes the full block when the same fluid is above.
    /// Keep `state.height` as the own height used by flow-velocity calculations.
    pub fn get_fluid_height(&self, position: &BlockPos, fluid: &Fluid, state: &FluidState) -> f32 {
        if state.is_empty {
            0.0
        } else if fluid.matches_type(self.get_fluid(&position.up())) {
            1.0
        } else {
            state.height
        }
    }

    pub fn get_block_state_id(&self, position: &BlockPos) -> BlockStateId {
        self.get_block_state_id_if_loaded(position)
            .unwrap_or(Block::AIR.default_state.id)
    }

    /// Gets the `BlockState` from the block registry. Returns Air if the block state was not found.
    pub fn get_block_state(&self, position: &BlockPos) -> &'static BlockState {
        let id = self.get_block_state_id(position);
        BlockState::from_id(id)
    }

    /// Gets the Block + Block state from the Block Registry, Returns Air if the Block state has not been found
    pub fn get_block_and_state(
        &self,
        position: &BlockPos,
    ) -> (&'static Block, &'static BlockState) {
        let id = self.get_block_state_id(position);
        BlockState::from_id_with_block(id)
    }

    /// Gets the Block + state id from the Block Registry, Returns Air if the Block state has not been found
    pub fn get_block_and_state_id(&self, position: &BlockPos) -> (&'static Block, BlockStateId) {
        let id = self.get_block_state_id(position);
        (Block::from_state_id(id), id)
    }

    /// Fires `event` and returns it, or `None` if it was cancelled, `block` is not at `position`,
    /// or a handler changed the state there.
    pub fn fire_block_event<E>(&self, position: &BlockPos, block: &Block, mut event: E) -> Option<E>
    where
        E: crate::plugin::api::events::Payload + crate::plugin::api::events::Cancellable + 'static,
    {
        // TODO: skip the state reads when no handler listens; this runs on every fluid spread.
        let state_id = self.get_block_state_id(position);
        if Block::from_state_id(state_id) != block {
            return None;
        }
        if let Some(server) = self.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        (!event.cancelled() && self.get_block_state_id(position) == state_id).then_some(event)
    }

    fn active_block_entities(
        entities: &DashMap<Vector2<i32>, FxHashMap<BlockPos, Arc<dyn BlockEntity>>, FxBuildHasher>,
        active_chunks: &FxHashSet<Vector2<i32>>,
        wanted: impl Fn(&dyn BlockEntity) -> bool,
    ) -> Vec<Arc<dyn BlockEntity>> {
        let mut snapshot = Vec::new();
        let mut collect = |chunk: &FxHashMap<BlockPos, Arc<dyn BlockEntity>>| {
            snapshot.extend(chunk.values().filter(|be| wanted(be.as_ref())).cloned());
        };
        if entities.len() < active_chunks.len() {
            for chunk in entities {
                if active_chunks.contains(chunk.key()) {
                    collect(&chunk);
                }
            }
        } else {
            for pos in active_chunks {
                if let Some(chunk) = entities.get(pos) {
                    collect(&chunk);
                }
            }
        }
        snapshot
    }

    /// Sends output-signal updates and persists dirty block entities changed this tick.
    fn flush_block_entities(self: &Arc<Self>, active_chunks: &FxHashSet<Vector2<i32>>) {
        let changed = || {
            Self::active_block_entities(&self.block_entities, active_chunks, |be| {
                be.is_comparator_dirty() || be.is_dirty()
            })
        };
        let mut entities = changed();
        let mut updated = FxHashSet::default();
        loop {
            let updated_before = updated.len();
            for be in &entities {
                // Vanilla `BlockEntity.setChanged` -> `Level.updateNeighbourForOutputSignal`.
                if !be.is_comparator_dirty() || !updated.insert(be.get_position()) {
                    continue;
                }
                be.clear_comparator_dirty();
                let pos = be.get_position();
                // The chunk may have unloaded since the entity was collected.
                if let Some(state_id) = self.get_block_state_id_if_loaded(&pos) {
                    self.update_neighbour_for_output_signal(&pos, state_id.to_block());
                }
            }
            if updated.len() == updated_before {
                break;
            }
            // A comparator callback can change more block entities.
            entities = changed();
        }
        entities.retain(|be| be.is_dirty());
        for group in entities
            .chunk_by(|a, b| a.get_position().chunk_position() == b.get_position().chunk_position())
        {
            let chunk_pos = group[0].get_position().chunk_position();
            self.level.read_chunk_sync(&chunk_pos, |chunk| {
                self.write_block_entities_to_chunk(chunk, group);
            });
        }
    }

    /// Mirrors `ServerLevel.updateNeighboursOnBlockSet(pos, oldState)`.
    pub fn update_neighbours_on_block_set(
        self: &Arc<Self>,
        pos: &BlockPos,
        old_state_id: BlockStateId,
    ) {
        let current_state_id = self.get_block_state_id(pos);
        let current_block = Block::from_state_id(current_state_id);
        let old_block = Block::from_state_id(old_state_id);
        if old_block != current_block {
            self.block_registry.on_state_replaced(
                self,
                old_block,
                pos,
                old_state_id,
                false,
                BlockFlags::NOTIFY_NEIGHBORS,
            );
        }
        self.update_neighbors_at(pos, current_block, None);
        if current_state_id.has_analog_output_signal() {
            self.update_neighbour_for_output_signal(pos, current_block);
        }
    }

    /// Loads custom NBT into the block entity at `pos` while preserving its `id` and coordinates.
    /// Returns `None` if no block entity exists at `pos`, or `Some(changed)` indicating whether
    /// the serialized block-entity fields changed.
    pub fn load_block_entity_nbt(
        self: &Arc<Self>,
        pos: BlockPos,
        tag: &NbtCompound,
    ) -> Option<bool> {
        let existing = self.get_block_entity(&pos)?;
        let mut before = NbtCompound::new();
        existing.write_nbt(&mut before);

        let mut load_nbt = tag.clone();
        load_nbt.put_string("id", existing.resource_location().to_string());
        load_nbt.put_int("x", pos.0.x);
        load_nbt.put_int("y", pos.0.y);
        load_nbt.put_int("z", pos.0.z);
        // A beacon menu holds the live data delegate across /data edits.
        let reloaded = if let Some(beacon) = existing.as_any().downcast_ref::<BeaconBlockEntity>() {
            beacon.load_additional(&load_nbt);
            existing.clone()
        } else if let Some(command) = existing.as_any().downcast_ref::<CommandBlockEntity>() {
            // A running command can edit its own block and still has to report its result.
            let was_auto = command.auto.load(Ordering::Relaxed);
            command.load_additional(&load_nbt);
            crate::block::blocks::command::CommandBlock::schedule_auto_if_needed(
                self, command, &pos, was_auto,
            );
            existing.clone()
        } else {
            block_entity_from_nbt(&load_nbt)?
        };

        let mut after = NbtCompound::new();
        reloaded.write_nbt(&mut after);
        let changed = before != after;

        reloaded.set_world(Arc::downgrade(self));
        self.add_block_entity(reloaded.clone());
        let mut full_nbt = NbtCompound::new();
        reloaded.write_internal(&mut full_nbt);
        self.add_block_entity_nbt(pos, &full_nbt);

        reloaded.on_nbt_loaded(self, Some(existing.as_ref()));
        if changed {
            reloaded.set_changed(self);
        }
        let current_state_id = self.get_block_state_id(&pos);
        self.send_block_updated(&pos, current_state_id, current_state_id);
        if current_state_id.has_analog_output_signal() {
            self.update_neighbour_for_output_signal(&pos, Block::from_state_id(current_state_id));
        }

        Some(changed)
    }

    /// Mirrors `BlockInput.place(level, pos, update)`.
    pub fn place_block_input(
        self: &Arc<Self>,
        pos: &BlockPos,
        input: &crate::command::argument_types::block::BlockInput,
        flags: BlockFlags,
    ) -> bool {
        let mut state_id = if flags.contains(BlockFlags::UPDATE_KNOWN_SHAPE) {
            input.state_id
        } else {
            let shaped = self.update_from_neighbor_shapes(input.state_id, pos);
            if pumpkin_data::block_properties::is_air(shaped) {
                input.state_id
            } else {
                shaped
            }
        };
        state_id = input.overwrite_defined_properties(state_id);

        let replaced_state_id = self.set_block_state(pos, state_id, flags);
        let nbt_affected = input
            .nbt
            .as_ref()
            .is_some_and(|tag| self.load_block_entity_nbt(*pos, tag) == Some(true));

        replaced_state_id != state_id || nbt_affected
    }

    pub fn is_spawning_monsters(&self) -> bool {
        let level_data = self.level_info.load();
        level_data.game_rules.spawn_mobs && level_data.game_rules.spawn_monsters
    }

    /// Returns whether monsters can be spawned in the world
    pub fn should_spawn_monsters(&self) -> bool {
        let level_data = self.level_info.load();
        level_data.game_rules.spawn_mobs
            && level_data.game_rules.spawn_monsters
            && level_data.difficulty != Difficulty::Peaceful
    }

    /// The saved NBT of the block entity at the position, if any.
    pub fn get_block_entity_nbt(&self, block_pos: &BlockPos) -> Option<NbtCompound> {
        self.get_block_entity(block_pos)
            .map(|be| block_entity_nbt(be.as_ref()))
    }

    /// Like [`Self::get_block_entity_nbt`], for a caller already inside `read_chunk_sync`
    /// of the chunk holding `block_pos`. Reading that chunk again could deadlock.
    pub fn get_block_entity_nbt_in_chunk(
        &self,
        chunk: &ChunkData,
        block_pos: &BlockPos,
    ) -> Option<NbtCompound> {
        if let Some(entity) = self.get_live_block_entity(block_pos) {
            return Some(block_entity_nbt(entity.as_ref()));
        }
        chunk
            .pending_block_entities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(block_pos)
            .cloned()
    }

    fn weak_self(&self) -> Option<Weak<Self>> {
        self.server.upgrade().and_then(|server| {
            server
                .worlds
                .load()
                .iter()
                .find(|world| world.uuid == self.uuid)
                .map(Arc::downgrade)
        })
    }

    pub(crate) fn save_heart_link(
        &self,
        heart: &crate::block::entities::creaking_heart::CreakingHeartBlockEntity,
    ) {
        let pos = heart.get_position();
        let chunk_pos = pos.chunk_position();
        self.level.read_chunk_sync(&chunk_pos, |chunk| {
            loop {
                // Read the heart outside the pending lock, as in write_block_entities_to_chunk.
                let revision = chunk.block_entity_snapshot_revision.load(Ordering::Acquire);
                let uuid = heart.creaking_uuid();
                let mut pending = chunk
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if chunk.block_entity_snapshot_revision.load(Ordering::Relaxed) != revision {
                    continue;
                }
                let Some(live) = self.block_entities.get(&chunk_pos) else {
                    return;
                };
                if !live
                    .get(&pos)
                    .is_some_and(|entity| std::ptr::addr_eq(entity.as_ref(), heart))
                {
                    return;
                }
                if let Some(tag) = pending.get_mut(&pos) {
                    tag.child_tags.remove("creaking_uuid");
                    if let Some(uuid) = uuid {
                        tag.put_uuid("creaking", uuid);
                    } else {
                        tag.child_tags.remove("creaking");
                    }
                    chunk
                        .block_entity_snapshot_revision
                        .fetch_add(1, Ordering::Release);
                    chunk.mark_dirty(true);
                }
                break;
            }
        });
    }

    pub(crate) fn get_block_entity_if_chunk_loaded(&self, pos: &BlockPos) -> BlockEntityLookup {
        use pumpkin_data::block_properties::CreakingHeartLikeProperties;

        if !self.is_in_build_limit(*pos) {
            // No chunk load can provide a block entity outside the world.
            return BlockEntityLookup::Loaded(None);
        }
        let (chunk_pos, relative) = pos.chunk_and_chunk_relative_position();
        self.level
            .read_chunk_sync(&chunk_pos, |chunk| {
                let state = chunk.section.get_block_absolute_y(
                    relative.x as usize,
                    relative.y,
                    relative.z as usize,
                )?;
                if !state.to_block().has_block_entity() {
                    return None;
                }
                self.promote_block_entity(chunk, pos).or_else(|| {
                    // A legacy protector can load a generated heart before chunk activation.
                    if state.to_block() != &Block::CREAKING_HEART
                        || !CreakingHeartLikeProperties::from_state_id(state).natural
                        || chunk
                            .pending_block_entities
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .contains_key(pos)
                    {
                        return None;
                    }
                    crate::block::entities::creaking_heart::recover_generated_hearts(chunk);
                    self.promote_block_entity(chunk, pos)
                })
            })
            .map_or(BlockEntityLookup::Unloaded, BlockEntityLookup::Loaded)
    }

    pub fn get_block_entity(&self, block_pos: &BlockPos) -> Option<Arc<dyn BlockEntity>> {
        if let Some(entity) = self.get_live_block_entity(block_pos) {
            return Some(entity);
        }
        let chunk_pos = block_pos.chunk_position();

        self.level
            .read_chunk_sync(&chunk_pos, |chunk| {
                self.promote_block_entity(chunk, block_pos)
            })
            .flatten()
    }

    fn promote_block_entity(
        &self,
        chunk: &ChunkData,
        block_pos: &BlockPos,
    ) -> Option<Arc<dyn BlockEntity>> {
        let chunk_pos = block_pos.chunk_position();
        // Keep the saved entry locked until the live entity is installed so removal
        // cannot delete the NBT between reading and promoting it.
        let pending = chunk
            .pending_block_entities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(live) = self
            .block_entities
            .get(&chunk_pos)
            .and_then(|entities| entities.get(block_pos).cloned())
        {
            return Some(live);
        }
        let nbt = pending.get(block_pos)?;
        let entity = block_entity_from_nbt(nbt)?;
        if let Some(weak) = self.weak_self() {
            entity.set_world(weak);
        }
        let mut live = self.block_entities.entry(chunk_pos).or_default();
        if let Some(entity) = live.get(block_pos) {
            return Some(entity.clone());
        }
        // Bukkit servers save the data of their plugins as "PublicBukkitValues".
        if let Some(custom_data) = nbt
            .get_compound("PumpkinCustomData")
            .or_else(|| nbt.get_compound("BukkitValues"))
            .or_else(|| nbt.get_compound("PublicBukkitValues"))
        {
            self.custom_block_entity_data
                .insert(*block_pos, custom_data.clone());
        }
        live.insert(*block_pos, entity.clone());
        self.track_ticking_block_entity(chunk_pos, *block_pos, &entity);
        // MovingBlocks::tick holds the order lock while it reads block_entities.
        drop(live);
        if MovingBlocks::is_moving_block(entity.as_ref()) {
            self.moving_blocks.track_restored(*block_pos);
        }
        Some(entity)
    }

    /// Vanilla `MovingPistonBlock.getCollisionShape`, block-local: the moved block at its
    /// current offset.
    #[must_use]
    pub fn moving_piston_collision_shapes(&self, pos: &BlockPos) -> Vec<BoundingBox> {
        self.get_block_entity(pos)
            .as_deref()
            .and_then(PistonBlockEntity::from_entity)
            .map(PistonBlockEntity::collision_shapes)
            .unwrap_or_default()
    }

    /// The block entity at `block_pos` if it is live, without restoring it from the chunk.
    #[must_use]
    pub fn get_live_block_entity(&self, block_pos: &BlockPos) -> Option<Arc<dyn BlockEntity>> {
        self.block_entities
            .get(&block_pos.chunk_position())
            .and_then(|entities| entities.get(block_pos).cloned())
    }

    /// Builds Bedrock block actor tags that are not represented by Java block states alone.
    pub fn bedrock_chunk_block_actors(&self, chunk: &ChunkData) -> Vec<NbtCompound> {
        let chunk_pos = Vector2::new(chunk.x, chunk.z);
        let live_entities: FxHashMap<_, _> = self
            .block_entities
            .get(&chunk_pos)
            .map(|entities| {
                entities
                    .iter()
                    .map(|(position, entity)| (*position, entity.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // The block writer locks sections before pending NBT. Release the pending
        // lock before reading any state, including for live actors.
        let pending: Vec<_> = chunk
            .pending_block_entities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(position, _)| !live_entities.contains_key(position))
            .map(|(position, nbt)| (*position, nbt.clone()))
            .collect();

        live_entities
            .iter()
            .filter_map(|(position, entity)| {
                let relative = position.chunk_relative_position();
                chunk
                    .section
                    .get_block_absolute_y(relative.x as usize, relative.y, relative.z as usize)
                    .and_then(|state_id| {
                        bedrock_chest_block_actor(state_id, *position)
                            .or_else(|| entity.bedrock_block_actor_data(state_id))
                    })
            })
            .chain(pending.iter().filter_map(|(position, nbt)| {
                let relative = position.chunk_relative_position();
                let state_id = chunk.section.get_block_absolute_y(
                    relative.x as usize,
                    relative.y,
                    relative.z as usize,
                )?;
                bedrock_chest_block_actor(state_id, *position)
                    .or_else(|| block_entity_from_nbt(nbt)?.bedrock_block_actor_data(state_id))
            }))
            .collect()
    }

    fn pending_block_entity_nbt(
        block_entity: &dyn BlockEntity,
        block_pos: BlockPos,
        chunk_data_nbt: Option<&NbtCompound>,
    ) -> Option<NbtCompound> {
        let mut full_nbt = chunk_data_nbt?.clone();
        full_nbt.put_string("id", block_entity.resource_location().to_string());
        full_nbt.put_int("x", block_pos.0.x);
        full_nbt.put_int("y", block_pos.0.y);
        full_nbt.put_int("z", block_pos.0.z);
        if block_entity.has_loot_table() {
            let mut internal = NbtCompound::new();
            block_entity.write_internal(&mut internal);
            for key in ["LootTable", "LootTableSeed"] {
                if let Some(value) = internal.child_tags.remove(key) {
                    full_nbt.put(key, value);
                }
            }
        }
        Some(full_nbt)
    }

    fn track_ticking_block_entity(
        &self,
        chunk_pos: Vector2<i32>,
        block_pos: BlockPos,
        block_entity: &Arc<dyn BlockEntity>,
    ) {
        if block_entity.is_ticking() {
            self.ticking_block_entities
                .entry(chunk_pos)
                .or_default()
                .insert(block_pos, block_entity.clone());
        } else {
            self.untrack_ticking_block_entity(chunk_pos, &block_pos);
        }
    }

    fn untrack_ticking_block_entity(&self, chunk_pos: Vector2<i32>, block_pos: &BlockPos) {
        let removed = self
            .ticking_block_entities
            .get_mut(&chunk_pos)
            .is_some_and(|mut live| live.remove(block_pos).is_some());
        if removed {
            self.ticking_block_entities
                .remove_if(&chunk_pos, |_, entities| entities.is_empty());
        }
    }

    pub fn add_block_entity(&self, block_entity: Arc<dyn BlockEntity>) {
        if let Some(weak) = self.weak_self() {
            // Only live NBT applications resolve sign text. Pending chunk entities
            // load their text before receiving a level in vanilla.
            if let Some(sign) = crate::block::entities::sign::SignEntityRef::from_block_entity(
                block_entity.as_ref(),
            ) {
                sign.resolve_lines(&weak);
            }
            block_entity.set_world(weak);
        }
        let block_pos = block_entity.get_position();
        let chunk_pos = block_pos.chunk_position();
        let block_entity_nbt = block_entity.chunk_data_nbt();
        let pending_nbt = Self::pending_block_entity_nbt(
            block_entity.as_ref(),
            block_pos,
            block_entity_nbt.as_ref(),
        );

        if let Some(nbt) = block_entity.update_packet_nbt() {
            let bytes = pumpkin_nbt::Nbt::from(nbt).write_unnamed();
            self.broadcast_to_chunk(
                chunk_pos,
                &CBlockEntityData::new(
                    block_entity.get_position(),
                    VarInt(block_entity.get_id() as i32),
                    bytes.as_ref().into(),
                ),
            );
        }

        let state = self.get_block_state(&block_pos);
        if let Some(data) = bedrock_chest_block_actor(state.id, block_pos)
            .or_else(|| block_entity.bedrock_block_actor_data(state.id))
        {
            self.broadcast_to_chunk_bedrock(chunk_pos, &CBlockActorData::new(block_pos, data));
        }

        // Track after the insert: the moving block tick drops tracked positions it can't find.
        let moving = MovingBlocks::is_moving_block(block_entity.as_ref());
        let mut live = self.block_entities.entry(chunk_pos).or_default();
        self.track_ticking_block_entity(chunk_pos, block_pos, &block_entity);
        live.insert(block_pos, block_entity);
        drop(live);
        if moving {
            self.moving_blocks.track(block_pos);
        }

        if let Some(full_nbt) = pending_nbt {
            self.add_block_entity_nbt(block_pos, &full_nbt);
        } else {
            self.level.read_chunk_sync(&chunk_pos, |chunk| {
                chunk.mark_dirty(true);
            });
        }
    }

    pub fn add_block_entity_nbt(&self, block_pos: BlockPos, nbt: &NbtCompound) {
        self.store_block_entity_nbt(block_pos, nbt, None);
    }

    fn store_block_entity_nbt(
        &self,
        block_pos: BlockPos,
        nbt: &NbtCompound,
        expected: Option<&Arc<dyn BlockEntity>>,
    ) {
        let chunk_pos = block_pos.chunk_position();
        self.level.read_chunk_sync(&chunk_pos, |chunk| {
            let mut pending = chunk
                .pending_block_entities
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // A listener or a concurrent removal can detach the entity during serialization.
            if let Some(expected) = expected
                && !self
                    .get_live_block_entity(&block_pos)
                    .is_some_and(|live| Arc::ptr_eq(&live, expected))
            {
                return;
            }
            pending.insert(block_pos, nbt.clone());
            chunk
                .block_entity_snapshot_revision
                .fetch_add(1, Ordering::Release);
            chunk.mark_dirty(true);
            self.post(chunk_pos, |mail| {
                mail.block_entity_migrations.push(chunk_pos);
            });
        });
    }

    pub fn remove_block_entity(&self, block_pos: &BlockPos) {
        let chunk_pos = block_pos.chunk_position();
        let remove_live = || {
            let detached = self
                .block_entities
                .get_mut(&chunk_pos)
                .and_then(|mut live| {
                    let removed = live.remove(block_pos);
                    if removed.as_ref().is_some_and(|entity| entity.is_ticking()) {
                        self.untrack_ticking_block_entity(chunk_pos, block_pos);
                    }
                    removed
                });
            if detached.is_some() {
                self.block_entities
                    .remove_if(&chunk_pos, |_, entities| entities.is_empty());
            }
            detached
        };
        // The NBT copy also serves lazy loading; leaving it revives removed entities.
        let detached = self
            .level
            .read_chunk_sync(&chunk_pos, |chunk| {
                let mut pending = chunk
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let removed = remove_live();
                let removed_pending = pending.remove(block_pos).is_some();
                if removed.is_some() || removed_pending {
                    self.custom_block_entity_data.remove(block_pos);
                    chunk.mark_dirty(true);
                }
                removed
            })
            .unwrap_or_else(|| {
                let removed = remove_live();
                if removed.is_some() {
                    self.custom_block_entity_data.remove(block_pos);
                }
                removed
            });
        if let Some(entity) = detached {
            entity.set_removed(self);
        }
        self.moving_blocks.untrack(block_pos);
    }

    fn index_test_instance_pois(&self, chunk_pos: Vector2<i32>) {
        let positions = self
            .level
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .filter_map(|(pos, nbt)| {
                        (nbt.get_string("id")
                            == Some(
                                crate::block::entities::test_instance_block::TestInstanceBlockBlockEntity::ID,
                            ))
                        .then_some(*pos)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if positions.is_empty() {
            return;
        }
        let mut poi = self
            .portal_poi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for pos in positions {
            poi.add_poi(pos, PoiType::TestInstance);
        }
    }

    /// Makes the saved moving blocks of a loaded chunk live in any range, like vanilla
    /// `registerAllBlockEntitiesAfterLevelLoad`, so they also finish in the ring.
    fn restore_moving_blocks(&self, chunk_pos: Vector2<i32>) {
        let positions: Vec<BlockPos> = self
            .level
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .filter(|(_, nbt)| nbt.get_string("id") == Some(PistonBlockEntity::ID))
                    .map(|(pos, _)| *pos)
                    .collect()
            })
            .unwrap_or_default();
        for pos in positions {
            self.get_block_entity(&pos);
        }
    }

    fn migrate_pending_block_entities(&self, chunk_pos: Vector2<i32>) {
        let positions: Vec<BlockPos> = self
            .level
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .keys()
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        for pos in positions {
            let already_loaded = self
                .block_entities
                .get(&chunk_pos)
                .is_some_and(|m| m.contains_key(&pos));
            if !already_loaded && let Some(entity) = self.get_block_entity(&pos) {
                self.update_block_entity(&entity);
            }
        }
    }

    pub fn update_block_entity(&self, block_entity: &Arc<dyn BlockEntity>) {
        let block_pos = block_entity.get_position();
        let chunk_pos = block_pos.chunk_position();
        let block_entity_nbt = block_entity.chunk_data_nbt();

        if let Some(nbt) = block_entity.update_packet_nbt() {
            let bytes = pumpkin_nbt::Nbt::from(nbt).write_unnamed();
            self.broadcast_to_chunk(
                chunk_pos,
                &CBlockEntityData::new(
                    block_entity.get_position(),
                    VarInt(block_entity.get_id() as i32),
                    bytes.as_ref().into(),
                ),
            );
        }

        if let Some(full_nbt) = Self::pending_block_entity_nbt(
            block_entity.as_ref(),
            block_pos,
            block_entity_nbt.as_ref(),
        ) {
            self.store_block_entity_nbt(block_pos, &full_nbt, Some(block_entity));
        } else {
            self.level.read_chunk_sync(&chunk_pos, |chunk| {
                chunk.mark_dirty(true);
            });
        }

        let state = self.get_block_state(&block_pos);
        if let Some(data) = bedrock_chest_block_actor(state.id, block_pos)
            .or_else(|| block_entity.bedrock_block_actor_data(state.id))
        {
            self.broadcast_to_chunk_bedrock(chunk_pos, &CBlockActorData::new(block_pos, data));
        }
    }

    pub fn spawn_structure_entity(
        self: &Arc<Self>,
        mut nbt: NbtCompound,
        biome: Option<&'static Biome>,
        finalize: bool,
    ) {
        nbt.child_tags.remove("UUID");
        let explicit_variant = nbt.get_string("variant").map(ToString::to_string);
        if let Some(entity) = load_static_entity_from_nbt(&nbt, Vector3::default(), self) {
            if finalize && let Some(mob) = entity.get_mob() {
                let biome =
                    biome.unwrap_or_else(|| self.get_biome(&entity.get_entity().block_pos.load()));
                // Apply worldgen biome before `finalize_spawn` for one-shot biome mobs
                // (e.g. Villager) and after for mobs whose `finalize_spawn` reads `world.get_biome`
                // on an unloaded chunk.
                mob.finalize_spawn_in_biome(biome);
                mob.finalize_spawn(
                    self,
                    crate::entity::mob::spawn::EntitySpawnReason::Structure,
                    None,
                );
                mob.finalize_spawn_in_biome(biome);
                if let Some(variant) = explicit_variant.as_deref() {
                    mob.mob_set_variant_name(variant);
                }
            }
            // The structure never generates them again.
            let _exempt = ExemptionScope::enter(Exemption::All);
            self.spawn_entity(entity);
        }
    }

    #[must_use]
    pub fn intersects_aabb_with_hit(
        from: Vector3<f64>,
        to: Vector3<f64>,
        min: Vector3<f64>,
        max: Vector3<f64>,
    ) -> Option<(f64, BlockDirection, Vector3<f64>)> {
        let dir = to.sub(&from);
        let mut tmin: f64 = 0.0;
        let mut tmax: f64 = 1.0;

        let mut hit_axis = None;
        let mut hit_is_min = false;

        macro_rules! check_axis {
            ($axis:ident, $dir_axis:ident, $min_axis:ident, $max_axis:ident) => {{
                if dir.$dir_axis.abs() < 1e-8 {
                    if from.$dir_axis < min.$min_axis || from.$dir_axis > max.$max_axis {
                        return None;
                    }
                } else {
                    let inv_d = 1.0 / dir.$dir_axis;
                    let t_near = (min.$min_axis - from.$dir_axis) * inv_d;
                    let t_far = (max.$max_axis - from.$dir_axis) * inv_d;

                    let (t_entry, t_exit, is_min_face) = if inv_d >= 0.0 {
                        (t_near, t_far, true)
                    } else {
                        (t_far, t_near, false)
                    };

                    if t_entry > tmin {
                        tmin = t_entry;
                        hit_axis = Some(stringify!($axis));
                        hit_is_min = is_min_face;
                    }
                    tmax = tmax.min(t_exit);
                    if tmax < tmin {
                        return None;
                    }
                }
            }};
        }

        check_axis!(x, x, x, x);
        check_axis!(y, y, y, y);
        check_axis!(z, z, z, z);

        if tmax < 0.0 || tmin > 1.0 {
            return None;
        }

        let direction = match (hit_axis, hit_is_min) {
            (Some("x"), true) => BlockDirection::West,
            (Some("x"), false) => BlockDirection::East,
            (Some("y"), true) => BlockDirection::Down,
            (Some("y"), false) => BlockDirection::Up,
            (Some("z"), true) => BlockDirection::North,
            (Some("z"), false) => BlockDirection::South,
            _ => {
                if dir.y < 0.0 {
                    BlockDirection::Up
                } else if dir.y > 0.0 {
                    BlockDirection::Down
                } else {
                    BlockDirection::North
                }
            }
        };

        let t_hit = tmin.max(0.0);
        let hit_pos = from + dir * t_hit;
        Some((t_hit, direction, hit_pos))
    }

    /// Clips the segment against the outline shapes of `state`. A shapeless block,
    /// air above all, cannot be hit.
    fn clip_outline_shapes(
        state: &BlockState,
        block_pos: &BlockPos,
        from: Vector3<f64>,
        to: Vector3<f64>,
    ) -> Option<(BlockDirection, Vector3<f64>)> {
        let mut closest_hit: Option<(f64, BlockDirection, Vector3<f64>)> = None;

        for shape in state.get_block_outline_shapes_at(block_pos) {
            let world_min = shape.min.add(&block_pos.0.to_f64());
            let world_max = shape.max.add(&block_pos.0.to_f64());

            if let Some((t, dir, hit_pos)) =
                Self::intersects_aabb_with_hit(from, to, world_min, world_max)
                && closest_hit
                    .as_ref()
                    .is_none_or(|(closest_t, _, _)| t < *closest_t)
            {
                closest_hit = Some((t, dir, hit_pos));
            }
        }

        closest_hit.map(|(_, dir, hit_pos)| (dir, hit_pos))
    }

    pub fn ray_outline_check_detailed(
        &self,
        block_pos: &BlockPos,
        from: Vector3<f64>,
        to: Vector3<f64>,
    ) -> Option<(BlockDirection, Vector3<f64>)> {
        Self::clip_outline_shapes(self.get_block_state(block_pos), block_pos, from, to)
    }

    fn ray_outline_check(
        &self,
        block_pos: &BlockPos,
        from: Vector3<f64>,
        to: Vector3<f64>,
    ) -> (bool, Option<BlockDirection>) {
        if let Some((dir, _)) = self.ray_outline_check_detailed(block_pos, from, to) {
            (true, Some(dir))
        } else {
            let state = self.get_block_state(block_pos);
            if state.outline_shapes.is_empty() {
                (true, None)
            } else {
                (false, None)
            }
        }
    }

    /// Traces a ray through the world, testing blocks and fluids according to `context`.
    /// Vanilla: `BlockGetter.clip(ClipContext)`.
    pub fn clip(
        &self,
        context: &pumpkin_world::clip::ClipContext,
    ) -> pumpkin_world::clip::BlockHitResult {
        pumpkin_world::clip::clip(self, context)
    }

    /// Like [`Self::clip`], but a ray leaving the world border stops at it. The flag says whether
    /// the hit is the border rather than a block.
    pub fn clip_including_border(
        &self,
        context: &pumpkin_world::clip::ClipContext,
    ) -> (pumpkin_world::clip::BlockHitResult, bool) {
        let hit = self.clip(context);
        let Ok(border) = self.worldborder.lock().ignore_poison() else {
            return (hit, false);
        };
        let from = context.from;
        if !border.is_within_bounds(from.x, from.z, 0.0)
            || border.is_within_bounds(hit.location.x, hit.location.z, 0.0)
        {
            return (hit, false);
        }
        let delta = hit.location - from;
        let location = border.clamp_to_bounds(hit.location);
        let border_hit = pumpkin_world::clip::BlockHitResult::hit(
            location,
            BlockDirection::get_nearest(delta.x, delta.y, delta.z),
            BlockPos::floored(location.x, location.y, location.z),
            false,
        );
        (border_hit, true)
    }

    pub fn ray_trace_block(
        &self,
        start_pos: Vector3<f64>,
        end_pos: Vector3<f64>,
        include_fluids: bool,
    ) -> Option<(BlockPos, BlockDirection, Vector3<f64>)> {
        let fluid = if include_fluids {
            pumpkin_world::clip::ClipFluid::Any
        } else {
            pumpkin_world::clip::ClipFluid::None
        };
        let hit = self.clip(&pumpkin_world::clip::ClipContext::new(
            start_pos,
            end_pos,
            pumpkin_world::clip::ClipBlock::Outline,
            fluid,
        ));
        if hit.is_miss {
            None
        } else {
            Some((hit.block_pos, hit.direction, hit.location))
        }
    }

    pub fn ray_trace_entities(
        &self,
        start: Vector3<f64>,
        end: Vector3<f64>,
    ) -> Vec<(Arc<dyn EntityBase>, Vector3<f64>, f64)> {
        if start == end {
            return Vec::new();
        }

        let min_x = start.x.min(end.x) - 1.0;
        let max_x = start.x.max(end.x) + 1.0;
        let min_y = start.y.min(end.y) - 1.0;
        let max_y = start.y.max(end.y) + 1.0;
        let min_z = start.z.min(end.z) - 1.0;
        let max_z = start.z.max(end.z) + 1.0;
        let ray_box = BoundingBox::new(
            Vector3::new(min_x, min_y, min_z),
            Vector3::new(max_x, max_y, max_z),
        );

        let mut hits = Vec::new();

        for entity in self.entities.query(ray_box) {
            let bb = entity.get_entity().bounding_box.load();
            if let Some((t, _, hit_pos)) =
                Self::intersects_aabb_with_hit(start, end, bb.min, bb.max)
            {
                let distance = (hit_pos - start).length();
                hits.push((entity, hit_pos, distance, t));
            }
        }

        for player in self.player_index.query(self.players.load_full(), ray_box) {
            let bb = player.get_entity().bounding_box.load();
            if let Some((t, _, hit_pos)) =
                Self::intersects_aabb_with_hit(start, end, bb.min, bb.max)
            {
                let distance = (hit_pos - start).length();
                hits.push((player as Arc<dyn EntityBase>, hit_pos, distance, t));
            }
        }

        hits.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal));
        hits.into_iter()
            .map(|(ent, hit_pos, dist, _)| (ent, hit_pos, dist))
            .collect()
    }

    /// Returns the closest entity the segment from `start` to `end` hits, or
    /// `None`. Convenience wrapper over [`Self::ray_trace_entities`].
    pub fn ray_trace_entity(
        &self,
        start: Vector3<f64>,
        end: Vector3<f64>,
    ) -> Option<(Arc<dyn EntityBase>, Vector3<f64>, f64)> {
        self.ray_trace_entities(start, end).into_iter().next()
    }

    /// Traces the block grid from `start_pos` to `end_pos` (vanilla
    /// `Block.clip` semantics) and returns the first block the ray actually
    /// passes through whose outline collides and whose `hit_check` returns
    /// true, together with the direction reported for that hit. The start
    /// block is tested like any other; since the ray begins inside it, the
    /// reported direction there is a fallback rather than a true entry face.
    /// Returns `None` when nothing is hit or the ray starts and ends in the
    /// same block.
    pub fn raycast(
        self: &Arc<Self>,
        start_pos: Vector3<f64>,
        end_pos: Vector3<f64>,
        hit_check: impl Fn(&BlockPos, &Arc<Self>) -> bool,
    ) -> Option<(BlockPos, BlockDirection)> {
        if start_pos == end_pos {
            return None;
        }

        let adjust = -1.0e-7f64;
        let to = end_pos.lerp(&start_pos, adjust);
        let from = start_pos.lerp(&end_pos, adjust);

        let mut block = BlockPos::floored(from.x, from.y, from.z);

        if hit_check(&block, self) {
            let (collision, direction) = self.ray_outline_check(&block, from, to);
            if let Some(dir) = direction
                && collision
            {
                return Some((block, dir));
            }
        }

        let difference = to.sub(&from);

        let step = difference.sign();

        let delta = Vector3::new(
            if step.x == 0 {
                f64::MAX
            } else {
                (f64::from(step.x)) / difference.x
            },
            if step.y == 0 {
                f64::MAX
            } else {
                (f64::from(step.y)) / difference.y
            },
            if step.z == 0 {
                f64::MAX
            } else {
                (f64::from(step.z)) / difference.z
            },
        );

        let mut next = Vector3::new(
            delta.x
                * (if step.x > 0 {
                    1.0 - (from.x - from.x.floor())
                } else {
                    from.x - from.x.floor()
                }),
            delta.y
                * (if step.y > 0 {
                    1.0 - (from.y - from.y.floor())
                } else {
                    from.y - from.y.floor()
                }),
            delta.z
                * (if step.z > 0 {
                    1.0 - (from.z - from.z.floor())
                } else {
                    from.z - from.z.floor()
                }),
        );

        while next.x <= 1.0 || next.y <= 1.0 || next.z <= 1.0 {
            let block_direction = match (next.x, next.y, next.z) {
                (x, y, z) if x < y && x < z => {
                    block.0.x += step.x;
                    next.x += delta.x;
                    if step.x > 0 {
                        BlockDirection::West
                    } else {
                        BlockDirection::East
                    }
                }
                (_, y, z) if y < z => {
                    block.0.y += step.y;
                    next.y += delta.y;
                    if step.y > 0 {
                        BlockDirection::Down
                    } else {
                        BlockDirection::Up
                    }
                }
                _ => {
                    block.0.z += step.z;
                    next.z += delta.z;
                    if step.z > 0 {
                        BlockDirection::North
                    } else {
                        BlockDirection::South
                    }
                }
            };

            if hit_check(&block, self) {
                let (collision, direction) = self.ray_outline_check(&block, from, to);
                if collision {
                    if let Some(dir) = direction {
                        return Some((block, dir));
                    }
                    return Some((block, block_direction));
                }
            }
        }

        None
    }

    /// Broadcasts a packet to all players who currently have the target chunk loaded.
    pub fn broadcast_to_chunk<P: ClientPacket>(&self, chunk_pos: Vector2<i32>, packet: &P) {
        let players = self.players.load();

        let recipients = players.iter().filter(|p| {
            p.watched_section
                .load()
                .is_within_distance(chunk_pos.x, chunk_pos.y)
        });

        Self::broadcast_java_players(packet, recipients);
    }

    pub fn broadcast_to_chunk_bedrock<P: BClientPacket>(
        &self,
        chunk_pos: Vector2<i32>,
        packet: &P,
    ) {
        let players = self.players.load();
        let recipients = players.iter().filter_map(|player| {
            if player
                .watched_section
                .load()
                .is_within_distance(chunk_pos.x, chunk_pos.y)
                && let ClientPlatform::Bedrock(client) = player.client.as_ref()
            {
                return Some(client);
            }
            None
        });
        Self::broadcast_bedrock_grouped(packet, recipients);
    }

    pub fn broadcast_to_chunk_editioned<J: ClientPacket, B: BClientPacket>(
        &self,
        chunk_pos: Vector2<i32>,
        je_packet: &J,
        be_packet: &B,
    ) {
        let players = self.players.load();
        let mut java_recipients = Vec::new();
        let mut bedrock_recipients = Vec::new();

        let recipients = players.iter().filter(|p| {
            p.watched_section
                .load()
                .is_within_distance(chunk_pos.x, chunk_pos.y)
        });

        for p in recipients {
            match p.client.as_ref() {
                ClientPlatform::Java(java_client) => java_recipients.push(java_client),
                ClientPlatform::Bedrock(be_client) => bedrock_recipients.push(be_client),
                ClientPlatform::SimulatedPlayer(_) => {}
            }
        }

        Self::broadcast_java_clients(je_packet, java_recipients.into_iter());
        Self::broadcast_bedrock_grouped(be_packet, bedrock_recipients.into_iter());
    }

    /// Broadcasts a packet to chunk watchers, excluding specific players.
    pub fn broadcast_to_chunk_except<P: ClientPacket>(
        &self,
        chunk_pos: Vector2<i32>,
        except: &[uuid::Uuid],
        packet: &P,
    ) {
        let players = self.players.load();

        let recipients = players.iter().filter(|p| {
            if except.contains(&p.get_entity().entity_uuid) {
                return false;
            }
            p.watched_section
                .load()
                .is_within_distance(chunk_pos.x, chunk_pos.y)
        });

        Self::broadcast_java_players(packet, recipients);
    }

    pub fn broadcast_to_chunk_except_editioned<J: ClientPacket, B: BClientPacket>(
        &self,
        chunk_pos: Vector2<i32>,
        except: &[uuid::Uuid],
        je_packet: &J,
        be_packet: &B,
    ) {
        let players = self.players.load();
        let recipients = players.iter().filter(|p| {
            if except.contains(&p.get_entity().entity_uuid) {
                return false;
            }
            p.watched_section
                .load()
                .is_within_distance(chunk_pos.x, chunk_pos.y)
        });

        let mut java_recipients = Vec::new();
        let mut bedrock_recipients = Vec::new();

        for p in recipients {
            match p.client.as_ref() {
                ClientPlatform::Java(java_client) => java_recipients.push(java_client),
                ClientPlatform::Bedrock(be_client) => bedrock_recipients.push(be_client),
                ClientPlatform::SimulatedPlayer(_) => {}
            }
        }

        Self::broadcast_java_clients(je_packet, java_recipients.into_iter());
        Self::broadcast_bedrock_grouped(be_packet, bedrock_recipients.into_iter());
    }

    pub fn emit_game_event(&self, event_key: impl Into<String>, position: Vector3<f64>) {
        self.emit_game_event_with_context(
            event_key,
            position,
            &game_event::GameEventContext::new(None, None),
        );
    }

    pub fn emit_game_event_with_context(
        &self,
        event_key: impl Into<String>,
        position: Vector3<f64>,
        context: &game_event::GameEventContext<'_>,
    ) {
        let mut event = crate::plugin::api::events::world::generic_game::GenericGameEvent::new(
            event_key.into(),
            position,
        );
        if let Some(server) = self.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        if event.cancelled {
            return;
        }
        if let Some(kind) = pumpkin_data::game_event::GameEvent::from_name(&event.event_key) {
            self.post_game_event(kind, event.position, context);
        }
    }

    pub async fn unload(self: &Arc<Self>) {
        let event =
            crate::plugin::api::events::world::world_load::WorldUnloadEvent::new(self.clone());
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire(&server, event).await;
        }
    }

    async fn save_forced_chunks(&self) -> Result<(), String> {
        // Two saves at once would also share the temporary file.
        let _saving = self.forced_chunks_save.lock().await;
        let forced_chunks = self
            .forced_chunks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let folder = self.level.level_folder.dim_folder.clone();
        tokio::task::spawn_blocking(move || {
            pumpkin_world::world_info::data_files::write_forced_chunks(&folder, forced_chunks)
        })
        .await
        .map_err(|err| err.to_string())
        .and_then(|result| result.map_err(|err| err.to_string()))
        .map_err(|err| format!("Failed to save forced chunks: {err}"))
    }

    async fn snapshot_entities(&self) {
        let live_chunks = || -> FxHashSet<_> {
            self.level
                .live_entity_chunk_positions()
                .into_iter()
                .collect()
        };
        // Validate the live set around the registry read, before writing any records.
        // An entity can move across chunks, so retry the entire scope together.
        let mut live = live_chunks();
        let entities = loop {
            let entities = self.entities.load_full();
            let current = live_chunks();
            if current.is_subset(&live) {
                break entities;
            }
            live = current;
            tokio::task::yield_now().await;
        };
        self.save_entities_by_chunk(&entities, live, false).await;
    }

    async fn snapshot_dragon_fight(&self) -> Result<Option<NbtCompound>, String> {
        let Some(mutex) = &self.dragon_fight else {
            self.snapshot_entities().await;
            return Ok(None);
        };
        let lock = || {
            mutex
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        // A crystal removal can invalidate the first snapshot. Retry once for the
        // aborted ritual, but never wait on a plugin that is itself calling save-all.
        for _ in 0..2 {
            let (revision, data, arena) = {
                let fight = lock();
                if fight.arena_updates != 0 {
                    return Err("Dragon arena update in progress".into());
                }
                let arena = if fight.is_respawning() || fight.arena_revision != 0 {
                    fight.arena_chunks().collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                (fight.arena_revision, fight.save(), arena)
            };
            self.snapshot_entities().await;
            if !arena.is_empty() {
                self.level
                    .save_chunk_snapshot(&arena)
                    .await
                    .map_err(|err| format!("Failed to save dragon arena: {err}"))?;
            }
            let mut fight = lock();
            if fight.arena_revision == revision && fight.arena_updates == 0 {
                fight.arena_revision = 0;
                if !fight.is_respawning() {
                    fight.respawn_crystals.clear();
                }
                return Ok(Some(data));
            }
        }
        Err("Dragon arena changed during save".into())
    }

    async fn save_dimension_data(&self) -> Result<(), String> {
        self.write_dimension_data().await?;
        if self.dragon_fight.is_none()
            && self.dimension.minecraft_name == Dimension::THE_END.minecraft_name
        {
            return Err("Dragon fight disabled because its save could not be loaded".into());
        }
        Ok(())
    }

    async fn write_dimension_data(&self) -> Result<(), String> {
        let _save_guard = self.dimension_data_save_lock.lock().await;
        let raids_data = {
            let _raids_tick = self
                .raids_tick_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.raids
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .to_save_data()
        };
        let worldborder = self
            .worldborder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .to_nbt();
        let weather = self
            .weather
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .to_nbt();
        let snapshot = self.snapshot_dragon_fight().await;
        self.level.save_entity_chunks().await;
        let folder = self.level.level_folder.dim_folder.clone();
        tokio::task::spawn_blocking(move || {
            let raids = pumpkin_world::world_info::data_files::write_raids(&folder, &raids_data)
                .map_err(|err| format!("Failed to save raids: {err}"));
            let border = pumpkin_world::world_info::data_files::write_saved_data(
                &folder,
                border::SAVE_FILE,
                worldborder,
            )
            .map_err(|err| format!("Failed to save the world border: {err}"));
            let weather = pumpkin_world::world_info::data_files::write_saved_data(
                &folder,
                weather::SAVE_FILE,
                weather,
            )
            .map_err(|err| format!("Failed to save the weather: {err}"));
            if let Some(data) = snapshot? {
                pumpkin_world::world_info::data_files::write_saved_data(
                    &folder,
                    dragon_fight::SAVE_FILE,
                    data,
                )
                .map_err(|err| format!("Failed to save dragon fight: {err}"))?;
            }
            raids.and(border).and(weather)
        })
        .await
        .map_err(|err| format!("Dimension save task failed: {err}"))?
    }

    pub(crate) async fn save_custom_data(&self) -> Result<(), String> {
        let _save_guard = self.dimension_data_save_lock.lock().await;
        let data = self
            .custom_data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let folder = &self.level.level_folder;
        let path = folder.dim_folder.join(CUSTOM_DATA_FILE);
        let shared = shared_custom_data(folder, &self.dimension);
        let save = move || {
            // An empty file keeps the shared one from being read again.
            if data.is_empty() && !path.exists() && !shared.is_some_and(|shared| shared.exists()) {
                return Ok(());
            }
            pumpkin_world::chunk::io::write_file_atomically(
                &path,
                &pumpkin_nbt::Nbt::from(data).write(),
                true,
            )
        };
        tokio::task::spawn_blocking(save)
            .await
            .map_err(|err| err.to_string())
            .and_then(|result| result.map_err(|err| err.to_string()))
            .map_err(|err| format!("Failed to save the data of plugins: {err}"))
    }

    pub async fn save(self: &Arc<Self>) -> Result<(), String> {
        // The containers, then the entities, before this waits for a file: the less time between
        // them, the fewer items a crash can double or delete.
        let chunks: Vec<Vector2<i32>> = self
            .block_entities
            .iter()
            .map(|chunk_block_entities| *chunk_block_entities.key())
            .collect();
        for chunk_pos in chunks {
            self.save_block_entities(chunk_pos);
        }
        let chunks = self.level.request_save();
        let result = self.save_dimension_data().await;

        let result = result
            .and(self.save_forced_chunks().await)
            .and(self.save_poi().await)
            .and(self.save_custom_data().await);

        result.and(self.level.finish_save(chunks).await)?;
        let save_event = crate::plugin::api::events::world::world_save::WorldSaveEvent::new(
            format!("{:?}", self.dimension),
            self.clone(),
        );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire(&server, save_event).await;
        }
        Ok(())
    }

    pub fn set_custom_data(&self, namespace: &str, key: &str, value: pumpkin_nbt::tag::NbtTag) {
        let mut custom_data = self
            .custom_data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut namespace_data = custom_data
            .child_tags
            .remove(namespace)
            .and_then(|tag| match tag {
                pumpkin_nbt::tag::NbtTag::Compound(compound) => Some(compound),
                _ => None,
            })
            .unwrap_or_default();

        namespace_data.child_tags.insert(key.into(), value);
        custom_data.child_tags.insert(
            namespace.into(),
            pumpkin_nbt::tag::NbtTag::Compound(namespace_data),
        );
    }

    pub fn get_custom_data(&self, namespace: &str, key: &str) -> Option<pumpkin_nbt::tag::NbtTag> {
        let custom_data = self
            .custom_data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        custom_data
            .get(namespace)?
            .extract_compound()?
            .get(key)
            .cloned()
    }

    pub fn remove_custom_data(&self, namespace: &str, key: &str) {
        let mut custom_data = self
            .custom_data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let Some(pumpkin_nbt::tag::NbtTag::Compound(mut namespace_data)) =
            custom_data.child_tags.remove(namespace)
        else {
            return;
        };

        namespace_data.child_tags.remove(key);
        if !namespace_data.is_empty() {
            custom_data.child_tags.insert(
                namespace.into(),
                pumpkin_nbt::tag::NbtTag::Compound(namespace_data),
            );
        }
    }

    pub fn has_custom_data(&self, namespace: &str, key: &str) -> bool {
        self.get_custom_data(namespace, key).is_some()
    }

    pub fn set_block_entity_custom_data(
        &self,
        pos: &BlockPos,
        namespace: &str,
        key: &str,
        value: pumpkin_nbt::tag::NbtTag,
    ) {
        let mut entry = self.custom_block_entity_data.entry(*pos).or_default();
        let mut namespace_data = entry
            .child_tags
            .remove(namespace)
            .and_then(|tag| match tag {
                pumpkin_nbt::tag::NbtTag::Compound(compound) => Some(compound),
                _ => None,
            })
            .unwrap_or_default();

        namespace_data.child_tags.insert(key.into(), value);
        entry.child_tags.insert(
            namespace.into(),
            pumpkin_nbt::tag::NbtTag::Compound(namespace_data),
        );
    }

    pub fn get_block_entity_custom_data(
        &self,
        pos: &BlockPos,
        namespace: &str,
        key: &str,
    ) -> Option<pumpkin_nbt::tag::NbtTag> {
        self.custom_block_entity_data
            .get(pos)?
            .get(namespace)?
            .extract_compound()?
            .get(key)
            .cloned()
    }

    pub fn remove_block_entity_custom_data(&self, pos: &BlockPos, namespace: &str, key: &str) {
        if let Some(mut entry) = self.custom_block_entity_data.get_mut(pos) {
            let Some(pumpkin_nbt::tag::NbtTag::Compound(mut namespace_data)) =
                entry.child_tags.remove(namespace)
            else {
                return;
            };

            namespace_data.child_tags.remove(key);
            if !namespace_data.is_empty() {
                entry.child_tags.insert(
                    namespace.into(),
                    pumpkin_nbt::tag::NbtTag::Compound(namespace_data),
                );
            }
        }
    }

    pub fn has_block_entity_custom_data(&self, pos: &BlockPos, namespace: &str, key: &str) -> bool {
        self.get_block_entity_custom_data(pos, namespace, key)
            .is_some()
    }

    pub fn populate_chunk(&self, chunk_pos: Vector2<i32>) {
        let populate_event =
            crate::plugin::api::events::world::chunk_populate::ChunkPopulateEvent::new(chunk_pos);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, populate_event);
        }
    }

    /// Tells the plugins that the chunk is gone.
    pub fn unload_chunk(self: &Arc<Self>, chunk_pos: Vector2<i32>) {
        let unload_event = crate::plugin::api::events::world::chunk_unload::ChunkUnloadEvent::new(
            self.clone(),
            chunk_pos,
        );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, unload_event);
        }
    }

    pub fn load_entities(&self, chunk_pos: Vector2<i32>, entity_count: usize) {
        let load_event = crate::plugin::api::events::world::entities_load::EntitiesLoadEvent::new(
            chunk_pos,
            entity_count,
        );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, load_event);
        }
    }

    pub fn unload_entities(&self, chunk_pos: Vector2<i32>, entity_count: usize) {
        let unload_event =
            crate::plugin::api::events::world::entities_unload::EntitiesUnloadEvent::new(
                chunk_pos,
                entity_count,
            );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, unload_event);
        }
    }

    #[must_use]
    pub fn get_loot_table(&self, key: &str) -> Option<crate::world::loot::LootTableHandle> {
        self.server.upgrade().map_or_else(
            || {
                let full_key = if key.contains(':') {
                    key.to_string()
                } else {
                    format!("minecraft:{key}")
                };
                pumpkin_data::loot_table::get_loot_table(key)
                    .or_else(|| pumpkin_data::loot_table::get_loot_table(&full_key))
                    .map(crate::world::loot::LootTableHandle::Static)
            },
            |server| server.datapack_manager.get_loot_table(key),
        )
    }

    pub fn generate_loot(&self, loot_table: String) {
        let loot_event =
            crate::plugin::api::events::world::loot_generate::LootGenerateEvent::new(loot_table);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, loot_event);
        }
    }

    /// Moves the time of the world, unless a plugin is against it. Returns the time then,
    /// `None` if one was.
    pub fn skip_time(self: &Arc<Self>, amount: i64, reason: TimeSkipReason) -> Option<i64> {
        self.ask_for_time(amount, reason)
            .map(|amount| self.change_time(|now| now.saturating_add(amount).max(0)))
    }

    /// Like [`Self::skip_time`], to an exact time.
    pub fn skip_time_to(self: &Arc<Self>, time: i64, reason: TimeSkipReason) -> Option<i64> {
        let wanted = time - self.get_time_of_day();
        self.ask_for_time(wanted, reason)
            .map(|amount| self.change_time(|_| time.saturating_add(amount - wanted).max(0)))
    }

    /// The amount that the plugins allow, `None` if they are against it.
    fn ask_for_time(self: &Arc<Self>, amount: i64, reason: TimeSkipReason) -> Option<i64> {
        if let Some(server) = self.server.upgrade() {
            let event = server.plugin_manager.fire_blocking(
                &server,
                crate::plugin::api::events::world::time_skip::TimeSkipEvent::new(
                    self.clone(),
                    reason,
                    amount,
                ),
            );
            return (!event.cancelled).then_some(event.skip_amount);
        }
        Some(amount)
    }

    pub fn trigger_raid(&self, pos: BlockPos) {
        let raid_event = crate::plugin::api::events::raid::raid_trigger::RaidTriggerEvent::new(pos);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, raid_event);
        }
    }

    pub fn spawn_raid_wave(&self, wave: u32, pos: BlockPos) {
        let wave_event =
            crate::plugin::api::events::raid::raid_spawn_wave::RaidSpawnWaveEvent::new(wave, pos);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, wave_event);
        }
    }

    pub fn finish_raid(&self, victory: bool) {
        let raid_event =
            crate::plugin::api::events::raid::raid_finish::RaidFinishEvent::new(victory);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, raid_event);
        }
    }

    pub fn stop_raid(&self, reason: String) {
        let raid_event = crate::plugin::api::events::raid::raid_stop::RaidStopEvent::new(reason);
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, raid_event);
        }
    }

    pub fn async_structure_generate(
        &self,
        world_name: String,
        structure_name: String,
        pos: BlockPos,
    ) {
        let event = crate::plugin::api::events::world::async_structure_generate::AsyncStructureGenerateEvent::new(
            world_name,
            structure_name,
            pos,
        );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, event);
        }
    }

    pub fn async_structure_spawn(&self, world_name: String, structure_name: String, pos: BlockPos) {
        let event =
            crate::plugin::api::events::world::async_structure_spawn::AsyncStructureSpawnEvent::new(
                world_name,
                structure_name,
                pos,
            );
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(&server, event);
        }
    }
}

impl BlockAccessor for World {
    fn get_block(&self, position: &BlockPos) -> &'static Block {
        self.get_block_state_id_if_loaded(position)
            .map_or(&Block::AIR, Block::from_state_id)
    }
    fn get_block_state(&self, position: &BlockPos) -> &'static BlockState {
        self.get_block_state_id_if_loaded(position)
            .map_or(Block::AIR.default_state, BlockState::from_id)
    }

    fn get_block_state_id(&self, position: &BlockPos) -> BlockStateId {
        self.get_block_state_id_if_loaded(position)
            .unwrap_or(Block::AIR.default_state.id)
    }

    fn get_block_and_state(&self, position: &BlockPos) -> (&'static Block, &'static BlockState) {
        let id = self
            .get_block_state_id_if_loaded(position)
            .unwrap_or(Block::AIR.default_state.id);
        BlockState::from_id_with_block(id)
    }
}

fn bedrock_block_breaking_rate(speed: f32) -> i32 {
    (speed.clamp(0.0, 1.0) * f32::from(u16::MAX)) as i32
}

/// Fixed radius-8 spawning footprint around every player that loads chunks,
/// independent of simulation distance.
fn natural_spawn_chunk_count(player_chunks: impl Iterator<Item = Vector2<i32>>) -> i32 {
    let offsets =
        pumpkin_data::chunk_view_lut::get_chebyshev_square(natural_spawner::SPAWN_DISTANCE_CHUNK);
    let mut chunks = FxHashSet::default();
    for center in player_chunks {
        for &(dx, dz) in offsets {
            chunks.insert(center.add_raw(i32::from(dx), i32::from(dz)));
        }
    }
    chunks.len() as i32
}

#[derive(Default)]
struct NaturalSpawnChunkCache {
    player_chunks: Vec<Vector2<i32>>,
    count: i32,
}

impl NaturalSpawnChunkCache {
    fn count(&mut self, mut player_chunks: Vec<Vector2<i32>>) -> i32 {
        player_chunks.sort_unstable_by_key(|pos| (pos.x, pos.y));
        player_chunks.dedup();
        if self.player_chunks != player_chunks {
            self.count = natural_spawn_chunk_count(player_chunks.iter().copied());
            self.player_chunks = player_chunks;
        }
        self.count
    }
}

/// Vanilla `ServerChunkCache.tickChunks` gates persistent categories on game
/// time, so daylight changes do not shift the 400-tick schedule.
fn spawn_persistent(world: &World) -> bool {
    world.world_age_passed(400)
}

fn spawn_list_for_tick(
    world: &World,
    spawn_state: &SpawnState,
    spawn_mobs: bool,
    spawn_enemies: bool,
) -> Vec<&'static MobCategory> {
    let spawn_passives = spawn_persistent(world) && spawn_mobs;
    natural_spawner::get_filtered_spawning_categories(
        spawn_state,
        world,
        spawn_mobs,
        spawn_enemies,
        spawn_passives,
    )
}

impl ChunkSaveHook for World {
    fn before_chunk_save(&self, chunk: &ChunkData, unloading: bool) {
        self.sync_block_entities_to_chunk(chunk, unloading);
    }
}

pub struct WorldPortal(pub Arc<World>);

// Pure Beauty :cap:
impl WorldPortalExt for WorldPortal {
    fn can_place_at(
        &self,
        block: &pumpkin_data::Block,
        state: &BlockState,
        block_accessor: &dyn BlockAccessor,
        block_pos: &BlockPos,
    ) -> bool {
        self.0.block_registry.can_place_at(
            None,
            None,
            block_accessor,
            None,
            block,
            state,
            block_pos,
            None,
            None,
        )
    }

    fn mirror(&self, block: &Block, state_id: BlockStateId, mirror: Mirror) -> &'static BlockState {
        self.0.block_registry.mirror(block, state_id, mirror)
    }

    fn rotate(
        &self,
        block: &Block,
        state_id: BlockStateId,
        rotation: Rotation,
    ) -> &'static BlockState {
        self.0.block_registry.rotate(block, state_id, rotation)
    }

    fn spawn_mobs_for_chunk_generation(
        &self,
        cache: &mut dyn GenerationCache,
        biome: &'static Biome,
        chunk_x: i32,
        chunk_z: i32,
    ) {
        let _unheard = Unheard::enter();
        natural_spawner::spawn_mobs_for_chunk_generation(&self.0, cache, biome, chunk_x, chunk_z);
    }

    fn spawn_structure_entities(&self, entities: Vec<(NbtCompound, &'static Biome, bool)>) {
        let _unheard = Unheard::enter();
        for (nbt, biome, finalize) in entities {
            self.0.spawn_structure_entity(nbt, Some(biome), finalize);
        }
    }
}

struct CubicCurve {
    a: f32,
    b: f32,
    c: f32,
}

impl CubicCurve {
    fn new(v1: f32, v2: f32) -> Self {
        Self {
            a: 3.0 * v1 - 3.0 * v2 + 1.0,
            b: -6.0 * v1 + 3.0 * v2,
            c: 3.0 * v1,
        }
    }

    fn sample(&self, t: f32) -> f32 {
        ((self.a * t + self.b) * t + self.c) * t
    }

    fn sample_gradient(&self, t: f32) -> f32 {
        (3.0 * self.a * t + 2.0 * self.b) * t + self.c
    }
}

/// Calculates the celestial (sun) angle fraction in `[0.0, 1.0]`.
/// Matches vanilla 26.2 `EnvironmentAttributes.SUN_ANGLE` easing with `symmetricCubicBezier(0.362, 0.241)`.
#[must_use]
pub fn calculate_celestial_angle(time_of_day: i64) -> f32 {
    let ticks = time_of_day.rem_euclid(24000);
    let alpha = if ticks < 6000 {
        (ticks + 18000) as f32 / 24000.0
    } else {
        (ticks - 6000) as f32 / 24000.0
    };

    let x_curve = CubicCurve::new(0.362, 0.638);
    let y_curve = CubicCurve::new(0.241, 0.759);

    let mut t = alpha;
    let mut solved = false;
    for _ in 0..4 {
        let error = x_curve.sample(t) - alpha;
        if error.abs() < 1e-5 {
            solved = true;
            break;
        }
        let gradient = x_curve.sample_gradient(t);
        if gradient < 1e-5 {
            break;
        }
        t -= (error / gradient).clamp(-0.25, 0.25);
    }

    if !solved {
        let mut t0 = 0.0f32;
        let mut t1 = 1.0f32;
        for _ in 0..64 {
            if t0 >= t1 {
                break;
            }
            let error = x_curve.sample(t) - alpha;
            if error.abs() < 1e-5 {
                break;
            }
            if error < 0.0 {
                t0 = t;
            } else {
                t1 = t;
            }
            t = f32::midpoint(t1, t0);
        }
    }

    y_curve.sample(t)
}

fn saving_vehicle(entity: &dyn EntityBase) -> Option<Arc<dyn EntityBase>> {
    entity.get_entity().get_vehicle().filter(|vehicle| {
        vehicle.get_player().is_none() && entity.get_entity().is_saved_with(vehicle.get_entity())
    })
}

/// The entity whose record holds this one.
fn saving_root(mut entity: Arc<dyn EntityBase>) -> Arc<dyn EntityBase> {
    while let Some(vehicle) = saving_vehicle(entity.as_ref()) {
        entity = vehicle;
    }
    entity
}

fn is_record_of(record: &NbtCompound, entities: &[Uuid]) -> bool {
    record
        .get_uuid("UUID")
        .is_some_and(|uuid| entities.contains(&uuid))
}

/// A live chunk's records were already spawned, so `fresh` replaces them. Otherwise the
/// records are the only copy of unspawned entities, so they stay and are only replaced by UUID.
fn merge_entity_records(data: &mut Vec<NbtCompound>, live: bool, fresh: Vec<NbtCompound>) {
    if live {
        *data = fresh;
        return;
    }

    for record in fresh {
        if let Some(uuid) = record.get_uuid("UUID") {
            data.retain(|existing| existing.get_uuid("UUID") != Some(uuid));
        }
        data.push(record);
    }
}

fn block_entity_nbt(block_entity: &dyn BlockEntity) -> NbtCompound {
    let mut nbt = NbtCompound::new();
    block_entity.write_internal(&mut nbt);
    nbt
}

#[cfg(test)]
mod tests;
