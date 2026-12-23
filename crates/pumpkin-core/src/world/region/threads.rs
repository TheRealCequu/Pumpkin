//! Runs the regions of all worlds on the region threads.

use std::{
    sync::{Arc, Weak, atomic::Ordering},
    time::{Duration, Instant},
};

use dashmap::DashMap;
use pumpkin_config::region_threading::RegionThreadingConfig;
use pumpkin_region::{
    Gate, RegionHooks, RegionScheduler, Regionizer, RegionizerConfig, RunningTick, TickHandle,
    TickOutcome, TickStats, Tickable,
};
use pumpkin_util::math::vector2::Vector2;
use rustc_hash::FxBuildHasher;
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{ROOT_REGION, RegionCell, RegionState, WorldRegion};
use crate::{
    server::{Server, status::RegionLoad, tick_rate_manager::RegionTurn},
    world::World,
};

/// Vanilla's server thread gets this much too.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// Stands for every world in `region_threading.whole_worlds`.
const EVERY_WORLD: &str = "*";

/// The threads that tick regions, shared by all worlds, and those of the whole worlds.
pub struct RegionThreads {
    scheduler: RegionScheduler,
    /// Off when only the whole worlds have threads.
    splits_worlds: bool,
    /// `region_threading.whole_worlds` without spelling differences.
    whole_worlds: Vec<String>,
    /// The running regions by world and region id. A whole world has its root region here.
    regions: DashMap<(Uuid, u64), (Arc<RegionTicker>, TickHandle), FxBuildHasher>,
}

/// A region as commands see it.
pub struct RegionReport {
    pub id: u64,
    pub world: Arc<World>,
    /// Middle of the active chunks.
    pub center: Vector2<i32>,
    pub chunks: usize,
    pub players: usize,
    pub entities: usize,
    pub resting_entities: usize,
    pub stats: TickStats,
}

/// A world name as [`is_called`] compares it.
pub(super) fn plain_name(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_prefix("minecraft:").unwrap_or(&name).to_owned()
}

/// Whether `name`, a [`plain_name`], means this world.
pub(super) fn is_called(world: &World, name: &str) -> bool {
    plain_name(world.own_name()) == name
        || (world.is_in_main_folder() && plain_name(world.dimension.minecraft_name) == name)
}

impl RegionThreads {
    pub fn new(config: &RegionThreadingConfig, gate: Arc<Gate>) -> std::io::Result<Self> {
        let threads = match config.threads {
            _ if !config.enabled => 0,
            0 => {
                // The rest is for chunk generation, networking and the simulation pool.
                let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
                (cpus * 3 / 4).max(1)
            }
            threads => threads,
        };
        Ok(Self {
            scheduler: RegionScheduler::new(threads, STACK_SIZE, gate)?,
            splits_worlds: config.enabled,
            whole_worlds: config
                .whole_worlds
                .iter()
                .map(|it| plain_name(it))
                .collect(),
            regions: DashMap::default(),
        })
    }

    /// The number of threads that split worlds share.
    #[must_use]
    pub const fn thread_count(&self) -> usize {
        self.scheduler.thread_count()
    }

    #[must_use]
    pub const fn splits_worlds(&self) -> bool {
        self.splits_worlds
    }

    /// Warns about names in the config that none of the `loaded` worlds has.
    pub fn warn_about_unknown_worlds(&self, loaded: &[Arc<World>]) {
        for name in &self.whole_worlds {
            if name != EVERY_WORLD && !loaded.iter().any(|world| is_called(world, name)) {
                let known: Vec<_> = loaded.iter().map(|world| world.own_name()).collect();
                warn!(
                    "region_threading.whole_worlds: {name:?} is none of the loaded worlds ({})",
                    known.join(", ")
                );
            }
        }
    }

    /// Reports ticks that hang to the log.
    pub fn watch(self: &Arc<Self>) -> std::io::Result<()> {
        super::watchdog::spawn(self)
    }

    /// The region with this scheduler id, for the log.
    pub(crate) fn describe(&self, scheduler_id: u64) -> String {
        let found = self.regions.iter().find_map(|entry| {
            let (ticker, handle) = entry.value();
            (handle.id() == scheduler_id).then(|| ticker.clone())
        });
        found.map_or_else(
            || "a region that is gone".to_owned(),
            |ticker| ticker.describe(),
        )
    }

    /// Lets the world tick on its own from now on, whole or split into regions. Without region
    /// threading, a world that is not whole stays in the server tick.
    pub fn attach(self: &Arc<Self>, world: &Arc<World>) {
        let is_whole = |name: &String| name == EVERY_WORLD || is_called(world, name);
        if self.whole_worlds.iter().any(is_whole) {
            match self.attach_whole(world) {
                Ok(()) => return,
                Err(err) => error!("No thread for the world {}: {err}", world.own_name()),
            }
        }
        if self.splits_worlds {
            self.attach_split(world);
        }
    }

    /// Ticks the root region of the world on a new thread.
    fn attach_whole(&self, world: &Arc<World>) -> std::io::Result<()> {
        let name = world.own_name();
        let ticker = Arc::new(RegionTicker {
            world: Arc::downgrade(world),
            state: world.regions.root.clone(),
            region: None,
        });
        if let Some(server) = world.server.upgrade() {
            let counted = server.tick_rate_manager.counted_ticks();
            ticker.state.counted_ticks.store(counted, Ordering::Relaxed);
        }
        // The first tick must know.
        world.regions.whole.store(true, Ordering::Release);
        let handle = self
            .scheduler
            .schedule_alone(ticker.clone(), format!("World-{name}"))
            .inspect_err(|_| world.regions.whole.store(false, Ordering::Release))?;
        info!("The world {name} ticks as one region on its own thread");
        self.regions
            .insert((world.uuid, ROOT_REGION), (ticker, handle.clone()));
        // Its first tick may have missed the last wake-up of a sprint.
        self.scheduler.wake(&handle);
        Ok(())
    }

    /// Ends the ticks of a whole world and waits for the one that runs.
    pub(super) async fn stop_whole(&self, world: &World) {
        let key = (world.uuid, ROOT_REGION);
        let Some(handle) = self.regions.get(&key).map(|entry| entry.value().1.clone()) else {
            return;
        };
        self.scheduler.cancel(&handle);
        while handle.is_running() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.regions.remove(&key);
    }

    fn attach_split(self: &Arc<Self>, world: &Arc<World>) {
        let hooks = Arc::new(WorldHooks {
            threads: Arc::downgrade(self),
            world: Arc::downgrade(world),
            world_id: world.uuid,
            handles: DashMap::default(),
        });
        let new_world = Arc::downgrade(world);
        let regionizer = Regionizer::new(RegionizerConfig::default(), hooks, move |id| {
            let world = new_world.upgrade();
            let world_age = world.as_ref().map_or(0, |world| world.get_world_age());
            let state = RegionState::new(id, world_age, world_age);
            if let Some(server) = world.and_then(|world| world.server.upgrade()) {
                let counted = server.tick_rate_manager.counted_ticks();
                state.counted_ticks.store(counted, Ordering::Relaxed);
            }
            RegionCell(Arc::new(state))
        });
        if world.regions.threaded.set(regionizer).is_err() {
            return;
        }
        let clock_world = Arc::downgrade(world);
        world.level.set_region_clock(move |chunk| {
            let region = clock_world.upgrade()?.region_at(chunk);
            (!region.is_root()).then(|| region.clock())
        });
        // The chunks that are active already need their regions too.
        let active: Vec<_> = world
            .active_chunks
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .copied()
            .collect();
        world.regions.update_active(&active, &[]);
    }

    /// Waits for the running ticks and starts no new ones.
    pub fn stop(&self) {
        self.scheduler.stop();
    }

    /// Starts no new ticks, without waiting for the running ones.
    pub fn halt(&self) {
        self.scheduler.halt();
    }

    /// Wakes the regions that wait for the next tick of a sprint.
    pub fn wake_all(&self) {
        for region in &self.regions {
            self.scheduler.wake(&region.value().1);
        }
    }

    /// Whether all regions ran, or run right now, this many of the counted ticks.
    #[must_use]
    pub fn all_ran(&self, ticks: i64) -> bool {
        self.regions.iter().all(|region| {
            let ticker = &region.value().0;
            ticker.state.counted_ticks.load(Ordering::Relaxed) >= ticks
                || ticker.world.strong_count() == 0
        })
    }

    /// The ticks running right now, to find stuck ones.
    #[must_use]
    pub fn running(&self) -> Vec<RunningTick> {
        self.scheduler.running()
    }

    #[must_use]
    pub fn reports(&self, window: Duration) -> Vec<RegionReport> {
        self.regions
            .iter()
            .filter_map(|entry| entry.value().0.report(&entry.value().1, window))
            .collect()
    }

    /// Every region with the ticks it ran since `since`.
    #[must_use]
    pub fn ticks_since(&self, since: Instant) -> Vec<(RegionReport, Vec<(Instant, Duration)>)> {
        self.regions
            .iter()
            .filter_map(|entry| {
                let (ticker, handle) = entry.value();
                let report = ticker.report(handle, since.elapsed())?;
                Some((report, handle.ticks_since(since)))
            })
            .collect()
    }

    #[must_use]
    pub fn load(&self, window: Duration) -> RegionLoad {
        let mut load = RegionLoad {
            threads: self.thread_count(),
            ..RegionLoad::default()
        };
        for entry in &self.regions {
            load.regions += 1;
            load.threads += usize::from(entry.key().1 == ROOT_REGION);
            load.used += entry.value().1.stats(window).utilisation;
        }
        load
    }

    #[must_use]
    pub fn stats_of(
        &self,
        world: &World,
        region: &RegionState,
        window: Duration,
    ) -> Option<TickStats> {
        let entry = self.regions.get(&(world.uuid, region.id))?;
        Some(entry.value().1.stats(window))
    }
}

struct WorldHooks {
    threads: Weak<RegionThreads>,
    world: Weak<World>,
    world_id: Uuid,
    handles: DashMap<u64, TickHandle, FxBuildHasher>,
}

impl RegionHooks<RegionCell> for WorldHooks {
    fn created(&self, region: &Arc<WorldRegion>) {
        let Some(threads) = self.threads.upgrade() else {
            return;
        };
        let ticker = Arc::new(RegionTicker {
            world: self.world.clone(),
            state: region.data.0.clone(),
            region: Some(region.clone()),
        });
        let handle = threads.scheduler.schedule(ticker.clone());
        threads
            .regions
            .insert((self.world_id, region.id), (ticker, handle.clone()));
        self.handles.insert(region.id, handle.clone());
        // Its first tick may have missed the last wake-up of a sprint.
        threads.scheduler.wake(&handle);
    }

    fn ready(&self, region: &Arc<WorldRegion>) {
        if let Some(threads) = self.threads.upgrade()
            && let Some(handle) = self.handles.get(&region.id)
        {
            threads.scheduler.wake(&handle);
        }
    }

    fn removed(&self, region: &Arc<WorldRegion>) {
        if let Some((_, handle)) = self.handles.remove(&region.id)
            && let Some(threads) = self.threads.upgrade()
        {
            threads.scheduler.cancel(&handle);
            threads.regions.remove(&(self.world_id, region.id));
        }
        // A region that merged has no mail left. Of one that died, the root takes over.
        if let Some(world) = self.world.upgrade() {
            region.data.0.close_into(&world.regions.root);
        }
    }
}

struct RegionTicker {
    world: Weak<World>,
    state: Arc<RegionState>,
    /// `None` for the root region of a whole world.
    region: Option<Arc<WorldRegion>>,
}

impl RegionTicker {
    /// Ticks the region if it is its turn.
    fn run(&self, world: &Arc<World>, server: &Arc<Server>) -> TickOutcome {
        let turn = server
            .tick_rate_manager
            .region_turn(&self.state.counted_ticks);
        if turn == RegionTurn::Wait {
            return TickOutcome::Blocked;
        }
        world.tick_threaded_region(server, self.region.as_deref(), turn);
        TickOutcome::Ticked
    }

    fn describe(&self) -> String {
        let state = &self.state;
        let world = self.world.upgrade();
        let phase = state.phase().name();
        if self.region.is_none() {
            let name = world.as_ref().map_or("?", |world| world.own_name());
            return format!("the whole world {name}, busy with {phase}");
        }
        let center = state.center();
        format!(
            "region {} of {} around chunk {}, {}, busy with {phase}",
            state.id,
            world.as_ref().map_or("?", |world| world.get_world_name()),
            center.x,
            center.y,
        )
    }

    fn report(&self, handle: &TickHandle, window: Duration) -> Option<RegionReport> {
        let world = self.world.upgrade()?;
        let state = &self.state;
        Some(RegionReport {
            id: state.id,
            center: state.center(),
            chunks: world.active_chunks_of(state).len(),
            players: world.players_of(state).len(),
            entities: world.entities_of(state).len(),
            resting_entities: state.resting_entities.load(Ordering::Relaxed),
            stats: handle.stats(window),
            world,
        })
    }
}

/// Gives the region back even when its tick panics. The regionizer then merges or splits it if
/// that had to wait for the tick.
struct FinishTick<'a> {
    regionizer: &'a Regionizer<RegionCell>,
    region: &'a WorldRegion,
}

impl Drop for FinishTick<'_> {
    fn drop(&mut self) {
        self.regionizer.finish_tick(self.region);
    }
}

impl Tickable for RegionTicker {
    fn tick(&self) -> TickOutcome {
        let Some(world) = self.world.upgrade() else {
            return TickOutcome::Parked;
        };
        let Some(server) = world.server.upgrade() else {
            return TickOutcome::Parked;
        };
        let Some(region) = &self.region else {
            if world.regions.initializing.load(Ordering::Acquire) {
                return TickOutcome::Blocked;
            }
            return self.run(&world, &server);
        };
        let Some(regionizer) = world.regions.regionizer() else {
            return TickOutcome::Parked;
        };
        if !regionizer.try_start_tick(region) {
            return TickOutcome::Blocked;
        }
        let _finish = FinishTick { regionizer, region };
        // Also when it now has to wait for a merge: the next tick finds out.
        self.run(&world, &server)
    }

    fn period(&self) -> Duration {
        let manager = self
            .world
            .upgrade()
            .and_then(|world| world.server.upgrade());
        manager.map_or(Duration::from_millis(50), |server| {
            if server.tick_rate_manager.is_sprint_tick() {
                return Duration::ZERO;
            }
            let nanos = server.tick_rate_manager.nanoseconds_per_tick();
            Duration::from_nanos(nanos.try_into().unwrap_or(50_000_000))
        })
    }

    fn panicked(&self, message: &str) {
        error!("A region tick failed ({}): {message}", self.describe());
    }
}
