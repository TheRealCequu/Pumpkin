//! Spreads the work of one region's tick over several threads.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rayon::prelude::*;

use super::{RegionScope, RegionState, mark_server_tick_thread};
use crate::{containment::uncontained, server::Server, world::World};

/// A quarter of the time a tick has.
const BUSY_TICK: Duration = Duration::from_micros(12_500);

/// The threads for the parallel parts of a tick.
pub struct SimulationPool {
    threads: rayon::ThreadPool,
    /// Threads that no region uses right now.
    idle: AtomicUsize,
}

impl SimulationPool {
    pub fn new(threads: usize) -> Result<Self, rayon::ThreadPoolBuildError> {
        let threads = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("Simulation-{i}"))
            // Without region threading they run the server tick. With it, everything they do is
            // in the scope of a region, which counts first.
            .start_handler(|_| mark_server_tick_thread())
            .build()?;
        let idle = AtomicUsize::new(threads.current_num_threads());
        Ok(Self { threads, idle })
    }

    /// Runs the server tick on the pool. Only without region threading: a pool thread that waits
    /// takes on other work, which would tie the regions together.
    pub fn install<R: Send>(&self, work: impl FnOnce() -> R + Send) -> R {
        self.threads.install(work)
    }

    /// Reserves up to `wanted` idle threads.
    fn reserve(&self, wanted: usize) -> usize {
        let mut reserved = 0;
        let _ = self
            .idle
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |idle| {
                reserved = idle.min(wanted);
                (reserved > 0).then(|| idle - reserved)
            });
        reserved
    }
}

/// Gives a reserved thread back.
struct Reserved<'a>(&'a SimulationPool);

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        self.0.idle.fetch_add(1, Ordering::AcqRel);
    }
}

/// Who else works on the tick of a region.
#[derive(Clone, Copy)]
enum Helpers<'a> {
    /// Every thread of the pool, on which the server tick runs without region threading.
    All,
    /// The threads of the pool that no other region uses.
    Idle(&'a SimulationPool),
    /// Nobody: all of a whole world happens on its own thread.
    None,
}

/// Runs the parts of a region's tick, on several threads where that pays off.
///
/// With region threading, the thread that ticks the region works through the parts itself and only
/// idle pool threads help it. So it never waits for the work of another region.
pub struct RegionJobs<'a> {
    world: &'a World,
    pub region: &'a Arc<RegionState>,
    helpers: Helpers<'a>,
    /// Whether [`Self::each`] and [`Self::batches`] do everything on this thread.
    in_order: bool,
}

impl<'a> RegionJobs<'a> {
    pub fn new(world: &'a World, server: &'a Server, region: &'a Arc<RegionState>) -> Self {
        let in_order = server.ticks_in_order();
        let helpers = if world.regions.is_whole() {
            Helpers::None
        } else if in_order || world.regions.regionizer().is_some() {
            Helpers::Idle(&server.simulation_pool)
        } else {
            Helpers::All
        };
        Self {
            world,
            region,
            helpers,
            in_order,
        }
    }

    #[cfg(test)]
    pub const fn without_server(world: &'a World) -> Self {
        Self {
            world,
            region: &world.regions.root,
            helpers: Helpers::All,
            in_order: false,
        }
    }

    /// Whether it pays to look for work that can run at the same time. A region with time to
    /// spare only takes it from the others.
    pub fn pays_to_plan(&self) -> bool {
        match self.helpers {
            _ if self.in_order => false,
            Helpers::All => true,
            Helpers::Idle(_) => self.region.average_tick() > BUSY_TICK,
            Helpers::None => false,
        }
    }

    /// Calls `work` with every number below `count`, the low ones first.
    pub fn each(&self, count: usize, work: impl Fn(usize) + Sync) {
        if self.in_order {
            (0..count).for_each(work);
        } else {
            self.spread(count, work);
        }
    }

    fn spread(&self, count: usize, work: impl Fn(usize) + Sync) {
        // One of the helpers may be in the middle of something that is contained.
        let work = |index| uncontained(|| work(index));
        let pool = match self.helpers {
            Helpers::All => {
                (0..count).into_par_iter().with_max_len(1).for_each(work);
                return;
            }
            Helpers::Idle(pool) => pool,
            Helpers::None => {
                (0..count).for_each(work);
                return;
            }
        };
        let next = AtomicUsize::new(0);
        let work_through = || {
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count {
                    break;
                }
                work(index);
            }
        };
        // A helper must not wait for helpers of its own, see `SimulationPool::install`.
        if count < 2 || pool.threads.current_thread_index().is_some() {
            work_through();
            return;
        }
        let helpers = pool.reserve(count - 1);
        pool.threads.in_place_scope(|scope| {
            for _ in 0..helpers {
                scope.spawn(|_| {
                    let _reserved = Reserved(pool);
                    let _scope = RegionScope::enter(self.world, self.region);
                    work_through();
                });
            }
            work_through();
        });
    }

    /// Hands out `items` in batches. With region threading, fewer than `parallel_from` items
    /// stay on this thread: waking the pool would cost more than it saves.
    pub fn batches<'items, T: Sync>(
        &self,
        items: &'items [T],
        batch: usize,
        parallel_from: usize,
        work: impl Fn(&'items [T]) + Sync,
    ) {
        if !matches!(self.helpers, Helpers::All) && items.len() < parallel_from {
            work(items);
            return;
        }
        self.each(items.len().div_ceil(batch), |index| {
            let start = index * batch;
            work(&items[start..items.len().min(start + batch)]);
        });
    }

    /// The results of `work` for all `items`, in their order. `work` must not fire events.
    pub fn map<T: Sync, R: Send>(
        &self,
        items: &[T],
        batch: usize,
        work: impl Fn(&T) -> R + Sync,
    ) -> Vec<R> {
        if items.len() <= batch {
            return items.iter().map(work).collect();
        }
        let batches = Mutex::new(Vec::with_capacity(items.len().div_ceil(batch)));
        self.spread(items.len().div_ceil(batch), |index| {
            let start = index * batch;
            let results: Vec<_> = items[start..items.len().min(start + batch)]
                .iter()
                .map(&work)
                .collect();
            batches
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((index, results));
        });
        let mut batches = batches.into_inner().unwrap_or_else(PoisonError::into_inner);
        batches.sort_unstable_by_key(|(index, _)| *index);
        batches
            .into_iter()
            .flat_map(|(_, results)| results)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        thread::{self, sleep},
        time::Instant,
    };

    use pumpkin_data::dimension::Dimension;

    use super::*;
    use crate::{
        entity::ai::test_support,
        world::region::{ThreadContext, ThreadOrigin},
    };

    #[test]
    fn a_server_tick_on_the_pool_is_known_as_one() -> Result<(), rayon::ThreadPoolBuildError> {
        let origin = SimulationPool::new(1)?.install(|| ThreadContext::capture().origin());
        // Otherwise a command of a plugin in this tick waits for the next one.
        assert_eq!(origin, ThreadOrigin::ServerTick);
        Ok(())
    }

    #[tokio::test]
    async fn a_region_does_not_wait_for_the_jobs_of_another()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let pool = SimulationPool::new(1)?;
        let regions = [1, 2].map(|id| Arc::new(RegionState::new(id, 0, 0)));
        let jobs = |region: usize| RegionJobs {
            world: &world,
            region: &regions[region],
            helpers: Helpers::Idle(&pool),
            in_order: false,
        };
        let squares = |region: usize| {
            jobs(region).map(&[1, 2, 3, 4, 5], 2, |number| {
                // As in the tick of a player, which can be a job itself.
                jobs(region).map(&[*number, 0], 1, |number| number * number)[0]
            })
        };
        let slow_done = std::sync::atomic::AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                jobs(0).each(4, |_| sleep(Duration::from_millis(500)));
                slow_done.store(true, Ordering::SeqCst);
            });
            let start = Instant::now();
            while pool.idle.load(Ordering::SeqCst) > 0 && start.elapsed() < Duration::from_secs(5) {
                thread::yield_now();
            }
            assert_eq!(squares(1), [1, 4, 9, 16, 25]);
            assert!(!slow_done.load(Ordering::SeqCst));
        });
        assert_eq!(pool.idle.load(Ordering::SeqCst), 1);
        assert_eq!(squares(1), [1, 4, 9, 16, 25]);
        Ok(())
    }
}
