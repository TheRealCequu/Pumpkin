//! Runs the regions of all worlds on the region threads.

use std::{
    sync::{Arc, Weak, atomic::Ordering},
    time::{Duration, Instant},
};

use dashmap::DashMap;
use pumpkin_region::{
    Pause, RegionHooks, RegionScheduler, Regionizer, RegionizerConfig, RunningTick, TickHandle,
    TickOutcome, TickStats, Tickable,
};
use pumpkin_util::math::vector2::Vector2;
use rustc_hash::FxBuildHasher;
use tracing::error;
use uuid::Uuid;

use super::{RegionCell, RegionState, WorldRegion};
use crate::{server::tick_rate_manager::RegionTurn, world::World};

/// Vanilla's server thread gets this much too.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// The threads that tick regions, shared by all worlds.
pub struct RegionThreads {
    scheduler: RegionScheduler,
    /// The running regions by world and region id.
    regions: DashMap<(Uuid, u64), (Arc<RegionTicker>, TickHandle), FxBuildHasher>,
}

/// A region as commands and the watchdog see it.
pub struct RegionReport {
    pub id: u64,
    pub world: Arc<World>,
    /// Middle of the active chunks.
    pub center: Vector2<i32>,
    pub chunks: usize,
    pub players: usize,
    pub entities: usize,
    pub stats: TickStats,
}

impl RegionThreads {
    /// `threads` 0 picks a count for this machine.
    pub fn new(threads: usize) -> std::io::Result<Self> {
        let threads = if threads == 0 {
            // The rest is for chunk generation, networking and the simulation pool.
            let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
            (cpus * 3 / 4).max(1)
        } else {
            threads
        };
        Ok(Self {
            scheduler: RegionScheduler::new(threads, STACK_SIZE)?,
            regions: DashMap::default(),
        })
    }

    #[must_use]
    pub const fn thread_count(&self) -> usize {
        self.scheduler.thread_count()
    }

    /// Reports ticks that hang to the log.
    pub fn watch(self: &Arc<Self>) -> std::io::Result<()> {
        super::watchdog::spawn(self)
    }

    /// The region with this scheduler id, for the log.
    pub(super) fn describe(&self, scheduler_id: u64) -> String {
        let found = self.regions.iter().find_map(|entry| {
            let (ticker, handle) = entry.value();
            (handle.id() == scheduler_id).then(|| ticker.clone())
        });
        found.map_or_else(
            || "a region that is gone".to_owned(),
            |ticker| ticker.describe(),
        )
    }

    /// Lets the world's regions tick on their own from now on.
    pub fn attach(self: &Arc<Self>, world: &Arc<World>) {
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

    /// Waits for the running ticks and holds back new ones until the guard is dropped.
    #[must_use]
    pub fn pause(&self) -> Option<Pause<'_>> {
        self.scheduler.pause()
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
            ticker.region.data.0.counted_ticks.load(Ordering::Relaxed) >= ticks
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

    /// The number of regions and how many threads' worth of work they are.
    #[must_use]
    pub fn load(&self, window: Duration) -> (usize, f64) {
        self.regions.iter().fold((0, 0.0), |(count, load), entry| {
            (count + 1, load + entry.value().1.stats(window).utilisation)
        })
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
            region: region.clone(),
        });
        let handle = threads.scheduler.schedule(ticker.clone());
        threads
            .regions
            .insert((self.world_id, region.id), (ticker, handle.clone()));
        self.handles.insert(region.id, handle);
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
    region: Arc<WorldRegion>,
}

impl RegionTicker {
    fn describe(&self) -> String {
        let state = &self.region.data.0;
        let center = state.center();
        let world = self.world.upgrade();
        format!(
            "region {} of {} around chunk {}, {}, busy with {}",
            state.id,
            world.as_ref().map_or("?", |world| world.get_world_name()),
            center.x,
            center.y,
            state.phase().name(),
        )
    }

    fn report(&self, handle: &TickHandle, window: Duration) -> Option<RegionReport> {
        let world = self.world.upgrade()?;
        let state = &self.region.data.0;
        Some(RegionReport {
            id: self.region.id,
            center: state.center(),
            chunks: state.view().active_chunks.len(),
            players: world.players_of(state).len(),
            entities: world.entities_of(state).len(),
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
        let (Some(server), Some(regionizer)) = (world.server.upgrade(), world.regions.regionizer())
        else {
            return TickOutcome::Parked;
        };
        if !regionizer.try_start_tick(&self.region) {
            return TickOutcome::Blocked;
        }
        let _finish = FinishTick {
            regionizer,
            region: &self.region,
        };
        let turn = server
            .tick_rate_manager
            .region_turn(&self.region.data.0.counted_ticks);
        if turn == RegionTurn::Wait {
            return TickOutcome::Blocked;
        }
        world.tick_threaded_region(&server, &self.region, turn);
        // Also when it now has to wait for a merge: the next tick finds out.
        TickOutcome::Ticked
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
