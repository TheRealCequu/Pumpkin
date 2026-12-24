use crate::chunk_system::{
    ChunkListener, ChunkLoading, GenerationSchedule, LevelChannel, REFUSED_RETRY_DELAY,
};
use crate::generation::generator::WorldGenerator;
use crate::lighting::DynamicLightEngine;
use crate::world_info::{Generator, data_files::read_world_gen_settings};
use crate::{
    chunk::{
        ChunkData, ChunkEntityData, ChunkReadingError,
        io::{
            Dirtiable, FileIO, LoadedData,
            converter::{ChunkConversionError, RegionFormat, convert_folder},
            file_manager::{ChunkFileManager, LevelFileIO},
            write_failed,
        },
        palette::has_random_ticking_fluid,
    },
    generation::get_world_gen_with_all_settings,
    tick::{
        ChunkTickMerge, MAX_SCHEDULED_TICKS_PER_TICK, OrderedTick, ScheduledTick, TickArea,
        TickClock, TickPriority, order, scheduler::ChunkTickScheduler,
    },
    world::WorldPortalExt,
};
use arc_swap::ArcSwap;
use crossbeam::queue::SegQueue;
use dashmap::{DashMap, DashSet, Entry};
use pumpkin_config::{chunk::ChunkConfig, lighting::LightingEngineConfig, world::LevelConfig};
use pumpkin_data::biome::Biome;
use pumpkin_data::dimension::Dimension;
use pumpkin_data::{Block, BlockStateId, block_properties::has_random_ticks, fluid::Fluid};
use pumpkin_region::Section;
use pumpkin_util::math::{position::BlockPos, vector2::Vector2, vector3::Vector3};
use pumpkin_util::world_seed::Seed;
use rand::{Rng, SeedableRng, rngs::SmallRng};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, Weak};
use std::time::Duration;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    thread,
};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, trace, warn};
// use tokio::runtime::Handle;
use tokio::{
    select,
    sync::{
        mpsc::{self, Receiver},
        oneshot,
    },
    task::JoinHandle,
};
use tokio_util::task::TaskTracker;

pub type SyncChunk = Arc<ChunkData>;
pub type SyncEntityChunk = Arc<ChunkEntityData>;
/// Answered once the chunks are on the disk, and dropped if the level closes before.
pub(crate) type SaveRequest = oneshot::Sender<Result<(), String>>;

/// Flushes world-owned chunk state (such as live block entities) into `chunk`
/// immediately before it is persisted or unloaded.
pub trait ChunkSaveHook: Send + Sync {
    fn before_chunk_save(&self, chunk: &ChunkData, unloading: bool);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadedChunkChange {
    Loaded {
        pos: Vector2<i32>,
        /// It has just been generated.
        new: bool,
    },
    Unloaded(Vector2<i32>),
}

pub type ChunkSaver = LevelFileIO<ChunkData>;

pub type EntitySaver = LevelFileIO<ChunkEntityData>;

/// The `Level` module provides functionality for working with chunks within or outside a Minecraft world.
///
/// Key features include:
///
/// - **Chunk Loading:** Efficiently loads chunks from disk.
/// - **Chunk Caching:** Stores accessed chunks in memory for faster access.
/// - **Chunk Generation:** Generates new chunks on-demand using a specified `WorldGenerator`.
///
/// For more details on world generation, refer to the `WorldGenerator` module.
pub struct Level {
    pub seed: Seed,
    biome_zoom_seed: i64,
    pub world_portal: ArcSwap<Option<Arc<dyn WorldPortalExt>>>,
    pub chunk_save_hook: ArcSwap<Option<Weak<dyn ChunkSaveHook>>>,
    pub level_folder: Arc<LevelFolder>,
    pub lighting_config: LightingEngineConfig,

    /// Counts the number of ticks that have been scheduled for this world
    schedule_tick_counts: AtomicU64,
    /// Counts the ticks of the level itself, for chunks without a region clock.
    tick_clock: AtomicI64,
    /// The clock of the region a chunk belongs to, if any.
    region_clock: OnceLock<RegionClockSource>,

    // Chunks that are paired with chunk watchers. When a chunk is no longer watched, it is removed
    // from the loaded chunks map and sent to the underlying ChunkIO
    pub loaded_chunks: Arc<DashMap<Vector2<i32>, SyncChunk, FxBuildHasher>>,
    /// Chunks whose last loading failed, until one succeeds.
    pub failed_chunks: Arc<DashSet<Vector2<i32>, FxBuildHasher>>,
    pub(crate) io_lock: crate::chunk_system::IOLock,
    pub(crate) loaded_chunk_changes: Arc<SegQueue<LoadedChunkChange>>,
    pub(crate) finishing_veins: Mutex<FxHashSet<Vector2<i32>>>,
    /// The areas that are ticking. Collecting a scheduled tick takes it out of its chunk, and
    /// what unloads is saved before the tick is done with it, so no chunk there may unload.
    /// Vanilla unloads only between ticks.
    ticking_areas: Mutex<Vec<UnloadHoldArea>>,
    loaded_entity_chunks: Arc<DashMap<Vector2<i32>, SyncEntityChunk, FxBuildHasher>>,
    /// Chunks that may hold scheduled ticks. Lock order: `loaded_chunks` shard, this set, then
    /// a scheduler.
    scheduled_chunks: ScheduledChunks,
    /// Entity chunks loaded or unloaded since the last level tick started.
    entity_tick_updates: Mutex<FxHashSet<Vector2<i32>>>,
    /// Chunks whose entities were live at the start of this level tick. Not stored in the
    /// entity chunk, which a cleanup task can evict mid-tick.
    entity_ready_chunks: RwLock<FxHashSet<Vector2<i32>>>,
    pub chunk_loading: Mutex<ChunkLoading>,

    chunk_watchers: Arc<DashMap<Vector2<i32>, usize, FxBuildHasher>>,

    pub chunk_saver: Arc<ChunkSaver>,
    entity_saver: Arc<EntitySaver>,

    pub world_gen: ArcSwap<WorldGenerator>,
    /// Asked before the world generator. The benchmark sets it.
    pub chunk_source: OnceLock<ChunkSource>,

    /// Handles runtime lighting updates
    pub light_engine: DynamicLightEngine,

    /// Tracks tasks associated with this world instance
    tasks: TaskTracker,
    pub rt_handle: OnceLock<tokio::runtime::Handle>,
    pub chunk_system_tasks: TaskTracker,
    /// Notification that interrupts tasks for shutdown
    pub cancel_token: CancellationToken,

    pub shut_down_chunk_system: AtomicBool,
    pub should_save: AtomicBool,
    save_requests: crossbeam::channel::Sender<SaveRequest>,
    pub should_unload: AtomicBool,
    /// Whether periodic autosaving is enabled. Toggled by `/save-off` and `/save-on`;
    /// a manual `/save-all` still saves while this is `false`.
    pub save_enabled: AtomicBool,
    /// While `/save-off` is active, chunks stay loaded instead of being written, so that the
    /// files can be copied. Only a save on request and the stop write them.
    pub writes_held: AtomicBool,

    pending_entity_generations: Arc<DashMap<Vector2<i32>, Vec<oneshot::Sender<SyncEntityChunk>>>>,

    pub level_channel: Arc<LevelChannel>,
    pub thread_tracker: Mutex<Vec<thread::JoinHandle<()>>>,
    pub chunk_listener: Arc<ChunkListener>,
}

/// Makes up chunks that were never saved, instead of the world generator.
pub type ChunkSource = Box<dyn Fn(Vector2<i32>) -> Option<SyncChunk> + Send + Sync>;

type RegionClockSource = Box<dyn Fn(Vector2<i32>) -> Option<TickClock> + Send + Sync>;

/// The chunks that a tick reaches.
#[derive(Clone)]
pub enum UnloadHoldArea {
    Everything,
    Chunk(Vector2<i32>),
    /// The block ticking range of these entity ticking chunks, which lies in the sections.
    Region {
        sections: Arc<FxHashSet<Section>>,
        active_chunks: Arc<FxHashSet<Vector2<i32>>>,
    },
}

impl UnloadHoldArea {
    fn contains(&self, pos: Vector2<i32>) -> bool {
        match self {
            Self::Everything => true,
            Self::Chunk(chunk) => *chunk == pos,
            Self::Region {
                sections,
                active_chunks,
            } => {
                sections.contains(&pumpkin_region::section_of(pos.x, pos.y))
                    && Level::in_block_ticking_range(pos, active_chunks)
            }
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Everything, Self::Everything) => true,
            (Self::Chunk(chunk), Self::Chunk(other)) => chunk == other,
            (
                Self::Region { active_chunks, .. },
                Self::Region {
                    active_chunks: other,
                    ..
                },
            ) => Arc::ptr_eq(active_chunks, other),
            _ => false,
        }
    }
}

const SCHEDULED_CHUNK_SHARDS: usize = 64;

/// Chunks that may hold scheduled ticks, grouped by region section so regions don't wait for
/// each other and only visit their own chunks.
struct ScheduledChunks {
    shards: [Mutex<FxHashMap<Section, FxHashSet<Vector2<i32>>>>; SCHEDULED_CHUNK_SHARDS],
}

impl Default for ScheduledChunks {
    fn default() -> Self {
        Self {
            shards: std::array::from_fn(|_| Mutex::default()),
        }
    }
}

impl ScheduledChunks {
    fn lock(&self, (x, z): Section) -> MutexGuard<'_, FxHashMap<Section, FxHashSet<Vector2<i32>>>> {
        let shard = (x & 7) as usize | ((z & 7) as usize) << 3;
        self.shards[shard]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn insert(&self, pos: Vector2<i32>) {
        let section = pumpkin_region::section_of(pos.x, pos.y);
        self.lock(section).entry(section).or_default().insert(pos);
    }

    /// Removes the chunk if it is still `idle` once no one else can insert it.
    fn remove_if(&self, pos: Vector2<i32>, idle: impl FnOnce() -> bool) {
        let section = pumpkin_region::section_of(pos.x, pos.y);
        let mut shard = self.lock(section);
        if !idle() {
            return;
        }
        if let Some(chunks) = shard.get_mut(&section) {
            chunks.remove(&pos);
            if chunks.is_empty() {
                shard.remove(&section);
            }
        }
    }

    fn extend(&self, sections: Option<&FxHashSet<Section>>, out: &mut Vec<Vector2<i32>>) {
        if let Some(sections) = sections {
            for section in sections {
                if let Some(chunks) = self.lock(*section).get(section) {
                    out.extend(chunks);
                }
            }
        } else {
            for shard in &self.shards {
                let shard = shard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                out.extend(shard.values().flatten());
            }
        }
    }
}

/// Ticks due this level tick. Reused between ticks so the buffers keep their capacity.
#[derive(Default)]
pub struct TickData {
    pub block_ticks: Vec<OrderedTick<&'static Block>>,
    pub fluid_ticks: Vec<OrderedTick<&'static Fluid>>,
    pub random_ticks: Vec<RandomTickSample>,
    pub chunks_waiting_for_entities: Vec<Vector2<i32>>,
    scheduled_chunks: Vec<Vector2<i32>>,
    entity_tick_updates: FxHashSet<Vector2<i32>>,
    merge: ChunkTickMerge,
}

impl TickData {
    pub fn clear(&mut self) {
        self.block_ticks.clear();
        self.fluid_ticks.clear();
        self.random_ticks.clear();
        self.scheduled_chunks.clear();
        self.chunks_waiting_for_entities.clear();
    }
}

#[derive(Clone, Copy)]
pub struct RandomTickSample {
    pub position: BlockPos,
    pub tick_block: bool,
    pub tick_fluid: bool,
}

pub struct LevelFolder {
    pub root_folder: PathBuf,
    pub dim_folder: PathBuf,
    pub region_folder: PathBuf,
    pub entities_folder: PathBuf,
    pub poi_folder: PathBuf,
}

/// Defers unload of a generated vein's owner while its pending work is
/// recorded, or of a neighboring chunk while water can flow into it.
pub struct VeinOwner<'a> {
    level: &'a Level,
    pos: Vector2<i32>,
}

impl Drop for VeinOwner<'_> {
    fn drop(&mut self) {
        self.level
            .finishing_veins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.pos);
    }
}

/// Defers chunk unloads while something ticks. See [`Level::hold_unloads`].
pub struct UnloadHold<'a> {
    level: &'a Level,
    area: UnloadHoldArea,
}

impl Drop for UnloadHold<'_> {
    fn drop(&mut self) {
        self.level.release_unloads(&self.area);
    }
}

/// Keeps one chunk loaded. See [`Level::hold_chunk`].
pub struct ChunkHold {
    level: Arc<Level>,
    pos: Vector2<i32>,
}

impl Drop for ChunkHold {
    fn drop(&mut self) {
        self.level.release_unloads(&UnloadHoldArea::Chunk(self.pos));
    }
}

/// The unload checks, locked so the scheduler can unpublish a chunk before any of them change.
pub(crate) struct UnloadGate<'a> {
    veins: std::sync::MutexGuard<'a, FxHashSet<Vector2<i32>>>,
    ticking_areas: std::sync::MutexGuard<'a, Vec<UnloadHoldArea>>,
}

impl UnloadGate<'_> {
    pub(crate) fn defers(&self, pos: Vector2<i32>) -> bool {
        self.ticking_areas.iter().any(|area| area.contains(pos)) || self.veins.contains(&pos)
    }
}

impl LevelFolder {
    pub fn open(
        root_folder: PathBuf,
        dimension: &Dimension,
        chunk_config: &ChunkConfig,
    ) -> Result<Self, ChunkConversionError> {
        let dim_folder = Level::dimension_folder(&root_folder, dimension);
        let region_folder = dim_folder.join("region");
        let entities_folder = dim_folder.join("entities");
        let poi_folder = dim_folder.join("poi");

        std::fs::create_dir_all(&region_folder)?;
        std::fs::create_dir_all(&entities_folder)?;
        std::fs::create_dir_all(&poi_folder)?;

        let target_format = RegionFormat::from_config(chunk_config);
        for folder in [&region_folder, &entities_folder] {
            let stats = convert_folder(folder, chunk_config, true).inspect_err(|err| {
                error!(
                    "Failed converting region files in {} to {} format: {err}",
                    folder.display(),
                    target_format.name()
                );
            })?;
            if stats.regions_converted > 0 {
                info!(
                    "Converted {} region(s) ({} chunk(s)) in {} to {} format",
                    stats.regions_converted,
                    stats.chunks_converted,
                    folder.display(),
                    target_format.name()
                );
            }
        }

        Ok(Self {
            root_folder,
            dim_folder,
            region_folder,
            entities_folder,
            poi_folder,
        })
    }
}

struct FetchTicket<'a> {
    level: &'a Level,
    pos: Vector2<i32>,
}

impl Drop for FetchTicket<'_> {
    fn drop(&mut self) {
        let mut loading = self
            .level
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loading.remove_force_ticket(self.pos);
        loading.send_change();
    }
}

impl Level {
    pub fn from_root_folder(
        level_config: &LevelConfig,
        root_folder: PathBuf,
        seed: i64,
        dimension: Dimension,
    ) -> std::io::Result<Arc<Self>> {
        let settings = read_world_gen_settings(&root_folder);
        let generator = settings
            .as_ref()
            .and_then(|settings| settings.dimensions.get(dimension.minecraft_name))
            .map(|settings| &settings.generator);
        Self::from_root_folder_with_generator(level_config, root_folder, seed, dimension, generator)
            .map_err(|err| match err {
                ChunkConversionError::Io(err) => err,
                other => std::io::Error::other(other),
            })
    }

    /// Opens a level with the generator selected by the caller.
    pub fn from_root_folder_with_generator(
        level_config: &LevelConfig,
        root_folder: PathBuf,
        seed: i64,
        dimension: Dimension,
        generator: Option<&Generator>,
    ) -> Result<Arc<Self>, ChunkConversionError> {
        let world_gen = Self::configured_generator(Seed(seed as u64), dimension, generator);
        let folder = LevelFolder::open(root_folder, world_gen.dimension(), &level_config.chunk)?;
        Ok(Self::from_folder_with_world_generator(
            level_config,
            folder,
            world_gen,
        ))
    }

    /// Resolves vanilla generation settings without opening or converting world storage.
    #[must_use]
    pub fn configured_generator(
        seed: Seed,
        dimension: Dimension,
        generator: Option<&Generator>,
    ) -> Arc<WorldGenerator> {
        let mut is_flat = false;
        let mut flat_layers = Vec::new();
        let mut flat_biome = "minecraft:plains".to_string();
        let mut generator_settings_name: Option<String> = None;
        let mut biome_source: Option<crate::world_info::BiomeSource> = None;
        let mut structure_overrides: Option<Vec<String>> = None;

        if let Some(generator) = generator {
            biome_source.clone_from(&generator.biome_source);

            if generator.generator_type == "minecraft:flat" {
                is_flat = true;
                let flat_settings = generator
                    .settings
                    .as_ref()
                    .and_then(crate::world_info::GeneratorSettings::as_flat_settings)
                    .or_else(|| {
                        crate::world_info::FlatLevelGeneratorPreset::from_name("classic_flat")
                            .map(|p| p.settings)
                    });
                if let Some(flat_settings) = flat_settings {
                    flat_layers = flat_settings.to_flat_layers();
                    structure_overrides = flat_settings.structure_overrides_vec();
                    flat_biome = flat_settings.biome;
                }
            } else if let Some(crate::world_info::GeneratorSettings::Reference(s)) =
                &generator.settings
            {
                generator_settings_name = Some(s.clone());
            }
        }

        Arc::from(get_world_gen_with_all_settings(
            seed,
            dimension,
            is_flat,
            flat_layers,
            flat_biome,
            generator_settings_name.as_deref(),
            biome_source.as_ref(),
            structure_overrides.as_deref(),
        ))
    }

    /// Resolves the actual storage directory, including pre-26.2 layouts.
    #[must_use]
    pub fn dimension_folder(root_folder: &std::path::Path, dimension: &Dimension) -> PathBuf {
        let (namespace, name) = match dimension.minecraft_name.split_once(':') {
            Some((ns, n)) => (ns, n),
            None => ("minecraft", dimension.minecraft_name),
        };

        // 26.2 canonical layout: root_folder/dimensions/<namespace>/<name>
        let canonical_dim_folder = root_folder.join("dimensions").join(namespace).join(name);

        // Check if canonical 26.2 folder exists, or fall back to pre-26.2 legacy folders
        if canonical_dim_folder.exists() {
            canonical_dim_folder
        } else if dimension.minecraft_name == Dimension::OVERWORLD.minecraft_name
            && root_folder.join("region").exists()
        {
            root_folder.to_path_buf()
        } else if dimension.minecraft_name == Dimension::THE_NETHER.minecraft_name
            && root_folder.join("DIM-1").join("region").exists()
        {
            root_folder.join("DIM-1")
        } else if dimension.minecraft_name == Dimension::THE_END.minecraft_name
            && root_folder.join("DIM1").join("region").exists()
        {
            root_folder.join("DIM1")
        } else {
            canonical_dim_folder
        }
    }

    /// Starts the chunk scheduler with the resolved generator and storage.
    #[must_use]
    pub fn from_folder_with_world_generator(
        level_config: &LevelConfig,
        folder: LevelFolder,
        world_gen: Arc<WorldGenerator>,
    ) -> Arc<Self> {
        let seed = Seed(world_gen.seed());
        crate::chunk::io::init_io_pool(level_config.chunk_io_threads);
        let level_folder = Arc::new(folder);

        if let Some(cache) = world_gen.global_structure_cache() {
            cache.ensure_strongholds_generated();
        }

        let chunk_saver = match &level_config.chunk {
            ChunkConfig::Linear => Arc::new(ChunkSaver::Linear(ChunkFileManager::new(()))),
            ChunkConfig::Anvil(config) => {
                Arc::new(ChunkSaver::Anvil(ChunkFileManager::new(config.clone())))
            }
            ChunkConfig::Pump => Arc::new(ChunkSaver::Pump(ChunkFileManager::new(()))),
        };
        let entity_saver = match &level_config.chunk {
            ChunkConfig::Linear => Arc::new(EntitySaver::Linear(ChunkFileManager::new(()))),
            ChunkConfig::Anvil(config) => {
                Arc::new(EntitySaver::Anvil(ChunkFileManager::new(config.clone())))
            }
            ChunkConfig::Pump => Arc::new(EntitySaver::Pump(ChunkFileManager::new(()))),
        };

        let pending_entity_generations = Arc::new(DashMap::new());
        let level_channel = Arc::new(LevelChannel::new());
        let thread_tracker = Mutex::new(Vec::new());
        let listener = Arc::new(ChunkListener::new());
        let rt_handle = OnceLock::new();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let _ = rt_handle.set(handle);
        }

        let (save_requests, requested_saves) = crossbeam::channel::unbounded();
        let level_ref = Arc::new(Self {
            seed,
            biome_zoom_seed: crate::biome::hash_seed(seed.0),
            world_portal: ArcSwap::new(Arc::new(None)),
            chunk_save_hook: ArcSwap::new(Arc::new(None)),
            world_gen: ArcSwap::new(world_gen),
            chunk_source: OnceLock::new(),
            level_folder,
            lighting_config: level_config.lighting,
            light_engine: DynamicLightEngine::new(),
            chunk_saver,
            entity_saver,
            schedule_tick_counts: AtomicU64::new(0),
            tick_clock: AtomicI64::new(0),
            region_clock: OnceLock::new(),
            loaded_chunks: Arc::default(),
            failed_chunks: Arc::default(),
            io_lock: Arc::default(),
            loaded_chunk_changes: Arc::new(SegQueue::new()),
            finishing_veins: Mutex::default(),
            ticking_areas: Mutex::default(),
            loaded_entity_chunks: Arc::default(),
            scheduled_chunks: ScheduledChunks::default(),
            entity_tick_updates: Mutex::default(),
            entity_ready_chunks: RwLock::default(),
            chunk_loading: Mutex::new(ChunkLoading::new(level_channel.clone())),
            chunk_watchers: Arc::default(),
            tasks: TaskTracker::new(),
            rt_handle,
            chunk_system_tasks: TaskTracker::new(),
            cancel_token: CancellationToken::new(),
            shut_down_chunk_system: AtomicBool::new(false),
            should_save: AtomicBool::new(false),
            save_requests,
            should_unload: AtomicBool::new(false),
            save_enabled: AtomicBool::new(true),
            writes_held: AtomicBool::new(false),
            pending_entity_generations,
            level_channel: level_channel.clone(),
            thread_tracker,
            chunk_listener: listener.clone(),
        });

        GenerationSchedule::create(
            4,
            level_ref.clone(),
            level_channel,
            listener,
            requested_saves,
            level_ref
                .thread_tracker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut(),
        );

        level_ref
    }

    pub(crate) fn chunk_save_hook(&self) -> Option<Arc<dyn ChunkSaveHook>> {
        self.chunk_save_hook
            .load()
            .as_ref()
            .as_ref()
            .and_then(Weak::upgrade)
    }

    pub fn set_world_gen(&self, generator: Arc<WorldGenerator>) {
        self.world_gen.store(generator);
    }

    #[must_use]
    pub fn world_gen(&self) -> Arc<WorldGenerator> {
        self.world_gen.load_full()
    }

    pub fn spawn_entity_generation(self: &Arc<Self>, pos: Vector2<i32>) {
        let arc_chunk = self
            .loaded_entity_chunks
            .entry(pos)
            .or_insert_with(|| {
                Arc::new(ChunkEntityData {
                    x: pos.x,
                    z: pos.y,
                    data: std::sync::Mutex::new(Vec::new()),
                    live: AtomicBool::new(false),
                    dirty: AtomicBool::new(false),
                })
            })
            .clone();

        if let Some((_, waiters)) = self.pending_entity_generations.remove(&pos) {
            for tx in waiters {
                let _ = tx.send(arc_chunk.clone());
            }
        }
    }

    /// Spawns a task associated with this world. All tasks spawned with this method are awaited
    /// when the client. This means tasks should complete in a reasonable (no looping) amount of time.
    pub fn spawn_task<F>(&self, task: F) -> Option<JoinHandle<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if let Some(handle) = self.rt_handle.get() {
            Some(self.tasks.spawn_on(task, handle))
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let _ = self.rt_handle.set(handle.clone());
            Some(self.tasks.spawn_on(task, &handle))
        } else {
            None
        }
    }

    /// Asks for a save of all changed chunks. The answer is for [`Self::finish_save`].
    pub fn request_save(&self) -> oneshot::Receiver<Result<(), String>> {
        let (request, answer) = oneshot::channel();
        let _ = self.save_requests.send(request);
        self.should_save.store(true, Ordering::Release);
        self.level_channel.notify();
        answer
    }

    /// Waits until the requested chunks and the entity chunks written so far are on the disk.
    pub async fn finish_save(
        &self,
        requested: oneshot::Receiver<Result<(), String>>,
    ) -> Result<(), String> {
        let chunks = requested
            .await
            .unwrap_or_else(|_| Err("The world was closed before its chunks were saved".into()));
        let entities = self.entity_saver.sync_changed().await;
        chunks.and(entities.map_err(|err| format!("Failed to save entity chunks: {err}")))
    }

    pub async fn shutdown(&self) {
        let world_id = self.level_folder.root_folder.display();
        info!("Saving level ({})...", world_id);
        self.cancel_token.cancel();
        self.shut_down_chunk_system.store(true, Ordering::Relaxed);
        self.level_channel.notify();

        self.tasks.close();
        self.chunk_system_tasks.close();

        let handles = {
            let mut lock = self
                .thread_tracker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            lock.drain(..).collect::<Vec<_>>()
        };

        let handle_count = handles.len();
        info!("Joining {} threads for {}...", handle_count, world_id);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("Thread-Joiner".into())
            .spawn(move || {
                let mut failed_count = 0;
                for handle in handles {
                    if handle.join().is_err() {
                        failed_count += 1;
                    }
                }
                let _ = tx.send(failed_count);
            });

        match timeout(Duration::from_secs(3), rx).await {
            Ok(Ok(failed_count)) => {
                if failed_count > 0 {
                    warn!(
                        "{} threads failed to join properly for {}.",
                        failed_count, world_id
                    );
                }
            }
            Ok(Err(_)) => {
                warn!("Thread join task panicked for {}.", world_id);
            }
            Err(_) => {
                warn!("Timed out waiting for threads to join for {}.", world_id);
            }
        }

        // Nothing loads the chunks any more that somebody still waits for.
        self.chunk_listener.cancel_all();

        self.tasks.wait().await;
        self.chunk_system_tasks.wait().await;

        // save all chunks currently in memory
        let chunks_to_write = self
            .loaded_entity_chunks
            .iter()
            .map(|chunk| (*chunk.key(), chunk.value().clone()))
            .collect::<Vec<_>>();
        self.loaded_entity_chunks.clear();

        self.write_entity_chunks(chunks_to_write).await;

        self.flush_all_regions().await;
    }

    /// Syncs block and entity region files and closes those with no pending I/O.
    pub async fn flush_all_regions(&self) {
        let world_id = self.level_folder.root_folder.display();
        info!("Flushing chunk data to disk for {}...", world_id);
        self.chunk_saver.flush_all().await;
        info!("Flushing entity data to disk for {}...", world_id);
        self.entity_saver.flush_all().await;
    }

    /// Writes region files whose saved chunks have waited long enough.
    pub async fn flush_due_regions(&self) {
        self.chunk_saver.flush_due().await;
        self.entity_saver.flush_due().await;
    }

    pub fn loaded_chunk_count(&self) -> usize {
        self.loaded_chunks.len()
    }

    pub fn list_cached(&self) {
        for entry in self.loaded_chunks.iter() {
            debug!("In map: {:?}", entry.key());
        }
    }

    /// Marks chunks as "watched" by a unique player. When no players are watching a chunk,
    /// it is removed from memory. Should only be called on chunks the player was not watching
    /// before
    pub fn mark_chunks_as_newly_watched(&self, chunks: &[Vector2<i32>]) {
        for chunk in chunks {
            self.chunk_watchers
                .entry(*chunk)
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);
        }
    }

    /// Marks chunks no longer "watched" by a unique player. When no players are watching a chunk,
    /// it is removed from memory. Should only be called on chunks the player was watching before
    pub fn mark_chunks_as_not_watched(
        &self,
        chunks: impl IntoIterator<Item = impl std::borrow::Borrow<Vector2<i32>>>,
    ) -> Vec<Vector2<i32>> {
        let mut chunks_to_clean = Vec::new();

        for chunk in chunks {
            let chunk = chunk.borrow();
            if let Entry::Occupied(mut entry) = self.chunk_watchers.entry(*chunk) {
                *entry.get_mut() = entry.get().saturating_sub(1);
                if *entry.get() == 0 {
                    entry.remove();
                    chunks_to_clean.push(*chunk);
                }
            }
        }

        chunks_to_clean
    }

    /// Returns whether the chunk should be removed from memory
    #[inline]
    pub fn mark_chunk_as_not_watched(&self, chunk: Vector2<i32>) -> bool {
        !self.mark_chunks_as_not_watched([chunk]).is_empty()
    }

    /// A player watcher or direct loading ticket keeps this chunk's entities in memory.
    pub fn is_chunk_retained(&self, chunk: &Vector2<i32>) -> bool {
        self.chunk_watchers
            .get(chunk)
            .is_some_and(|count| *count != 0)
            || self.has_loading_ticket(*chunk)
    }

    fn has_loading_ticket(&self, chunk: Vector2<i32>) -> bool {
        self.chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ticket
            .contains_key(&chunk)
    }

    /// Turns the autosave on or off like `/save-on` and `/save-off`, and returns whether that
    /// changed anything. While it is off, unloads don't write either, so the files can be copied.
    pub fn set_autosave(&self, enabled: bool) -> bool {
        let was_enabled = self.save_enabled.swap(enabled, Ordering::Relaxed);
        let was_held = self.writes_held.swap(!enabled, Ordering::Relaxed);
        was_enabled != enabled || was_held == enabled
    }

    pub fn has_autosave(&self) -> bool {
        self.save_enabled.load(Ordering::Relaxed) && !self.writes_held.load(Ordering::Relaxed)
    }

    pub fn clean_entity_chunks(
        self: &Arc<Self>,
        chunks: impl IntoIterator<Item = impl std::borrow::Borrow<Vector2<i32>>>,
    ) {
        // They are found again by `clean_memory`.
        if self.writes_held.load(Ordering::Relaxed) {
            return;
        }
        let chunks_to_process: Vec<_> = chunks
            .into_iter()
            .filter_map(|pos_borrow| {
                let pos = pos_borrow.borrow();
                let watchers = self.chunk_watchers.entry(*pos);
                if matches!(&watchers, Entry::Occupied(entry) if *entry.get() != 0) {
                    return None;
                }

                let loading = self
                    .chunk_loading
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if loading.ticket.contains_key(pos) {
                    return None;
                }

                self.loaded_entity_chunks
                    .get(pos)
                    .map(|chunk| (*pos, chunk.clone()))
            })
            .collect();

        if chunks_to_process.is_empty() {
            return;
        }

        let level = self.clone();
        self.spawn_task(async move {
            debug!("Writing {} entity chunks to disk", chunks_to_process.len());
            level.write_entity_chunks(chunks_to_process.clone()).await;

            for (pos, saved_chunk) in chunks_to_process {
                let watchers = level.chunk_watchers.entry(pos);
                if matches!(&watchers, Entry::Occupied(entry) if *entry.get() != 0) {
                    continue;
                }

                let loading = level
                    .chunk_loading
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if loading.ticket.contains_key(&pos)
                    || saved_chunk.live.load(Ordering::Acquire)
                    || saved_chunk.is_dirty()
                {
                    continue;
                }

                if let Entry::Occupied(entry) = level.loaded_entity_chunks.entry(pos)
                    && Arc::ptr_eq(entry.get(), &saved_chunk)
                {
                    entry.remove();
                }
            }
        });
    }

    /// Starts the next tick of the level's own clock.
    pub fn advance_tick_clock(&self) -> TickClock {
        TickClock {
            id: 0,
            now: self.tick_clock.fetch_add(1, Ordering::Relaxed) + 1,
        }
    }

    /// Lets every region count its own ticks. Can only be set once.
    pub fn set_region_clock(
        &self,
        clock: impl Fn(Vector2<i32>) -> Option<TickClock> + Send + Sync + 'static,
    ) {
        let _ = self.region_clock.set(Box::new(clock));
    }

    /// The clock that ticks this chunk.
    fn clock_at(&self, pos: Vector2<i32>) -> TickClock {
        self.region_clock
            .get()
            .and_then(|clock| clock(pos))
            .unwrap_or_else(|| TickClock {
                id: 0,
                now: self.tick_clock.load(Ordering::Relaxed),
            })
    }

    /// Leaves the chunks of the regions alone when the whole level ticks: every visit with
    /// another clock counts as a tick.
    fn is_ticked_by(&self, area: &TickArea<'_>, pos: Vector2<i32>) -> bool {
        area.sections.is_some()
            || self
                .region_clock
                .get()
                .is_none_or(|clock| clock(pos).is_none())
    }

    /// Fills `ticks` (cleared first) with the due random and block ticks of `area`. The fluid
    /// ticks come from `collect_fluid_ticks` once the block ticks ran.
    pub fn get_tick_data(&self, ticks: &mut TickData, area: &TickArea<'_>, random_tick_speed: i64) {
        let active_chunks = area.active_chunks;
        let samples_per_section = random_tick_speed.max(0);
        ticks.clear();
        ticks.random_ticks.reserve(active_chunks.len() * 3);
        self.apply_entity_tick_updates(ticks, area);

        // The generator of the thread is too slow for thousands of blocks in every tick.
        let mut random = SmallRng::from_rng(&mut rand::rng());

        // 1. Process active chunks (random ticks, block entities)
        for pos in active_chunks {
            if let Some(chunk) = self.loaded_chunks.get(pos) {
                let chunk = chunk.value();
                let chunk_x_base = chunk.x * 16;
                let chunk_z_base = chunk.z * 16;
                let section_count = chunk.section.count;

                // Use the bitmask to skip sections
                let mask = chunk.section.randomly_ticking_mask.load();
                if mask.iter().any(|&word| word != 0) {
                    let sections = chunk
                        .section
                        .block_sections
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let min_y = chunk.section.min_y;

                    for i in crate::chunk::iter_random_tick_sections(mask)
                        .take_while(|&i| i < section_count.min(sections.len()))
                    {
                        let y_base = min_y + (i as i32 * 16);
                        for _ in 0..samples_per_section {
                            let r = random.next_u32();
                            let x_offset = (r & 0xF) as usize;
                            let z_offset = (r >> 8 & 0xF) as usize;
                            let y_in_section = ((r >> 4) & 0xF) as usize;

                            let block_state_id = sections[i].get(x_offset, y_in_section, z_offset);
                            let tick_block = has_random_ticks(block_state_id);
                            let tick_fluid = has_random_ticking_fluid(block_state_id);
                            if tick_block || tick_fluid {
                                ticks.random_ticks.push(RandomTickSample {
                                    position: BlockPos::new(
                                        chunk_x_base + x_offset as i32,
                                        y_base + y_in_section as i32,
                                        chunk_z_base + z_offset as i32,
                                    ),
                                    tick_block,
                                    tick_fluid,
                                });
                            }
                        }
                    }
                }
            }
        }

        // 2. Scheduled block ticks. Fluid ticks follow in `collect_fluid_ticks`.
        self.snapshot_scheduled_chunks(ticks, area);
        self.collect_due(
            area,
            area.block_tick_budget
                .unwrap_or(MAX_SCHEDULED_TICKS_PER_TICK),
            &mut ticks.chunks_waiting_for_entities,
            &ticks.scheduled_chunks,
            // Vanilla packs both queues with the level time. The chunk can save while the
            // block ticks run, so the fluid clock must be current before fluid collection.
            |chunk, start_tick| {
                if let Some(clock) = start_tick {
                    chunk.fluid_ticks.advance_clock(clock);
                }
                &chunk.block_ticks
            },
            &mut ticks.block_ticks,
            &mut ticks.merge,
        );
    }

    /// Fills `ticks.fluid_ticks` with the fluid ticks due this level tick. Call it after the
    /// block ticks ran, like vanilla `ServerLevel.tick`: until then fluid ticks still count as
    /// scheduled, and ones scheduled meanwhile without delay run in this tick.
    pub fn collect_fluid_ticks(&self, ticks: &mut TickData, area: &TickArea<'_>) {
        ticks.fluid_ticks.clear();
        // Block ticks may have scheduled ticks in new chunks.
        self.snapshot_scheduled_chunks(ticks, area);
        self.collect_due(
            area,
            MAX_SCHEDULED_TICKS_PER_TICK,
            &mut ticks.chunks_waiting_for_entities,
            &ticks.scheduled_chunks,
            |chunk, _| &chunk.fluid_ticks,
            &mut ticks.fluid_ticks,
            &mut ticks.merge,
        );

        // Forget chunks without ticks. Enqueue releases the queue lock before registering the
        // chunk, so recheck under the set's lock.
        for &pos in &ticks.scheduled_chunks {
            if let Some(chunk) = self.loaded_chunks.get(&pos) {
                let idle = |chunk: &ChunkData| {
                    !chunk.block_ticks.has_ticks() && !chunk.fluid_ticks.has_ticks()
                };
                if idle(chunk.value()) {
                    self.scheduled_chunks.remove_if(pos, || idle(chunk.value()));
                }
            } else if let dashmap::mapref::entry::Entry::Vacant(_entry) =
                self.loaded_chunks.entry(pos)
            {
                self.scheduled_chunks.remove_if(pos, || true);
            }
        }
    }

    /// Copies `scheduled_chunks`, sorted so ties between chunks are reproducible. The set lock
    /// must not be held while locking `loaded_chunks`.
    fn snapshot_scheduled_chunks(&self, ticks: &mut TickData, area: &TickArea<'_>) {
        ticks.scheduled_chunks.clear();
        self.scheduled_chunks
            .extend(area.sections, &mut ticks.scheduled_chunks);
        ticks
            .scheduled_chunks
            .retain(|&pos| self.is_ticked_by(area, pos));
        ticks
            .scheduled_chunks
            .sort_unstable_by_key(|pos| (pos.x, pos.y));
    }

    /// Vanilla `LevelTicks.tick` for one queue type. A chunk starts counting down its saved
    /// ticks once it is in block ticking range (`startTickingChunk`), and runs due ticks only
    /// while its entities are live too (`tickCheck`); otherwise they wait and run overdue
    /// later. `queue` receives the clock only on the first visit. `merge` orders ticks across chunks like
    /// `drainContainers`.
    #[expect(clippy::too_many_arguments)]
    fn collect_due<T: Hash + Eq + 'static>(
        &self,
        area: &TickArea<'_>,
        budget: usize,
        waiting_for_entities: &mut Vec<Vector2<i32>>,
        chunks: &[Vector2<i32>],
        queue: fn(&ChunkData, Option<TickClock>) -> &ChunkTickScheduler<&'static T>,
        out: &mut Vec<OrderedTick<&'static T>>,
        merge: &mut ChunkTickMerge,
    ) {
        let clock = area.clock;
        let entity_ready = self.read_entity_ready_chunks();
        for (index, &pos) in chunks.iter().enumerate() {
            let Some(chunk) = self.loaded_chunks.get(&pos) else {
                continue;
            };
            let queue = queue(chunk.value(), Some(clock));
            if !area.ticks_blocks_in(pos) {
                queue.advance_clock(clock);
            } else if entity_ready.contains(&pos) {
                if let Some(head) = queue.due_head(clock) {
                    merge.push(index, head);
                }
            } else if queue.start_ticking(clock) {
                waiting_for_entities.push(pos);
            }
        }
        drop(entity_ready);
        merge.merge(out, budget, |index, next, ticks| {
            let chunk = self.loaded_chunks.get(&chunks[index])?;
            queue(chunk.value(), None).drain_due(clock.now, next, budget, ticks)
        });
    }

    /// Vanilla `inBlockTickingRange`: entity ticking chunks (`active_chunks`) and the ring
    /// around them, one level further out.
    #[must_use]
    pub fn in_block_ticking_range(
        pos: Vector2<i32>,
        active_chunks: &FxHashSet<Vector2<i32>>,
    ) -> bool {
        (-1..=1).any(|dx| (-1..=1).any(|dz| active_chunks.contains(&pos.add_raw(dx, dz))))
    }

    #[must_use]
    pub fn are_entities_loaded(&self, pos: Vector2<i32>) -> bool {
        self.read_entity_ready_chunks().contains(&pos)
    }

    /// Vanilla `areEntitiesLoaded`, as of the start of this level tick.
    fn read_entity_ready_chunks(&self) -> RwLockReadGuard<'_, FxHashSet<Vector2<i32>>> {
        self.entity_ready_chunks
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The chunk's entities were loaded or unloaded. Scheduled ticks see it from the next
    /// level tick on.
    pub fn queue_entity_tick_update(&self, pos: Vector2<i32>) {
        self.entity_tick_updates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(pos);
    }

    /// Vanilla applies entity loads and unloads between ticks (`processPendingLoads`,
    /// `processUnloads`), so every phase of one tick sees the same state.
    fn apply_entity_tick_updates(&self, ticks: &mut TickData, area: &TickArea<'_>) {
        ticks.entity_tick_updates.extend(
            self.entity_tick_updates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extract_if(|pos| area.contains(*pos) && self.is_ticked_by(area, *pos)),
        );
        for pos in ticks.entity_tick_updates.drain() {
            let live = self
                .read_entity_chunk_sync(&pos, |chunk| chunk.live.load(Ordering::Acquire))
                .unwrap_or(false);
            let mut ready = self
                .entity_ready_chunks
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if live {
                ready.insert(pos);
            } else {
                ready.remove(&pos);
            }
        }
    }

    /// Lets the level tick look at this chunk's scheduled ticks.
    pub fn track_scheduled_chunk(&self, pos: Vector2<i32>) {
        self.scheduled_chunks.insert(pos);
    }

    /// Stops looking at a chunk once it has no scheduled ticks left.
    pub fn untrack_idle_chunk(&self, pos: Vector2<i32>) {
        let chunk = self.loaded_chunks.get(&pos);
        self.scheduled_chunks.remove_if(pos, || {
            chunk.is_none_or(|chunk| {
                !chunk.block_ticks.has_ticks() && !chunk.fluid_ticks.has_ticks()
            })
        });
    }

    pub fn clean_entity_chunk(self: &Arc<Self>, chunk: &Vector2<i32>) {
        self.clean_entity_chunks([*chunk]);
    }

    pub fn is_chunk_watched(&self, chunk: &Vector2<i32>) -> bool {
        self.chunk_watchers.get(chunk).is_some()
    }

    pub fn clean_memory(self: &Arc<Self>) -> Vec<Vector2<i32>> {
        self.chunk_watchers.retain(|_, watcher| *watcher != 0);
        let ticketed: FxHashSet<_> = self
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ticket
            .keys()
            .copied()
            .collect();

        // The eviction task locks watchers before entity chunks.
        let mut entity_chunks_to_remove: Vec<_> = self
            .loaded_entity_chunks
            .iter()
            .map(|entry| *entry.key())
            .collect();
        entity_chunks_to_remove
            .retain(|pos| !self.chunk_watchers.contains_key(pos) && !ticketed.contains(pos));

        // We do not clean them here because we want the caller to save any active entities in them first.

        // if the difference is too big, we can shrink the loaded chunks
        // (1024 chunks is the equivalent to a 32x32 chunks area)
        if self.chunk_watchers.capacity() - self.chunk_watchers.len() >= 4096 {
            self.chunk_watchers.shrink_to_fit();
        }

        if self.loaded_chunks.capacity() - self.loaded_chunks.len() >= 4096 {
            self.loaded_chunks.shrink_to_fit();
        }

        if self.loaded_entity_chunks.capacity() - self.loaded_entity_chunks.len() >= 4096 {
            self.loaded_entity_chunks.shrink_to_fit();
        }
        entity_chunks_to_remove
    }

    pub async fn get_or_fetch_chunk<R, F: Fn(&SyncChunk) -> R>(
        self: &Arc<Self>,
        pos: Vector2<i32>,
        f: F,
    ) -> R {
        // Preserve the infallible API without publishing or saving a replacement chunk.
        self.try_get_or_fetch_chunk(pos, &f)
            .await
            .unwrap_or_else(|| f(&ChunkData::empty_sync(pos.x, pos.y)))
    }

    /// Returns None if a saved chunk cannot load, for example when its biome is unavailable.
    pub async fn try_get_or_fetch_chunk<R, F: Fn(&SyncChunk) -> R>(
        self: &Arc<Self>,
        pos: Vector2<i32>,
        f: F,
    ) -> Option<R> {
        if let Some(res) = self.read_chunk_sync(&pos, &f) {
            return Some(res);
        }
        // The scheduler has it in the map already. Added here, it could stay there after its
        // unload, and nothing would save it again.
        let chunk = self.fetch_chunk(pos).await?;
        Some(f(&chunk))
    }

    /// Adds a loaded chunk and, if it wasn't loaded yet, announces it through
    /// `loaded_chunk_changes`, which also registers its saved ticks.
    pub fn insert_loaded_chunk(&self, pos: Vector2<i32>, chunk: SyncChunk) {
        if self.loaded_chunks.insert(pos, chunk).is_none() {
            self.loaded_chunk_changes
                .push(LoadedChunkChange::Loaded { pos, new: false });
        }
    }

    /// Returns whether the chunk at `pos` is currently loaded in memory or exists on disk.
    pub async fn is_chunk_generated(&self, pos: Vector2<i32>) -> bool {
        if self.is_chunk_loaded(&pos) {
            return true;
        }
        self.chunk_saver
            .is_chunk_generated(&self.level_folder, pos)
            .await
    }

    /// Deletes an unloaded chunk (and its entity chunk) from disk storage.
    /// Returns `false` if the chunk is currently loaded or did not exist on disk.
    pub async fn delete_chunk(&self, pos: Vector2<i32>) -> bool {
        if self.is_chunk_loaded(&pos) {
            return false;
        }
        let chunk_deleted = self.chunk_saver.delete_chunk(&self.level_folder, pos).await;
        let entity_deleted = self
            .entity_saver
            .delete_chunk(&self.level_folder, pos)
            .await;
        chunk_deleted || entity_deleted
    }

    /// Drains load and unload notices. A loaded chunk with saved ticks joins the scheduled
    /// chunks, like vanilla `LevelTicks.addContainer`; nothing else would run them.
    pub fn loaded_chunk_changes(&self) -> impl Iterator<Item = LoadedChunkChange> + '_ {
        std::iter::from_fn(|| {
            let change = self.loaded_chunk_changes.pop()?;
            if let LoadedChunkChange::Loaded { pos, .. } = change
                && self
                    .read_chunk_sync(&pos, |chunk| {
                        chunk.block_ticks.has_ticks() || chunk.fluid_ticks.has_ticks()
                    })
                    .unwrap_or(false)
            {
                self.track_scheduled_chunk(pos);
            }
            Some(change)
        })
    }

    async fn fetch_chunk(self: &Arc<Self>, pos: Vector2<i32>) -> Option<SyncChunk> {
        let recv = self.chunk_listener.add_single_chunk_listener(pos);
        // Checked after adding it: `shutdown` either cancels this one or is seen here.
        if self.shut_down_chunk_system.load(Ordering::Relaxed) {
            return None;
        }
        // It may have arrived since the caller looked. Nobody is told about it a second time.
        if let Some(chunk) = self.read_chunk_sync(&pos, Arc::clone) {
            drop(recv);
            self.chunk_listener.forget_dropped();
            return Some(chunk);
        }

        {
            let mut lock = self
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            lock.add_force_ticket(pos);
            lock.send_change();
        };

        let _ticket = FetchTicket { level: self, pos };
        // The scheduler drops listeners for chunks waiting on a plugin.
        recv.await
            .ok()?
            .inspect_err(|err| {
                error!("Failed to fetch chunk ({}, {}): {err}", pos.x, pos.y);
            })
            .ok()
    }

    async fn load_single_entity_chunk(
        &self,
        pos: Vector2<i32>,
    ) -> Result<(SyncEntityChunk, bool), ChunkReadingError> {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        self.entity_saver
            .fetch_chunks(&self.level_folder, &[pos], tx)
            .await;

        match rx.recv().await {
            Some(LoadedData::Loaded(chunk)) => Ok((chunk, false)),
            Some(LoadedData::Error((_, err))) => Err(err),
            Some(LoadedData::Missing(_)) => Err(ChunkReadingError::ChunkNotExist),
            None => Err(ChunkReadingError::IoError(std::io::Error::other(
                "the region file was not read",
            ))),
        }
    }

    fn cache_entity_chunk(&self, pos: Vector2<i32>, chunk: SyncEntityChunk) -> SyncEntityChunk {
        self.loaded_entity_chunks
            .entry(pos)
            .or_insert(chunk)
            .clone()
    }

    pub fn receive_entity_chunks(
        self: &Arc<Self>,
        chunks: Vec<Vector2<i32>>,
    ) -> Receiver<(Weak<ChunkEntityData>, bool)> {
        let (sender, receiver) = mpsc::channel(64);
        let level = self.clone();

        self.spawn_task(async move {
            let cancel_notifier = level.cancel_token.cancelled();

            let fetch_task = async {
                let to_fetch: Vec<_> = chunks
                    .iter()
                    .filter(|pos| {
                        level.loaded_entity_chunks.get(pos).is_none_or(|chunk| {
                            let _ = sender.try_send((Arc::downgrade(chunk.value()), false));
                            false // Don't fetch
                        })
                    })
                    .copied()
                    .collect();

                if !to_fetch.is_empty() {
                    let (tx, mut rx) = tokio::sync::mpsc::channel::<
                        LoadedData<SyncEntityChunk, ChunkReadingError>,
                    >(to_fetch.len());

                    level
                        .entity_saver
                        .fetch_chunks(&level.level_folder, &to_fetch, tx)
                        .await;

                    while let Some(data) = rx.recv().await {
                        match data {
                            LoadedData::Loaded(chunk) => {
                                let pos = Vector2::new(chunk.x, chunk.z);
                                let chunk = level.cache_entity_chunk(pos, chunk);
                                let _ = sender.send((Arc::downgrade(&chunk), true)).await;
                            }
                            LoadedData::Error((pos, err)) if !err.is_damage() => {
                                tracing::error!(
                                    "Refusing to load entity chunk ({}, {}) (leaving stored chunk untouched): {err}",
                                    pos.x,
                                    pos.y
                                );
                                if !err.is_unsupported_version() {
                                    level.retry_entity_chunk(pos, sender.clone());
                                }
                            }
                            data @ (LoadedData::Missing(pos) | LoadedData::Error((pos, _))) => {
                                let is_damaged = matches!(data, LoadedData::Error(_));
                                let (tx, rx) = oneshot::channel();
                                match level.pending_entity_generations.entry(pos) {
                                    dashmap::mapref::entry::Entry::Occupied(mut entry) => {
                                        entry.get_mut().push(tx);
                                    }
                                    dashmap::mapref::entry::Entry::Vacant(entry) => {
                                        entry.insert(vec![tx]);
                                        level.spawn_entity_generation(pos);
                                    }
                                }
                                let sender_clone = sender.clone();
                                level.spawn_task(async move {
                                    if let Ok(chunk) = rx.await {
                                        // The next save replaces the damaged one.
                                        if is_damaged {
                                            chunk.mark_dirty(true);
                                        }
                                        let _ =
                                            sender_clone.send((Arc::downgrade(&chunk), true)).await;
                                    }
                                });
                            }
                        }
                    }
                }
            };

            select! {
                () = cancel_notifier => {},
                () = fetch_task => {}
            }
        });

        receiver
    }

    /// Reads a refused entity chunk again every minute, like its terrain, while somebody sees it.
    fn retry_entity_chunk(
        self: &Arc<Self>,
        pos: Vector2<i32>,
        sender: mpsc::Sender<(Weak<ChunkEntityData>, bool)>,
    ) {
        let level = self.clone();
        self.spawn_task(async move {
            loop {
                select! {
                    () = level.cancel_token.cancelled() => return,
                    () = sender.closed() => return,
                    () = tokio::time::sleep(REFUSED_RETRY_DELAY) => {}
                }
                if !level.is_chunk_watched(&pos) {
                    return;
                }
                if let Some(chunk) = level.load_entity_chunk(pos).await {
                    let _ = sender.send((Arc::downgrade(&chunk), true)).await;
                    return;
                }
            }
        });
    }

    pub async fn get_entity_chunk(self: &Arc<Self>, pos: Vector2<i32>) -> SyncEntityChunk {
        self.load_entity_chunk(pos).await.unwrap_or_else(|| {
            // Return an uncached empty chunk so callers cannot save over the stored chunk.
            Arc::new(ChunkEntityData {
                x: pos.x,
                z: pos.y,
                data: std::sync::Mutex::new(Vec::new()),
                live: AtomicBool::new(false),
                dirty: AtomicBool::new(false),
            })
        })
    }

    /// Loads or creates the entity chunk. `None` if the stored chunk was refused.
    pub async fn load_entity_chunk(self: &Arc<Self>, pos: Vector2<i32>) -> Option<SyncEntityChunk> {
        if let Some(chunk) = self.loaded_entity_chunks.get(&pos) {
            return Some(chunk.clone());
        }

        let chunk = match self.load_single_entity_chunk(pos).await {
            Ok((chunk, _)) => self.cache_entity_chunk(pos, chunk),
            Err(err) if !err.is_damage() => {
                error!(
                    "Refusing to load entity chunk ({}, {}) (leaving stored chunk untouched): {err}",
                    pos.x, pos.y
                );
                return None;
            }
            Err(err) => {
                let is_damaged = !matches!(err, ChunkReadingError::ChunkNotExist);
                let (tx, rx) = oneshot::channel();
                match self.pending_entity_generations.entry(pos) {
                    dashmap::mapref::entry::Entry::Occupied(mut entry) => {
                        entry.get_mut().push(tx);
                    }
                    dashmap::mapref::entry::Entry::Vacant(entry) => {
                        entry.insert(vec![tx]);
                        self.spawn_entity_generation(pos);
                    }
                }
                let chunk = rx.await.unwrap_or_else(|_| {
                    self.cache_entity_chunk(
                        pos,
                        Arc::new(ChunkEntityData {
                            x: pos.x,
                            z: pos.y,
                            data: std::sync::Mutex::new(Vec::new()),
                            live: AtomicBool::new(false),
                            dirty: AtomicBool::new(false),
                        }),
                    )
                });
                // The next save replaces the damaged one.
                if is_damaged {
                    chunk.mark_dirty(true);
                }
                chunk
            }
        };
        Some(chunk)
    }

    #[must_use]
    pub const fn biome_zoom_seed(&self) -> i64 {
        self.biome_zoom_seed
    }

    pub fn get_block_state(&self, position: &BlockPos) -> BlockStateId {
        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        let id = self
            .read_chunk_sync(&chunk_coordinate, |chunk| {
                chunk.section.get_block_absolute_y(
                    relative.x as usize,
                    relative.y,
                    relative.z as usize,
                )
            })
            .flatten();

        id.unwrap_or(Block::VOID_AIR.default_state.id)
    }

    pub fn set_block_state(
        &self,
        position: &BlockPos,
        block_state_id: BlockStateId,
    ) -> BlockStateId {
        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        self.read_chunk_sync(&chunk_coordinate, |chunk| {
            let replaced_block_state_id = chunk.set_block_absolute_y(
                relative.x as usize,
                relative.y,
                relative.z as usize,
                block_state_id,
            );
            if replaced_block_state_id != block_state_id {
                chunk.mark_dirty(true);
            }
            replaced_block_state_id
        })
        .unwrap_or(Block::VOID_AIR.default_state.id)
    }

    /// Persist loaded terrain and entity records before publishing dependent dimension data.
    pub async fn save_chunk_snapshot(
        &self,
        positions: &[Vector2<i32>],
    ) -> Result<(), crate::chunk::ChunkWritingError> {
        let hook = self.chunk_save_hook();
        let mut terrain = Vec::new();
        let mut entities = Vec::new();
        for &pos in positions {
            if let Some(chunk) = self
                .loaded_chunks
                .get(&pos)
                .map(|entry| entry.value().clone())
            {
                if let Some(hook) = &hook {
                    hook.before_chunk_save(&chunk, false);
                }
                terrain.push((pos, chunk));
            } else if self
                .io_lock
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&pos)
            {
                // The unload hook or writer still owns the only copy. A later save can retry.
                return Err(crate::chunk::ChunkWritingError::IoError(
                    std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "Arena chunk is being saved",
                    ),
                ));
            }
            if let Some(chunk) = self.get_entity_chunk_sync(&pos) {
                entities.push((pos, chunk));
            }
        }
        self.chunk_saver
            .save_chunks(&self.level_folder, terrain)
            .await?;
        self.chunk_saver.sync_regions(positions).await?;
        self.entity_saver
            .save_chunks(&self.level_folder, entities)
            .await?;
        self.entity_saver.sync_regions(positions).await
    }

    pub async fn write_chunks(&self, chunks_to_write: Vec<(Vector2<i32>, SyncChunk)>) {
        if chunks_to_write.is_empty() {
            return;
        }

        let chunk_saver = self.chunk_saver.clone();
        let level_folder = self.level_folder.clone();

        trace!("Sending chunks to ChunkIO {:}", chunks_to_write.len());
        if let Err(error) = chunk_saver
            .save_chunks(&level_folder, chunks_to_write)
            .await
        {
            write_failed(format_args!("Failed writing Chunk to disk {error}"));
        }
    }

    pub async fn write_entity_chunks(&self, chunks_to_write: Vec<(Vector2<i32>, SyncEntityChunk)>) {
        if chunks_to_write.is_empty() {
            return;
        }

        let chunk_saver = self.entity_saver.clone();
        let level_folder = self.level_folder.clone();

        trace!("Sending chunks to ChunkIO {:}", chunks_to_write.len());
        if let Err(error) = chunk_saver
            .save_chunks(&level_folder, chunks_to_write)
            .await
        {
            write_failed(format_args!("Failed writing Chunk to disk {error}"));
        }
    }

    /// Writes the entity records that changed since the last save.
    pub async fn save_entity_chunks(&self) {
        let changed = self
            .loaded_entity_chunks
            .iter()
            .filter(|chunk| chunk.is_dirty())
            .map(|chunk| (*chunk.key(), chunk.value().clone()))
            .collect();
        self.write_entity_chunks(changed).await;
    }

    pub fn is_chunk_loaded(&self, coordinates: &Vector2<i32>) -> bool {
        self.loaded_chunks.contains_key(coordinates)
    }

    /// Whether the chunk is not loaded, but a ticket has it loaded completely and nothing failed.
    pub fn is_chunk_on_its_way(&self, pos: &Vector2<i32>) -> bool {
        !self.is_chunk_loaded(pos)
            && !self.failed_chunks.contains(pos)
            && self
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pos_level
                .get(pos)
                .is_some_and(|level| *level <= ChunkLoading::FULL_CHUNK_LEVEL)
    }

    /// Reserve before checking identity. The scheduler checks this set and
    /// removes the published chunk in the same critical section.
    /// Returns None if already reserved or no longer published with this
    /// identity. Drop the reservation before awaiting other work.
    #[must_use = "keep the reservation until the generated water update completes"]
    pub fn reserve_vein_owner(&self, owner: &SyncChunk) -> Option<VeinOwner<'_>> {
        let pos = Vector2::new(owner.x, owner.z);
        if !self
            .finishing_veins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(pos)
        {
            return None;
        }
        let guard = VeinOwner { level: self, pos };
        (self.read_chunk_sync(&pos, |loaded| Arc::ptr_eq(loaded, owner)) == Some(true))
            .then_some(guard)
    }

    fn lock_ticking_areas(&self) -> std::sync::MutexGuard<'_, Vec<UnloadHoldArea>> {
        self.ticking_areas
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps the published chunks of the area published until the hold drops. Take it before
    /// collecting what to tick and drop it once that ran.
    #[must_use = "unloads resume when the hold drops"]
    pub fn hold_unloads(&self, area: UnloadHoldArea) -> UnloadHold<'_> {
        self.lock_ticking_areas().push(area.clone());
        UnloadHold { level: self, area }
    }

    fn release_unloads(&self, area: &UnloadHoldArea) {
        let mut holds = self.lock_ticking_areas();
        if let Some(index) = holds.iter().position(|hold| hold.is_same(area)) {
            holds.swap_remove(index);
        }
    }

    /// Loads the chunk and keeps it until the hold drops. Without that it can be unloaded again
    /// before the caller has used it. `None` if it cannot load.
    pub async fn hold_chunk(self: &Arc<Self>, pos: Vector2<i32>) -> Option<ChunkHold> {
        self.lock_ticking_areas().push(UnloadHoldArea::Chunk(pos));
        let hold = ChunkHold {
            level: Arc::clone(self),
            pos,
        };
        self.try_get_or_fetch_chunk(pos, |_| ()).await?;
        Some(hold)
    }

    /// Whether an [`UnloadHold`] is active.
    pub fn unloads_held(&self) -> bool {
        !self.lock_ticking_areas().is_empty()
    }

    /// Locks vein reservations before ticking areas, the order every caller uses.
    pub(crate) fn unload_gate(&self) -> UnloadGate<'_> {
        UnloadGate {
            veins: self
                .finishing_veins
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ticking_areas: self.lock_ticking_areas(),
        }
    }

    pub fn read_chunk_sync<R, F: Fn(&SyncChunk) -> R>(
        &self,
        coordinates: &Vector2<i32>,
        f: F,
    ) -> Option<R> {
        self.loaded_chunks.get(coordinates).map(|x| f(x.value()))
    }

    pub fn read_entity_chunk_sync<R, F: Fn(&SyncEntityChunk) -> R>(
        &self,
        coordinates: &Vector2<i32>,
        f: F,
    ) -> Option<R> {
        self.loaded_entity_chunks
            .get(coordinates)
            .map(|x| f(x.value()))
    }

    pub fn get_rough_biome(&self, position: &BlockPos) -> &'static Biome {
        self.get_rough_biome_id(position)
            .map_or(&Biome::THE_VOID, |id| {
                Biome::from_id(id).unwrap_or(&Biome::PLAINS)
            })
    }

    pub fn get_rough_biome_id(&self, position: &BlockPos) -> Option<u8> {
        let (chunk_coordinate, relative) = position.chunk_and_chunk_relative_position();
        let id = self.read_chunk_sync(&chunk_coordinate, |chunk| {
            chunk.section.get_rough_biome_absolute_y(
                relative.x as usize,
                relative.y,
                relative.z as usize,
            )
        });
        id.flatten()
    }

    /// Resolves a block biome using the same quart cells as the chunk sent to the client.
    #[must_use]
    pub fn try_get_biome(&self, position: &BlockPos) -> Option<&'static Biome> {
        let (chunk, quart) = self.biome_cell(position)?;
        Biome::from_id(
            chunk
                .section
                .get_noise_biome_quart(quart.x, quart.y, quart.z)?,
        )
    }

    /// Changes the quart cell that [`Self::try_get_biome`] reads for this block. Its other
    /// blocks change with it. `None` if the chunk is not loaded.
    pub fn set_biome(&self, position: &BlockPos, biome: &'static Biome) -> Option<()> {
        let (chunk, quart) = self.biome_cell(position)?;
        let height = quart.y - (chunk.section.min_y >> 2);
        chunk.section.set_relative_biome(
            (quart.x & 3) as usize,
            height.clamp(0, chunk.section.count as i32 * 4 - 1) as usize,
            (quart.z & 3) as usize,
            biome.id,
        );
        chunk.mark_dirty(true);
        Some(())
    }

    /// The chunk and the quart position that hold the biome of a block.
    fn biome_cell(&self, position: &BlockPos) -> Option<(SyncChunk, Vector3<i32>)> {
        let origin = position.chunk_position();
        let chunk = self.read_chunk_sync(&origin, Arc::clone)?;
        let min_y = chunk.section.min_y;
        let max_y = min_y + (chunk.section.count as i32) * 16 - 1;
        let quart = crate::generation::biome::get_biome_blend_unclamped(
            self.biome_zoom_seed,
            position.0.x,
            position.0.y.clamp(min_y, max_y),
            position.0.z,
        );
        let target = Vector2::new(quart.x >> 2, quart.z >> 2);
        if target != origin
            && let Some(neighbor) = self.read_chunk_sync(&target, Arc::clone)
        {
            return Some((neighbor, quart));
        }

        // CachedChunkBiomeResolver extends the nearest edge for unloaded neighbors.
        let x = origin.x << 2;
        let z = origin.y << 2;
        let edge = Vector3::new(quart.x.clamp(x, x + 3), quart.y, quart.z.clamp(z, z + 3));
        Some((chunk, edge))
    }

    /// Resolves the biome at `position` using vanilla's Voronoi `BiomeManager.getBiome` zoom,
    /// falling back to `THE_VOID` when unloaded.
    #[must_use]
    pub fn get_biome(&self, position: &BlockPos) -> &'static Biome {
        self.try_get_biome(position).unwrap_or(&Biome::THE_VOID)
    }

    pub fn with_structure_spawn_bounds<R>(
        &self,
        position: &BlockPos,
        f: impl FnOnce(&[crate::chunk::ChunkStructureBounds]) -> R,
    ) -> Option<R> {
        let chunk_pos = position.chunk_position();
        let chunk = self.loaded_chunks.get(&chunk_pos)?.value().clone();
        let world_gen = self.world_gen.load();
        if let Some(cached) = chunk.structure_spawn_bounds.load().as_ref()
            && cached
                .source
                .as_ref()
                .is_none_or(|source| std::ptr::eq(source.as_ptr(), Arc::as_ptr(&world_gen)))
        {
            return Some(f(&cached.bounds));
        }
        let mut failed = false;
        let bounds = world_gen
            .with_structure_context(|ctx| {
                let lookup = ctx.starts;
                let references = crate::ProtoChunk::structure_references_in_chunk(
                    ctx,
                    chunk.x,
                    chunk.z,
                    chunk.section.min_y,
                    (chunk.section.count * crate::chunk::palette::BlockPalette::SIZE) as u16,
                    |key| {
                        !pumpkin_data::structures::Structure::get(&key)
                            .spawn_overrides
                            .is_empty()
                    },
                );
                failed = lookup.failed();
                crate::chunk::ChunkStructureBounds::from_collectors(
                    chunk.x,
                    chunk.z,
                    references.iter().map(|(k, col)| (*k, col.as_ref())),
                )
            })
            .unwrap_or_else(|| Box::new([]));
        let cached = Arc::new(crate::chunk::StructureSpawnBounds {
            source: Some(Arc::downgrade(&world_gen)),
            bounds,
        });
        if !failed {
            chunk.structure_spawn_bounds.store(Some(cached.clone()));
        }
        Some(f(&cached.bounds))
    }

    pub fn get_entity_chunk_sync(&self, pos: &Vector2<i32>) -> Option<SyncEntityChunk> {
        self.loaded_entity_chunks
            .get(pos)
            .map(|x| x.value().clone())
    }

    #[must_use]
    pub fn live_entity_chunk_positions(&self) -> Vec<Vector2<i32>> {
        let mut live = Vec::new();
        let mut dormant = Vec::new();
        for entry in self.loaded_entity_chunks.iter() {
            if entry.live.load(Ordering::Acquire) {
                live.push(*entry.key());
            } else {
                dormant.push((*entry.key(), entry.value().clone()));
            }
        }
        // Never wait on activation while holding a map shard.
        for (pos, chunk) in dormant {
            if chunk.is_live_for_save() {
                live.push(pos);
            }
        }
        live
    }

    pub async fn get_or_fetch_entity_chunk<R, F: Fn(&SyncEntityChunk) -> R>(
        self: &Arc<Self>,
        pos: Vector2<i32>,
        f: F,
    ) -> R {
        if let Some(res) = self.read_entity_chunk_sync(&pos, &f) {
            return res;
        }
        let chunk = self.get_entity_chunk(pos).await;
        f(&chunk)
    }

    pub fn try_get_entity_chunk(
        &self,
        coordinates: Vector2<i32>,
    ) -> Option<dashmap::mapref::one::Ref<'_, Vector2<i32>, Arc<ChunkEntityData>>> {
        self.loaded_entity_chunks.try_get(&coordinates).try_unwrap()
    }

    /// Reserves tick orders for `entities` entities; entity `i` starts at
    /// `first + i * ORDERS_PER_ENTITY`.
    pub fn reserve_entity_tick_orders(&self, entities: usize) -> u64 {
        self.schedule_tick_counts.fetch_add(
            entities as u64 * order::ORDERS_PER_ENTITY,
            Ordering::Relaxed,
        )
    }

    pub fn schedule_block_tick(
        &self,
        block: &Block,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
    ) {
        // SAFETY: Existing callers pass blocks from the static registry.
        let block = unsafe { &*std::ptr::from_ref::<Block>(block) };
        self.schedule_block_tick_inner(block, block_pos, delay, priority, false);
    }

    /// Save this tick even when the change that triggered it dirtied only a neighboring chunk.
    pub fn schedule_persistent_block_tick(
        &self,
        block: &'static Block,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
    ) {
        self.schedule_block_tick_inner(block, block_pos, delay, priority, true);
    }

    /// Vanilla `subTickOrder`: one counter per level, taken from the ticking entity if any.
    fn next_tick_order(&self) -> i64 {
        let order = order::next_entity_order()
            .unwrap_or_else(|| self.schedule_tick_counts.fetch_add(1, Ordering::Relaxed));
        i64::try_from(order).unwrap_or(i64::MAX)
    }

    fn schedule_block_tick_inner(
        &self,
        block: &'static Block,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
        persist: bool,
    ) {
        let tick_order = self.next_tick_order();
        let clock = self.clock_at(block_pos.chunk_position());
        let scheduled_tick = ScheduledTick {
            delay: delay.into(),
            position: block_pos,
            priority,
            value: block,
        };

        let chunk_pos = block_pos.chunk_position();
        if self
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .block_ticks
                    .schedule_tick(&scheduled_tick, clock, tick_order);
                if persist {
                    chunk.mark_dirty(true);
                }
            })
            .is_some()
        {
            self.track_scheduled_chunk(chunk_pos);
        }
    }

    pub fn schedule_fluid_tick(
        &self,
        fluid: &'static Fluid,
        block_pos: BlockPos,
        delay: impl Into<i32>,
        priority: TickPriority,
    ) {
        let tick_order = self.next_tick_order();
        let clock = self.clock_at(block_pos.chunk_position());
        let scheduled_tick = ScheduledTick {
            delay: delay.into(),
            position: block_pos,
            priority,
            value: fluid,
        };

        let chunk_pos = block_pos.chunk_position();
        if self
            .read_chunk_sync(&chunk_pos, |chunk| {
                chunk
                    .fluid_ticks
                    .schedule_tick(&scheduled_tick, clock, tick_order);
            })
            .is_some()
        {
            self.track_scheduled_chunk(chunk_pos);
        }
    }

    pub fn is_block_tick_scheduled(&self, block_pos: &BlockPos, block: &Block) -> bool {
        self.read_chunk_sync(&block_pos.chunk_position(), |chunk| {
            chunk.block_ticks.is_scheduled(*block_pos, block)
        })
        .unwrap_or(false)
    }

    pub fn is_fluid_tick_scheduled(&self, block_pos: &BlockPos, fluid: &Fluid) -> bool {
        self.read_chunk_sync(&block_pos.chunk_position(), |chunk| {
            chunk.fluid_ticks.is_scheduled(*block_pos, fluid)
        })
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_config::world::LevelConfig;
    use pumpkin_nbt::compound::NbtCompound;
    use tempfile::TempDir;

    #[tokio::test]
    async fn a_chunk_that_arrived_meanwhile_is_not_waited_for() {
        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let pos = Vector2::new(3, -2);
        let chunk = ChunkData::empty_sync(pos.x, pos.y);
        level.insert_loaded_chunk(pos, chunk.clone());

        let fetched = timeout(Duration::from_secs(5), level.fetch_chunk(pos)).await;
        assert!(fetched.is_ok_and(|fetched| fetched.is_some_and(|it| Arc::ptr_eq(&it, &chunk))));
        level.shutdown().await;
    }

    #[tokio::test]
    async fn unload_hold_defers_every_unload_until_dropped() {
        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let pos = Vector2::new(3, -2);
        assert!(!level.unload_gate().defers(pos));
        let outer = level.hold_unloads(UnloadHoldArea::Everything);
        let inner = level.hold_unloads(UnloadHoldArea::Everything);
        assert!(level.unloads_held());
        assert!(level.unload_gate().defers(pos));
        drop(inner);
        assert!(level.unload_gate().defers(pos));
        drop(outer);
        assert!(!level.unload_gate().defers(pos));
        level.shutdown().await;
    }

    #[tokio::test]
    async fn cleaning_entity_chunk_keeps_it_cached_until_saved() {
        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let pos = Vector2::new(0, 0);
        level.spawn_entity_generation(pos);
        let chunk = level.get_entity_chunk(pos).await;
        chunk.data.lock().unwrap().push(NbtCompound::new());
        chunk.mark_dirty(true);

        level.clean_entity_chunks([pos]);
        let cached = level.get_entity_chunk_sync(&pos).unwrap();
        assert!(Arc::ptr_eq(&chunk, &cached));

        level.shutdown().await;
        let reopened = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let saved = reopened.get_entity_chunk(pos).await;
        assert_eq!(saved.data.lock().unwrap().len(), 1);
        reopened.shutdown().await;
    }

    /// Instead of the world generation.
    fn generate_empty_chunks(level: &Level) {
        let new_chunk = |pos: Vector2<i32>| {
            let chunk = ChunkData::empty_sync(pos.x, pos.y);
            chunk.mark_dirty(true);
            Some(chunk)
        };
        assert!(level.chunk_source.set(Box::new(new_chunk)).is_ok());
    }

    #[tokio::test]
    async fn a_save_waits_for_the_files_and_save_off_holds_them() {
        use crate::chunk::{format::pump::PumpFile, io::RegionFile};

        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        generate_empty_chunks(&level);
        let file = |x: i32| {
            level
                .level_folder
                .region_folder
                .join(format!("r.{x}.0.pump"))
        };
        let is_saved = |x: i32| {
            let region = PumpFile::open(&file(x), Vector2::new(x, 0)).unwrap();
            region.has_chunk(0)
        };
        let save = || async {
            timeout(
                Duration::from_secs(20),
                level.finish_save(level.request_save()),
            )
            .await
            .unwrap()
        };

        level.writes_held.store(true, Ordering::Relaxed);
        let pos = Vector2::new(0, 0);
        // Nothing needs it any more after this, so it would be written and unloaded.
        level.fetch_chunk(pos).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!is_saved(0));
        assert!(level.is_chunk_loaded(&pos));
        assert_eq!(save().await, Ok(()));
        assert!(is_saved(0));

        let _ = level.fetch_chunk(Vector2::new(32, 0)).await.unwrap();
        std::fs::create_dir(file(1)).unwrap();
        assert!(save().await.is_err());
        std::fs::remove_dir(file(1)).unwrap();
        // The stop writes what is held.
        level.shutdown().await;
        assert!(is_saved(1));
        assert!(save().await.is_err());
    }

    /// Everything in `folder` whose name contains `part`.
    fn files_with(folder: &std::path::Path, part: &str) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).unwrap();
        entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(part))
            .collect()
    }

    #[tokio::test]
    async fn a_damaged_chunk_is_copied_and_an_unread_one_stays() {
        use crate::chunk::{format::pump::PumpFile, io::RegionFile};

        let folder = TempDir::new().unwrap();
        let open = || {
            Level::from_root_folder(
                &LevelConfig::default(),
                folder.path().to_path_buf(),
                0,
                Dimension::OVERWORLD,
            )
            .unwrap()
        };
        let level = open();
        let [region, entities] = [
            level.level_folder.region_folder.clone(),
            level.level_folder.entities_folder.clone(),
        ];
        let origin = Vector2::new(0, 0);
        for folder in [&region, &entities] {
            std::fs::create_dir_all(folder).unwrap();
            let mut file = PumpFile::open(&folder.join("r.0.0.pump"), origin).unwrap();
            let chunk = bytes::Bytes::from_static(b"chunk");
            file.stage_chunk(0, PumpFile::encode_chunk(chunk, &()).unwrap());
            file.flush(true).unwrap();
            // Something that can't be opened as a file, like after a passing error.
            std::fs::create_dir(folder.join("r.1.0.pump")).unwrap();
        }
        let damaged = std::fs::read(region.join("r.0.0.pump")).unwrap();

        generate_empty_chunks(&level);

        let fetch = |x| {
            let level = level.clone();
            async move {
                timeout(
                    Duration::from_secs(20),
                    level.fetch_chunk(Vector2::new(x, 0)),
                )
                .await
            }
        };
        assert!(fetch(0).await.unwrap().is_some());
        assert!(fetch(32).await.unwrap().is_none());
        assert!(level.load_entity_chunk(origin).await.is_some());
        assert!(level.load_entity_chunk(Vector2::new(32, 0)).await.is_none());
        level.shutdown().await;

        for folder in [&region, &entities] {
            let kept = files_with(folder, "damaged");
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(std::fs::read(&kept[0]).unwrap(), damaged);
            assert!(folder.join("r.1.0.pump").is_dir());
        }
        // Both are replaced, so nothing is damaged any more.
        for folder in [region, entities] {
            let file = PumpFile::open(&folder.join("r.0.0.pump"), origin).unwrap();
            let chunk = PumpFile::decode_chunk(file.read_chunk(0).unwrap().unwrap());
            assert_ne!(chunk.unwrap(), b"chunk"[..]);
        }
    }

    #[tokio::test]
    async fn saved_ticks_run_after_the_chunk_loads() {
        use crate::chunk::format::anvil::SingleChunkDataSerializer;
        use crate::tick::{ScheduledTick, TickPriority};

        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let pos = Vector2::new(0, 0);
        let saved = ChunkData::empty_sync(0, 0);
        saved.block_ticks.schedule_tick(
            &ScheduledTick {
                delay: 2,
                priority: TickPriority::Normal,
                position: BlockPos::new(1, 64, 1),
                value: &Block::OBSERVER,
            },
            TickClock::default(),
            0,
        );
        let loaded = ChunkData::from_bytes(&saved.to_pump_bytes().unwrap(), pos).unwrap();
        level.loaded_chunks.insert(pos, Arc::new(loaded));
        level
            .loaded_chunk_changes
            .push(LoadedChunkChange::Loaded { pos, new: false });
        level.loaded_chunk_changes().for_each(drop);
        set_entities_live(&level, pos, true);

        let active = std::iter::once(pos).collect();
        let mut ticks = TickData::default();
        let mut due = Vec::new();
        for _ in 0..3 {
            tick_level(&level, &mut ticks, &active);
            due.push(ticks.block_ticks.len());
        }
        // Loaded between ticks at 0, so the tick runs after its delay, at 2.
        assert_eq!(due, [0, 1, 0]);
        level.shutdown().await;
    }

    /// One level tick as `World::tick_chunks` drives it.
    fn tick_level(level: &Level, ticks: &mut TickData, active: &FxHashSet<Vector2<i32>>) {
        let area = TickArea::level(level.advance_tick_clock(), active);
        level.get_tick_data(ticks, &area, 0);
        level.collect_fluid_ticks(ticks, &area);
    }

    fn tick_test_level(folder: &TempDir, chunks: &[Vector2<i32>]) -> Arc<Level> {
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        for &pos in chunks {
            level
                .loaded_chunks
                .insert(pos, ChunkData::empty_sync(pos.x, pos.y));
            set_entities_live(&level, pos, true);
        }
        level
    }

    fn set_entities_live(level: &Level, pos: Vector2<i32>, live: bool) {
        let chunk = level
            .loaded_entity_chunks
            .entry(pos)
            .or_insert_with(|| {
                Arc::new(ChunkEntityData {
                    x: pos.x,
                    z: pos.y,
                    data: std::sync::Mutex::new(Vec::new()),
                    live: AtomicBool::new(false),
                    dirty: AtomicBool::new(false),
                })
            })
            .clone();
        chunk.live.store(live, Ordering::Release);
        level.queue_entity_tick_update(pos);
    }

    #[tokio::test]
    async fn tick_limit_keeps_overflow_scheduled_across_chunks() {
        use crate::tick::TickPriority;
        let folder = TempDir::new().unwrap();
        let chunks = [Vector2::new(0, 0), Vector2::new(1, 0)];
        let level = tick_test_level(&folder, &chunks);
        let active = chunks.into_iter().collect();
        let mut ticks = TickData::default();
        for i in 0..65_536 {
            let pos = BlockPos::new(i % 16, i / 256, (i / 16) % 16);
            level.schedule_block_tick(&Block::OBSERVER, pos, 1, TickPriority::Normal);
        }
        let last = BlockPos::new(15, 255, 15);
        let urgent = BlockPos::new(16, 64, 0);
        level.schedule_block_tick(&Block::OBSERVER, urgent, 1, TickPriority::High);
        level.schedule_fluid_tick(&Fluid::WATER, urgent, 1, TickPriority::Normal);
        tick_level(&level, &mut ticks, &active);
        assert_eq!(ticks.block_ticks.len(), 65_536);
        assert_eq!(ticks.fluid_ticks.len(), 1);
        assert_eq!(ticks.block_ticks[0].position, urgent);
        assert!(level.is_block_tick_scheduled(&last, &Block::OBSERVER));
        level.schedule_block_tick(&Block::OBSERVER, last, 1, TickPriority::Normal);
        tick_level(&level, &mut ticks, &active);
        assert_eq!(ticks.block_ticks.len(), 1);
        assert_eq!(ticks.block_ticks[0].position, last);
        level.shutdown().await;
    }

    #[tokio::test]
    async fn ticks_wait_in_a_chunk_that_does_not_tick() {
        use crate::tick::TickPriority;
        // Vanilla `LevelTicks.tickCheck`: the tick stays queued and runs overdue later.
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        level.schedule_block_tick(
            &Block::OBSERVER,
            BlockPos::new(1, 64, 1),
            1,
            TickPriority::Normal,
        );

        let mut ticks = TickData::default();
        for _ in 0..3 {
            tick_level(&level, &mut ticks, &FxHashSet::default());
            assert!(ticks.block_ticks.is_empty());
        }
        tick_level(&level, &mut ticks, &std::iter::once(pos).collect());
        assert_eq!(ticks.block_ticks.len(), 1);
        let mut tracked = Vec::new();
        level.scheduled_chunks.extend(None, &mut tracked);
        assert!(!tracked.contains(&pos));
        level.shutdown().await;
    }

    /// A chunk holding one saved observer tick with delay 2, loaded between ticks.
    fn load_chunk_with_saved_tick(level: &Level, pos: Vector2<i32>) {
        use crate::chunk::format::anvil::SingleChunkDataSerializer;
        use crate::tick::{ScheduledTick, TickPriority};
        let saved = ChunkData::empty_sync(pos.x, pos.y);
        saved.block_ticks.schedule_tick(
            &ScheduledTick {
                delay: 2,
                priority: TickPriority::Normal,
                position: BlockPos::new(pos.x * 16 + 1, 64, pos.y * 16 + 1),
                value: &Block::OBSERVER,
            },
            TickClock::default(),
            0,
        );
        let loaded = ChunkData::from_bytes(&saved.to_pump_bytes().unwrap(), pos).unwrap();
        level.loaded_chunks.insert(pos, Arc::new(loaded));
        level
            .loaded_chunk_changes
            .push(LoadedChunkChange::Loaded { pos, new: false });
        level.loaded_chunk_changes().for_each(drop);
    }

    /// Ticks until the chunk's saved tick runs, returning how many level ticks that took.
    fn ticks_until_due(level: &Level, active: &FxHashSet<Vector2<i32>>) -> usize {
        let mut ticks = TickData::default();
        (1..=10)
            .find(|_| {
                tick_level(level, &mut ticks, active);
                !ticks.block_ticks.is_empty()
            })
            .expect("the saved tick runs")
    }

    #[tokio::test]
    async fn ticks_run_one_chunk_beyond_the_entity_ticking_range() {
        // Vanilla `inBlockTickingRange`: block ticking reaches one chunk further than entities.
        let folder = TempDir::new().unwrap();
        // (1, 1) is in the ring, (2, 0) beyond it.
        let level = tick_test_level(&folder, &[]);
        for pos in [Vector2::new(1, 1), Vector2::new(2, 0)] {
            load_chunk_with_saved_tick(&level, pos);
            set_entities_live(&level, pos, true);
        }
        let active: FxHashSet<_> = std::iter::once(Vector2::new(0, 0)).collect();
        assert_eq!(ticks_until_due(&level, &active), 2);
        let mut ticks = TickData::default();
        for _ in 0..5 {
            tick_level(&level, &mut ticks, &active);
            assert!(ticks.block_ticks.is_empty());
        }
        level.shutdown().await;
    }

    #[tokio::test]
    async fn saved_ticks_count_down_while_entities_load() {
        // Vanilla unpacks saved ticks when the chunk starts block ticking, but `tickCheck` runs
        // them only once the chunk's entities are loaded: the wait counts as delay.
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[]);
        load_chunk_with_saved_tick(&level, pos);
        set_entities_live(&level, pos, false);
        let active: FxHashSet<_> = std::iter::once(pos).collect();
        let mut ticks = TickData::default();
        for _ in 0..5 {
            tick_level(&level, &mut ticks, &active);
            assert!(ticks.block_ticks.is_empty());
        }
        set_entities_live(&level, pos, true);
        assert_eq!(ticks_until_due(&level, &active), 1);
        level.shutdown().await;
    }

    #[tokio::test]
    async fn a_region_alone_counts_its_scheduled_ticks_down() {
        use crate::tick::TickPriority;
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        let clock = |now| TickClock { id: 1, now };
        let now = Arc::new(AtomicI64::new(100));
        let region_now = now.clone();
        level.set_region_clock(move |chunk| {
            (chunk == pos).then(|| clock(region_now.load(Ordering::Relaxed)))
        });
        let block = BlockPos::new(1, 64, 1);
        level.schedule_block_tick(&Block::OBSERVER, block, 4, TickPriority::Normal);

        let active: FxHashSet<_> = std::iter::once(pos).collect();
        let sections = std::iter::once(pumpkin_region::section_of(pos.x, pos.y)).collect();
        let none = FxHashSet::default();
        let mut ticks = TickData::default();
        for tick in 1..=4 {
            // The server tick runs next to the region and more often than a slow one.
            for _ in 0..3 {
                let area = TickArea::level(level.advance_tick_clock(), &none);
                level.get_tick_data(&mut ticks, &area, 0);
                assert!(ticks.block_ticks.is_empty());
            }
            let area = TickArea {
                sections: Some(&sections),
                ..TickArea::level(clock(100 + tick), &active)
            };
            now.store(100 + tick, Ordering::Relaxed);
            level.get_tick_data(&mut ticks, &area, 0);
            assert_eq!(
                ticks.block_ticks.len(),
                usize::from(tick == 4),
                "tick {tick}"
            );
        }
        level.shutdown().await;
    }

    #[tokio::test]
    async fn fluid_ticks_are_collected_after_the_block_ticks() {
        use crate::tick::TickPriority;
        // Vanilla `ServerLevel.tick` runs `fluidTicks.tick` after the block ticks ran.
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        let active: FxHashSet<_> = std::iter::once(pos).collect();
        let (due, fresh) = (BlockPos::new(1, 64, 1), BlockPos::new(2, 64, 1));
        level.schedule_fluid_tick(&Fluid::WATER, due, 1, TickPriority::Normal);

        let mut ticks = TickData::default();
        let area = TickArea::level(level.advance_tick_clock(), &active);
        level.get_tick_data(&mut ticks, &area, 0);
        // While the block ticks run, the due water tick still counts as scheduled, so a
        // neighbor update can't queue a second one.
        assert!(level.is_fluid_tick_scheduled(&due, &Fluid::WATER));
        level.schedule_fluid_tick(&Fluid::WATER, due, 1, TickPriority::Normal);
        // A tick scheduled now without delay still runs in this tick.
        level.schedule_fluid_tick(&Fluid::WATER, fresh, 0, TickPriority::Normal);
        level.collect_fluid_ticks(&mut ticks, &area);
        let ran: Vec<_> = ticks.fluid_ticks.iter().map(|t| t.position).collect();
        assert_eq!(ran, [due, fresh]);

        tick_level(&level, &mut ticks, &active);
        assert!(ticks.fluid_ticks.is_empty());
        level.shutdown().await;
    }

    #[tokio::test]
    async fn fluid_ticks_save_with_the_level_time_during_block_ticks() {
        use crate::tick::TickPriority;
        // Vanilla `getTicksForSerialization` packs both queues with the same level time.
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        let active: FxHashSet<_> = std::iter::once(pos).collect();
        level.schedule_fluid_tick(
            &Fluid::WATER,
            BlockPos::new(1, 64, 1),
            5,
            TickPriority::Normal,
        );

        let mut ticks = TickData::default();
        let area = TickArea::level(level.advance_tick_clock(), &active);
        level.get_tick_data(&mut ticks, &area, 0);
        // A save while the block ticks run.
        let saved = level
            .read_chunk_sync(&pos, |chunk| chunk.fluid_ticks.to_vec())
            .unwrap();
        assert_eq!(saved[0].delay, 4);
        level.shutdown().await;
    }

    #[tokio::test]
    async fn entities_loaded_mid_tick_count_from_the_next_tick() {
        use crate::tick::TickPriority;
        // Vanilla applies entity loads between ticks, so both phases of a tick agree and
        // the block tick still runs before the fluid tick.
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        set_entities_live(&level, pos, false);
        let active: FxHashSet<_> = std::iter::once(pos).collect();
        level.schedule_block_tick(
            &Block::OBSERVER,
            BlockPos::new(1, 64, 1),
            1,
            TickPriority::Normal,
        );
        level.schedule_fluid_tick(
            &Fluid::WATER,
            BlockPos::new(2, 64, 1),
            1,
            TickPriority::Normal,
        );

        let mut ticks = TickData::default();
        let area = TickArea::level(level.advance_tick_clock(), &active);
        level.get_tick_data(&mut ticks, &area, 0);
        assert!(ticks.block_ticks.is_empty());
        // The async activation finishes between the block and the fluid phase.
        set_entities_live(&level, pos, true);
        level.collect_fluid_ticks(&mut ticks, &area);
        assert!(ticks.fluid_ticks.is_empty());

        tick_level(&level, &mut ticks, &active);
        assert_eq!((ticks.block_ticks.len(), ticks.fluid_ticks.len()), (1, 1));
        level.shutdown().await;
    }

    #[tokio::test]
    async fn refused_entity_chunk_is_not_cached() {
        use crate::chunk::{
            format::{anvil::WORLD_DATA_VERSION, pump::PumpFile},
            io::RegionFile,
        };
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[]);
        let mut root = NbtCompound::new();
        root.put_int("DataVersion", WORLD_DATA_VERSION + 1);
        let bytes = pumpkin_nbt::Nbt::new(String::new(), root).write();
        let entities = &level.level_folder.entities_folder;
        std::fs::create_dir_all(entities).unwrap();
        let mut region = PumpFile::open(&entities.join(PumpFile::file_name(pos)), pos).unwrap();
        region.stage_chunk(0, PumpFile::encode_chunk(bytes, &()).unwrap());
        region.flush(true).unwrap();
        drop(region);

        assert!(level.load_entity_chunk(pos).await.is_none());
        assert!(
            level
                .get_entity_chunk(pos)
                .await
                .data
                .lock()
                .unwrap()
                .is_empty()
        );
        assert!(level.get_entity_chunk_sync(&pos).is_none());
        level.shutdown().await;
    }

    #[tokio::test]
    async fn evicted_entity_chunk_stays_ready_until_the_tick_ends() {
        use crate::tick::TickPriority;
        let folder = TempDir::new().unwrap();
        let pos = Vector2::new(0, 0);
        let level = tick_test_level(&folder, &[pos]);
        let active: FxHashSet<_> = std::iter::once(pos).collect();
        let water = BlockPos::new(2, 64, 1);
        let mut ticks = TickData::default();
        level.schedule_fluid_tick(&Fluid::WATER, water, 1, TickPriority::Normal);
        let area = TickArea::level(level.advance_tick_clock(), &active);
        level.get_tick_data(&mut ticks, &area, 0);
        // A cleanup task evicts the chunk between the block and the fluid phase.
        set_entities_live(&level, pos, false);
        level.loaded_entity_chunks.remove(&pos);
        level.collect_fluid_ticks(&mut ticks, &area);
        assert_eq!(ticks.fluid_ticks.len(), 1);

        level.schedule_fluid_tick(&Fluid::WATER, water, 1, TickPriority::Normal);
        tick_level(&level, &mut ticks, &active);
        assert!(ticks.fluid_ticks.is_empty());
        assert_eq!(ticks.chunks_waiting_for_entities, [pos]);
        level.shutdown().await;
    }

    #[tokio::test]
    async fn ticks_of_different_chunks_run_in_schedule_order() {
        use crate::tick::TickPriority;
        // Vanilla `drainContainers`: chunks don't run one after another, their ticks merge by
        // (priority, schedule order).
        let folder = TempDir::new().unwrap();
        let (west, east) = (Vector2::new(0, 0), Vector2::new(1, 0));
        let level = tick_test_level(&folder, &[west, east]);
        for x in [17, 1, 18, 2] {
            level.schedule_block_tick(
                &Block::OBSERVER,
                BlockPos::new(x, 64, 1),
                2,
                TickPriority::Normal,
            );
        }

        let active = [west, east].into_iter().collect();
        let mut ticks = TickData::default();
        tick_level(&level, &mut ticks, &active);
        assert!(ticks.block_ticks.is_empty());
        tick_level(&level, &mut ticks, &active);
        let order: Vec<_> = ticks.block_ticks.iter().map(|t| t.position.0.x).collect();
        assert_eq!(order, [17, 1, 18, 2]);
        level.shutdown().await;
    }

    #[tokio::test]
    async fn generating_entity_chunk_twice_keeps_existing_records() {
        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let pos = Vector2::new(0, 0);

        level.spawn_entity_generation(pos);
        let first = level.get_entity_chunk(pos).await;
        first.data.lock().unwrap().push(NbtCompound::new());
        first.mark_dirty(true);

        level.spawn_entity_generation(pos);
        let cached = level.get_entity_chunk(pos).await;
        assert!(Arc::ptr_eq(&first, &cached));
        assert_eq!(cached.data.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn saved_pump_chunk_waits_for_its_custom_biome() {
        use crate::biome::custom;
        use crate::chunk::palette::BiomePalette;

        let folder = TempDir::new().unwrap();
        let level = Level::from_root_folder(
            &LevelConfig::default(),
            folder.path().to_path_buf(),
            0,
            Dimension::OVERWORLD,
        )
        .unwrap();
        let old_id = 243;
        let new_id = 244;
        let name = "pumpkin_test:late_pump_biome";
        let pos = Vector2::new(0, 0);
        let marker = Block::DIAMOND_BLOCK.default_state.id;
        custom::register(old_id, name);
        let saved = ChunkData::empty_sync(0, 0);
        saved.light_populated.store(true, Ordering::Relaxed);
        saved.section.biome_sections.write().unwrap()[0] = BiomePalette::Homogeneous(old_id);
        saved.set_block_absolute_y(0, 64, 0, marker);
        saved.mark_dirty(true);
        level.write_chunks(vec![(pos, saved)]).await;
        level.chunk_saver.flush_all().await;

        custom::register(old_id, "pumpkin_test:late_pump_reused_id");
        let chunk = level.try_get_or_fetch_chunk(pos, Arc::clone);
        assert!(
            tokio::time::timeout(Duration::from_secs(5), chunk)
                .await
                .expect("a missing plugin must not keep a force ticket alive")
                .is_none()
        );
        assert!(!level.is_chunk_loaded(&pos));

        custom::register(new_id, name);
        let loaded = tokio::time::timeout(
            Duration::from_secs(5),
            level.get_or_fetch_chunk(pos, Arc::clone),
        )
        .await
        .expect("saved chunk loads after its biome is registered");
        assert_eq!(loaded.section.get_block_absolute_y(0, 64, 0), Some(marker));
        assert_eq!(
            loaded.section.get_rough_biome_absolute_y(0, -64, 0),
            Some(new_id)
        );
        level.shutdown().await;
    }

    #[tokio::test]
    async fn dimension_paths_26_2() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().to_path_buf();
        let config = LevelConfig::default();

        let overworld_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::OVERWORLD).unwrap();
        assert_eq!(
            overworld_level.level_folder.dim_folder,
            root.join("dimensions").join("minecraft").join("overworld")
        );
        assert_eq!(
            overworld_level.level_folder.region_folder,
            root.join("dimensions")
                .join("minecraft")
                .join("overworld")
                .join("region")
        );

        let nether_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::THE_NETHER).unwrap();
        assert_eq!(
            nether_level.level_folder.dim_folder,
            root.join("dimensions").join("minecraft").join("the_nether")
        );

        let end_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::THE_END).unwrap();
        assert_eq!(
            end_level.level_folder.dim_folder,
            root.join("dimensions").join("minecraft").join("the_end")
        );
    }

    #[tokio::test]
    async fn legacy_dimension_fallback() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().to_path_buf();
        let config = LevelConfig::default();

        // Create legacy directories
        std::fs::create_dir_all(root.join("region")).unwrap();
        std::fs::create_dir_all(root.join("DIM-1").join("region")).unwrap();
        std::fs::create_dir_all(root.join("DIM1").join("region")).unwrap();

        let overworld_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::OVERWORLD).unwrap();
        assert_eq!(overworld_level.level_folder.dim_folder, root);

        let nether_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::THE_NETHER).unwrap();
        assert_eq!(nether_level.level_folder.dim_folder, root.join("DIM-1"));

        let end_level =
            Level::from_root_folder(&config, root.clone(), 0, Dimension::THE_END).unwrap();
        assert_eq!(end_level.level_folder.dim_folder, root.join("DIM1"));
    }
}
