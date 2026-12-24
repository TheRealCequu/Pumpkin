//! Ticks many regions on a fixed set of threads.
//!
//! Every [`TickHandle`] has its own deadline. The queue is ordered by the time a handle became
//! due: a handle that is behind queues up at the current time instead of its missed deadline, so
//! an overloaded region cannot push healthy regions back.
//!
//! One idle worker, the leader, sleeps until the next deadline while the others sleep without a
//! timeout. Whoever takes a tick wakes a new leader, so no due tick waits while a worker is idle.
//!
//! A handle can also have a thread of its own, see [`RegionScheduler::schedule_alone`]. It never
//! enters the queue, but pauses, [`RegionScheduler::running`] and the end of the scheduler
//! include it.

use std::{
    cell::Cell,
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::{Gate, Pause, Tick};

/// How many ticks a handle may be behind before the missed ones are skipped.
pub const MAX_CATCH_UP_TICKS: u32 = 20;
/// How far back [`TickHandle::stats`] can look.
const STATS_WINDOW: Duration = Duration::from_secs(60);
/// Upper bound for the kept samples, reached only when ticks run faster than 20 per second.
const MAX_SAMPLES: usize = 1200;

thread_local! {
    static IS_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// What a [`Tickable`] did when its turn came.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TickOutcome {
    /// Ticked, and wants the next tick on schedule.
    Ticked,
    /// Ticked, but must wait for [`RegionScheduler::wake`] before the next tick.
    Parked,
    /// Could not tick. Waits for [`RegionScheduler::wake`].
    Blocked,
}

pub trait Tickable: Send + Sync + 'static {
    fn tick(&self) -> TickOutcome;
    /// Time between two ticks. Zero runs them back to back.
    fn period(&self) -> Duration;
    /// The tick panicked with this message. The next tick still happens on schedule.
    fn panicked(&self, message: &str);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Parked,
    Queued,
    /// `woken` is set when [`RegionScheduler::wake`] arrives during the tick.
    Running {
        woken: bool,
    },
    Dead,
}

struct HandleState {
    status: Status,
    next: Instant,
    running_since: Option<Instant>,
    samples: VecDeque<(Instant, Duration)>,
    skipped: u64,
}

struct HandleInner {
    id: u64,
    task: Arc<dyn Tickable>,
    /// Ticks on a thread of its own instead of a worker.
    alone: bool,
    /// Locked after the queue, never before it.
    state: Mutex<HandleState>,
}

impl HandleInner {
    fn lock(&self) -> MutexGuard<'_, HandleState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A scheduled task. Clones refer to the same task.
#[derive(Clone)]
pub struct TickHandle(Arc<HandleInner>);

/// How a handle performed over a time window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TickStats {
    pub tps: f64,
    /// Average tick duration.
    pub mspt: f64,
    pub max_mspt: f64,
    /// Share of the window spent ticking, `1.0` is a full thread.
    pub utilisation: f64,
}

impl TickHandle {
    #[must_use]
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// Statistics of the last `window`, at most a minute.
    #[must_use]
    pub fn stats(&self, window: Duration) -> TickStats {
        let now = Instant::now();
        let state = self.0.lock();
        let recent = || {
            state
                .samples
                .iter()
                .rev()
                .take_while(|(start, _)| now.duration_since(*start) <= window)
        };
        let count = recent().count();
        // A young handle is measured from its first tick on.
        let Some((first, _)) = recent().last() else {
            return TickStats::default();
        };
        let busy: Duration = recent().map(|(_, duration)| *duration).sum();
        let max = recent()
            .map(|(_, duration)| *duration)
            .max()
            .unwrap_or_default();
        let period = self.0.task.period();
        let elapsed = (now.duration_since(*first)).max(period).max(busy);
        let target = if period.is_zero() {
            f64::INFINITY
        } else {
            period.as_secs_f64().recip()
        };
        TickStats {
            // The last sample stands for the whole period after it.
            tps: (count as f64 / elapsed.as_secs_f64().max(f64::EPSILON)).min(target),
            mspt: busy.as_secs_f64() * 1000.0 / count as f64,
            max_mspt: max.as_secs_f64() * 1000.0,
            utilisation: (busy.as_secs_f64() / elapsed.as_secs_f64().max(f64::EPSILON)).min(1.0),
        }
    }

    /// Start and duration of every tick since `since`, at most a minute back.
    #[must_use]
    pub fn ticks_since(&self, since: Instant) -> Vec<(Instant, Duration)> {
        let state = self.0.lock();
        let samples = state.samples.iter();
        samples.filter(|(at, _)| *at >= since).copied().collect()
    }

    /// Ticks dropped because the handle was too far behind to catch up.
    #[must_use]
    pub fn skipped_ticks(&self) -> u64 {
        self.0.lock().skipped
    }

    #[must_use]
    pub fn is_dead(&self) -> bool {
        self.0.lock().status == Status::Dead
    }

    /// Whether a tick is in progress. Once this is `false` for a dead handle, it stays so.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.0.lock().running_since.is_some()
    }
}

/// A tick in progress, for watchdogs.
pub struct RunningTick {
    pub id: u64,
    pub running_for: Duration,
    /// Whether it waits in [`Gate::parked`].
    pub is_waiting: bool,
}

struct Due {
    at: Instant,
    /// Breaks ties in queue order.
    sequence: u64,
    handle: Arc<HandleInner>,
}

impl PartialEq for Due {
    fn eq(&self, other: &Self) -> bool {
        self.sequence == other.sequence
    }
}

impl Eq for Due {}

impl PartialOrd for Due {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Due {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.at, self.sequence).cmp(&(other.at, other.sequence))
    }
}

#[derive(Default)]
struct Queue {
    due: BinaryHeap<Reverse<Due>>,
    sequence: u64,
    /// The worker that sleeps until the first deadline.
    leader: Option<usize>,
    running: Vec<Arc<HandleInner>>,
}

impl Queue {
    fn first_due(&self) -> Option<Instant> {
        self.due.peek().map(|Reverse(due)| due.at)
    }
}

struct Shared {
    /// Locked before the gate, never after it.
    queue: Mutex<Queue>,
    /// Set with the queue locked.
    stopped: AtomicBool,
    gate: Arc<Gate>,
    /// Wakes workers.
    work: Condvar,
    /// Wakes the threads that tick only one handle.
    lone_work: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Begins a tick of the handle with this id, or of nothing when the scheduler stops. While the
    /// gate is closed the queue is unlocked, so everything in it may have changed afterwards.
    fn begin_tick<'a>(
        &'a self,
        queue: MutexGuard<'a, Queue>,
        id: u64,
    ) -> (MutexGuard<'a, Queue>, Option<Tick<'a>>) {
        if let Some(tick) = self.gate.try_begin_tick(id) {
            return (queue, Some(tick));
        }
        self.gate.set_first_due(queue.first_due());
        drop(queue);
        let tick = self.gate.begin_tick(id, || self.is_stopped());
        (self.lock(), tick)
    }

    fn push(&self, queue: &mut Queue, handle: Arc<HandleInner>, at: Instant) {
        queue.sequence += 1;
        let due = Due {
            at,
            sequence: queue.sequence,
            handle,
        };
        let is_first = queue
            .due
            .peek()
            .is_none_or(|Reverse(first)| due.at < first.at);
        queue.due.push(Reverse(due));
        if is_first {
            // The leader sleeps for too long now. Whoever wakes up takes over.
            queue.leader = None;
            self.work.notify_one();
        }
    }

    fn run_worker(&self, worker: usize) {
        IS_WORKER.set(true);
        let mut queue = self.lock();
        while !self.is_stopped() {
            let first = queue.due.peek();
            let Some((at, id)) = first.map(|Reverse(due)| (due.at, due.handle.id)) else {
                queue = self.wait(queue);
                continue;
            };
            let now = Instant::now();
            if at > now {
                if queue.leader.is_some() {
                    queue = self.wait(queue);
                } else {
                    queue.leader = Some(worker);
                    queue = self
                        .work
                        .wait_timeout(queue, at - now)
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0;
                    if queue.leader == Some(worker) {
                        queue.leader = None;
                    }
                }
                continue;
            }
            let tick;
            (queue, tick) = self.begin_tick(queue, id);
            let now = Instant::now();
            let is_due = queue
                .due
                .peek()
                .is_some_and(|Reverse(first)| first.at <= now);
            if let Some(tick) = tick
                && is_due
                && let Some(Reverse(due)) = queue.due.pop()
            {
                let next = if self.is_stopped() {
                    None
                } else {
                    queue.first_due()
                };
                tick.came_from_queue(due.handle.id, next);
                queue = self.run(queue, &due.handle, now, tick);
            }
        }
    }

    /// Ticks one handle until it is dead.
    fn run_alone(&self, handle: &Arc<HandleInner>) {
        IS_WORKER.set(true);
        let mut queue = self.lock();
        while !self.is_stopped() {
            let (status, at) = {
                let state = handle.lock();
                (state.status, state.next)
            };
            if status == Status::Dead {
                return;
            }
            if status != Status::Queued {
                queue = self
                    .lone_work
                    .wait(queue)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            }
            let now = Instant::now();
            if at > now {
                queue = self
                    .lone_work
                    .wait_timeout(queue, at - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
                continue;
            }
            let tick;
            (queue, tick) = self.begin_tick(queue, handle.id);
            if let Some(tick) = tick {
                queue = self.run(queue, handle, Instant::now(), tick);
            }
        }
    }

    /// Ticks the handle, with the queue unlocked meanwhile, and schedules its next tick.
    fn run<'a>(
        &'a self,
        mut queue: MutexGuard<'a, Queue>,
        handle: &Arc<HandleInner>,
        now: Instant,
        tick: Tick<'a>,
    ) -> MutexGuard<'a, Queue> {
        if !Self::start(handle, now) {
            return queue;
        }
        queue.running.push(handle.clone());
        if !handle.alone && queue.leader.is_none() && !queue.due.is_empty() {
            self.work.notify_one();
        }
        drop(queue);

        // An unwinding worker would leave its handle running forever.
        let outcome =
            catch_unwind(AssertUnwindSafe(|| handle.task.tick())).unwrap_or_else(|payload| {
                let message = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
                handle.task.panicked(message.unwrap_or("unknown panic"));
                TickOutcome::Ticked
            });
        let duration = now.elapsed();
        let period = handle.task.period();

        queue = self.lock();
        queue.running.retain(|other| !Arc::ptr_eq(other, handle));
        if let Some(at) = Self::finish(handle, outcome, now, duration, period)
            && !handle.alone
        {
            self.push(&mut queue, handle.clone(), at);
        }
        // Whoever waits for this must find the handle at rest.
        drop(tick);
        queue
    }

    fn wait<'a>(&self, queue: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        self.work
            .wait(queue)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `false` when the handle was cancelled while it waited.
    fn start(handle: &HandleInner, now: Instant) -> bool {
        let mut state = handle.lock();
        if state.status != Status::Queued {
            return false;
        }
        state.status = Status::Running { woken: false };
        state.running_since = Some(now);
        true
    }

    /// Records the tick and returns when the handle is due again.
    fn finish(
        handle: &HandleInner,
        outcome: TickOutcome,
        start: Instant,
        duration: Duration,
        period: Duration,
    ) -> Option<Instant> {
        let mut state = handle.lock();
        state.running_since = None;
        let Status::Running { woken } = state.status else {
            return None;
        };
        let now = Instant::now();
        if outcome != TickOutcome::Blocked {
            while state.samples.len() >= MAX_SAMPLES
                || state
                    .samples
                    .front()
                    .is_some_and(|(at, _)| start.duration_since(*at) > STATS_WINDOW)
            {
                state.samples.pop_front();
            }
            state.samples.push_back((start, duration));
            state.next = if period.is_zero() {
                now
            } else {
                let next = state.next + period;
                let behind = now.saturating_duration_since(next);
                if behind > period * MAX_CATCH_UP_TICKS {
                    state.skipped += (behind.as_nanos() / period.as_nanos()) as u64;
                    now
                } else {
                    next
                }
            };
        }
        if outcome != TickOutcome::Ticked && !woken {
            state.status = Status::Parked;
            return None;
        }
        state.status = Status::Queued;
        Some(state.next.max(now))
    }
}

pub struct RegionScheduler {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    thread_count: usize,
    stack_size: usize,
    next_id: AtomicU64,
}

impl RegionScheduler {
    /// Starts `thread_count` workers. Without any, only [`Self::schedule_alone`] ticks something.
    /// Every tick passes through the gate.
    pub fn new(thread_count: usize, stack_size: usize, gate: Arc<Gate>) -> std::io::Result<Self> {
        gate.set_workers(thread_count);
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            stopped: AtomicBool::new(false),
            gate,
            work: Condvar::new(),
            lone_work: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(thread_count);
        for worker in 0..thread_count {
            let shared = shared.clone();
            handles.push(
                std::thread::Builder::new()
                    .name(format!("Region-Ticker-{worker}"))
                    .stack_size(stack_size)
                    .spawn(move || shared.run_worker(worker))?,
            );
        }
        Ok(Self {
            shared,
            threads: Mutex::new(handles),
            thread_count,
            stack_size,
            next_id: AtomicU64::new(1),
        })
    }

    /// The number of workers.
    #[must_use]
    pub const fn thread_count(&self) -> usize {
        self.thread_count
    }

    fn lock_threads(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn new_handle(&self, task: Arc<dyn Tickable>, alone: bool) -> Arc<HandleInner> {
        Arc::new(HandleInner {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            task,
            alone,
            state: Mutex::new(HandleState {
                status: Status::Queued,
                next: Instant::now(),
                running_since: None,
                samples: VecDeque::new(),
                skipped: 0,
            }),
        })
    }

    /// Adds a task whose first tick is due now.
    pub fn schedule(&self, task: Arc<dyn Tickable>) -> TickHandle {
        let handle = self.new_handle(task, false);
        let due = handle.lock().next;
        self.shared
            .push(&mut self.shared.lock(), handle.clone(), due);
        TickHandle(handle)
    }

    /// Adds a task that ticks on a new thread, which nothing else uses. The thread ends when the
    /// handle is cancelled.
    pub fn schedule_alone(
        &self,
        task: Arc<dyn Tickable>,
        thread_name: String,
    ) -> std::io::Result<TickHandle> {
        let handle = self.new_handle(task, true);
        let (shared, ticked) = (self.shared.clone(), handle.clone());
        let thread = std::thread::Builder::new()
            .name(thread_name)
            .stack_size(self.stack_size)
            .spawn(move || shared.run_alone(&ticked))?;
        let mut threads = self.lock_threads();
        threads.retain(|thread| !thread.is_finished());
        threads.push(thread);
        Ok(TickHandle(handle))
    }

    /// Schedules a parked handle again. A handle that is running gets another tick.
    pub fn wake(&self, handle: &TickHandle) {
        let mut queue = self.shared.lock();
        let at = {
            let mut state = handle.0.lock();
            match state.status {
                Status::Parked => {
                    state.status = Status::Queued;
                    let now = Instant::now();
                    // Time spent parked does not have to be caught up.
                    state.next = state.next.max(now);
                    state.next
                }
                Status::Running { .. } => {
                    state.status = Status::Running { woken: true };
                    return;
                }
                Status::Queued | Status::Dead => return,
            }
        };
        if handle.0.alone {
            self.shared.lone_work.notify_all();
        } else {
            self.shared.push(&mut queue, handle.0.clone(), at);
        }
    }

    /// Never ticks the handle again. A tick in progress still finishes.
    pub fn cancel(&self, handle: &TickHandle) {
        handle.0.lock().status = Status::Dead;
        if handle.0.alone {
            // Its thread either sees the new status or already waits.
            drop(self.shared.lock());
            self.shared.lone_work.notify_all();
        }
    }

    /// See [`Gate::pause`].
    #[must_use]
    pub fn pause(&self) -> Option<Pause> {
        self.shared.gate.pause()
    }

    #[must_use]
    pub fn running(&self) -> Vec<RunningTick> {
        let now = Instant::now();
        self.shared
            .lock()
            .running
            .iter()
            .filter_map(|handle| {
                let since = handle.lock().running_since?;
                Some(RunningTick {
                    id: handle.id,
                    running_for: now.saturating_duration_since(since),
                    is_waiting: self.shared.gate.is_waiting(handle.id),
                })
            })
            .collect()
    }

    /// Finishes the running ticks and ends the workers.
    pub fn stop(&self) {
        self.halt();
        if IS_WORKER.get() {
            return;
        }
        let threads = std::mem::take(&mut *self.lock_threads());
        for thread in threads {
            if thread.join().is_err() {
                tracing::error!("A region thread panicked");
            }
        }
    }

    /// Starts no new ticks, without waiting for the running ones.
    pub fn halt(&self) {
        let queue = self.shared.lock();
        self.shared.stopped.store(true, Ordering::Release);
        self.shared.gate.set_first_due(None);
        drop(queue);
        self.shared.gate.wake();
        self.shared.work.notify_all();
        self.shared.lone_work.notify_all();
    }
}

impl Drop for RegionScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    const PERIOD: Duration = Duration::from_millis(10);

    struct Job {
        ticks: AtomicUsize,
        work: Duration,
        outcome: TickOutcome,
        panics: bool,
    }

    impl Job {
        fn new(work: Duration, outcome: TickOutcome) -> Arc<Self> {
            Arc::new(Self {
                ticks: AtomicUsize::new(0),
                work,
                outcome,
                panics: false,
            })
        }

        fn count(&self) -> usize {
            self.ticks.load(Ordering::SeqCst)
        }
    }

    impl Tickable for Job {
        fn tick(&self) -> TickOutcome {
            self.ticks.fetch_add(1, Ordering::SeqCst);
            assert!(!self.panics, "boom");
            std::thread::sleep(self.work);
            self.outcome
        }

        fn period(&self) -> Duration {
            PERIOD
        }

        fn panicked(&self, message: &str) {
            assert_eq!(message, "boom");
        }
    }

    fn scheduler(threads: usize) -> RegionScheduler {
        RegionScheduler::new(threads, 256 * 1024, Arc::default()).unwrap()
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "waited for {what}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn overloaded_handle_does_not_slow_down_the_others() {
        let scheduler = scheduler(2);
        // Two overloaded handles on two threads: the worst case for the healthy ones.
        let slow: Vec<_> = (0..2)
            .map(|_| Job::new(PERIOD * 3 / 2, TickOutcome::Ticked))
            .collect();
        let quick: Vec<_> = (0..8)
            .map(|_| Job::new(Duration::ZERO, TickOutcome::Ticked))
            .collect();
        for job in slow.iter().chain(&quick) {
            scheduler.schedule(job.clone());
        }
        std::thread::sleep(PERIOD * 100);
        for job in &quick {
            assert!(job.count() >= 90, "only {} of 100 ticks", job.count());
        }
    }

    #[test]
    fn idle_workers_take_overdue_ticks_of_a_busy_one() {
        let scheduler = scheduler(3);
        let blocker = Job::new(Duration::from_millis(400), TickOutcome::Parked);
        scheduler.schedule(blocker);
        let jobs: Vec<_> = (0..6)
            .map(|_| Job::new(Duration::from_millis(2), TickOutcome::Ticked))
            .collect();
        for job in &jobs {
            scheduler.schedule(job.clone());
        }
        std::thread::sleep(Duration::from_millis(300));
        for job in &jobs {
            assert!(job.count() >= 25, "only {} of 30 ticks", job.count());
        }
    }

    #[test]
    fn blocked_handle_waits_for_wake() {
        let scheduler = scheduler(1);
        let job = Job::new(Duration::ZERO, TickOutcome::Blocked);
        let handle = scheduler.schedule(job.clone());
        wait_until("the first turn", || job.count() == 1);
        std::thread::sleep(PERIOD * 3);
        assert_eq!(job.count(), 1);
        scheduler.wake(&handle);
        wait_until("the second turn", || job.count() == 2);
    }

    #[test]
    fn wake_during_the_tick_is_not_lost() {
        let scheduler = scheduler(1);
        let job = Job::new(PERIOD * 4, TickOutcome::Blocked);
        let handle = scheduler.schedule(job.clone());
        wait_until("the first turn", || job.count() == 1);
        scheduler.wake(&handle);
        wait_until("the second turn", || job.count() == 2);
    }

    #[test]
    fn pause_waits_for_running_ticks_and_holds_new_ones() {
        let scheduler = scheduler(2);
        let jobs: Vec<_> = (0..4)
            .map(|_| Job::new(Duration::from_millis(3), TickOutcome::Ticked))
            .collect();
        for job in &jobs {
            scheduler.schedule(job.clone());
        }
        wait_until("ticks", || jobs.iter().all(|job| job.count() > 2));
        let pause = scheduler.pause().unwrap();
        assert!(scheduler.running().is_empty());
        let before: Vec<_> = jobs.iter().map(|job| job.count()).collect();
        std::thread::sleep(PERIOD * 5);
        let after: Vec<_> = jobs.iter().map(|job| job.count()).collect();
        assert_eq!(before, after);
        drop(pause);
        wait_until("ticks after the pause", || {
            jobs.iter()
                .zip(&before)
                .all(|(job, count)| job.count() > *count)
        });
    }

    #[test]
    fn panicking_tick_keeps_its_worker_and_schedule() {
        let scheduler = scheduler(1);
        let job = Arc::new(Job {
            ticks: AtomicUsize::new(0),
            work: Duration::ZERO,
            outcome: TickOutcome::Ticked,
            panics: true,
        });
        scheduler.schedule(job.clone());
        wait_until("more ticks", || job.count() > 2);
        assert!(scheduler.pause().is_some());
    }

    #[test]
    fn cancelled_handle_never_ticks_again() {
        let scheduler = scheduler(2);
        let job = Job::new(Duration::ZERO, TickOutcome::Ticked);
        let handle = scheduler.schedule(job.clone());
        wait_until("a tick", || job.count() > 0);
        scheduler.cancel(&handle);
        drop(scheduler.pause());
        let count = job.count();
        scheduler.wake(&handle);
        std::thread::sleep(PERIOD * 3);
        assert_eq!(job.count(), count);
        assert!(handle.is_dead());
    }

    #[test]
    fn a_lone_handle_ticks_while_the_workers_are_busy() {
        let scheduler = scheduler(1);
        scheduler.schedule(Job::new(Duration::from_millis(400), TickOutcome::Parked));
        let lone = Job::new(Duration::from_millis(2), TickOutcome::Ticked);
        scheduler
            .schedule_alone(lone.clone(), "Lone".into())
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(lone.count() > 5, "only {} of 30 ticks", lone.count());
    }

    #[test]
    fn a_lone_handle_obeys_the_scheduler() {
        let scheduler = scheduler(0);
        let job = Job::new(Duration::from_millis(3), TickOutcome::Ticked);
        let handle = scheduler
            .schedule_alone(job.clone(), "Lone".into())
            .unwrap();
        wait_until("ticks", || job.count() > 2);
        let pause = scheduler.pause().unwrap();
        assert!(!handle.is_running());
        let count = job.count();
        std::thread::sleep(PERIOD * 5);
        assert_eq!(job.count(), count);
        drop(pause);
        wait_until("ticks after the pause", || job.count() > count);

        let parked = Job::new(Duration::ZERO, TickOutcome::Parked);
        let parked_handle = scheduler
            .schedule_alone(parked.clone(), "Parked".into())
            .unwrap();
        wait_until("the first turn", || parked.count() == 1);
        std::thread::sleep(PERIOD * 3);
        assert_eq!(parked.count(), 1);
        scheduler.wake(&parked_handle);
        wait_until("the second turn", || parked.count() == 2);

        let threads = || {
            let threads = scheduler.lock_threads();
            threads
                .iter()
                .filter(|thread| !thread.is_finished())
                .count()
        };
        std::thread::sleep(PERIOD);
        scheduler.cancel(&parked_handle);
        wait_until("the end of its thread", || threads() == 1);
        let count = job.count();
        wait_until("the other one to go on", || job.count() > count);
        scheduler.stop();
        assert_eq!(threads(), 0);
    }

    #[test]
    fn stats_show_the_real_rate() {
        let scheduler = scheduler(1);
        let job = Job::new(PERIOD * 2, TickOutcome::Ticked);
        let handle = scheduler.schedule(job);
        std::thread::sleep(PERIOD * 60);
        let stats = handle.stats(Duration::from_secs(5));
        // 20 ms per tick allow at most 50 of the wanted 100 TPS.
        assert!((35.0..=51.0).contains(&stats.tps), "{stats:?}");
        assert!(stats.mspt >= 20.0, "{stats:?}");
        assert!(stats.utilisation > 0.9, "{stats:?}");
    }

    /// Somebody stops all ticks over and over, like a plugin that writes into another region each
    /// tick.
    fn ticks_beside_stops(scheduler: &RegionScheduler, regions: usize, work: Duration) -> usize {
        let gate = &scheduler.shared.gate;
        let regions: Vec<_> = (0..regions)
            .map(|_| Job::new(PERIOD / 10, TickOutcome::Ticked))
            .collect();
        for job in &regions {
            scheduler.schedule(job.clone());
        }
        let start = Instant::now();
        while start.elapsed() < PERIOD * 100 {
            let _stopped = gate.stop_others().unwrap();
            std::thread::sleep(work);
        }
        regions.iter().map(|job| job.count()).min().unwrap()
    }

    #[test]
    fn a_slow_world_and_stops_in_a_row_slow_nobody_down() {
        let scheduler = scheduler(2);
        let slow = Job::new(PERIOD * 20, TickOutcome::Ticked);
        scheduler
            .schedule_alone(slow.clone(), "slow".into())
            .unwrap();
        let least = ticks_beside_stops(&scheduler, 8, PERIOD / 5);
        assert!(least >= 70, "only {least} of 100 ticks");
        assert!(slow.count() >= 3, "{} ticks of the slow one", slow.count());
    }

    #[test]
    fn a_slow_region_and_stops_in_a_row_slow_nobody_down() {
        let scheduler = scheduler(3);
        scheduler.schedule(Job::new(PERIOD * 20, TickOutcome::Ticked));
        let least = ticks_beside_stops(&scheduler, 8, PERIOD / 5);
        assert!(least >= 70, "only {least} of 100 ticks");
    }

    #[test]
    fn stops_are_short_with_more_regions_than_the_threads_can_tick() {
        let scheduler = scheduler(1);
        for _ in 0..200 {
            scheduler.schedule(Job::new(PERIOD / 10, TickOutcome::Ticked));
        }
        std::thread::sleep(PERIOD * 5);
        let start = Instant::now();
        for _ in 0..20 {
            drop(scheduler.shared.gate.stop_others().unwrap());
        }
        assert!(start.elapsed() < PERIOD * 60, "{:?}", start.elapsed());
    }

    #[test]
    fn everybody_has_a_turn_between_two_stops() {
        let least = ticks_beside_stops(&scheduler(2), 40, PERIOD * 3);
        assert!(least >= 8, "only {least} ticks in about 18 breaks");
    }

    /// Neither a long queue nor long ticks that overlap keep a stop waiting.
    #[test]
    fn a_stop_comes_in_time() {
        let scheduler = scheduler(1);
        let overlapping: Vec<_> = [3, 4, 5]
            .map(|work| Job::new(PERIOD * work, TickOutcome::Ticked))
            .into();
        for job in &overlapping {
            scheduler
                .schedule_alone(job.clone(), "long".into())
                .unwrap();
        }
        let gate = scheduler.shared.gate.clone();
        drop(gate.stop_others().unwrap());
        for _ in 0..40 {
            scheduler.schedule(Job::new(PERIOD, TickOutcome::Ticked));
        }
        drop(gate.stop_others().unwrap());
        let start = Instant::now();
        drop(gate.stop_others().unwrap());
        assert!(start.elapsed() < PERIOD * 25, "{:?}", start.elapsed());
    }

    #[test]
    fn stops_in_a_row_let_a_pause_through() {
        let scheduler = scheduler(3);
        for _ in 0..12 {
            scheduler.schedule(Job::new(PERIOD * 2, TickOutcome::Ticked));
        }
        let gate = &scheduler.shared.gate;
        let over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    drop(gate.stop_others().unwrap());
                    std::thread::sleep(PERIOD);
                }
            });
            std::thread::sleep(PERIOD * 10);
            let pause = gate.pause_within(Duration::from_secs(3));
            over.store(true, Ordering::Relaxed);
            assert!(pause.is_ok());
        });
    }

    /// For example a function that a tick in an endless loop keeps from running.
    #[test]
    fn pauses_that_give_up_do_not_hold_up_a_stop() {
        let scheduler = scheduler(1);
        for work in [3, 4, 5] {
            scheduler
                .schedule_alone(Job::new(PERIOD * work, TickOutcome::Ticked), "long".into())
                .unwrap();
        }
        let gate = &scheduler.shared.gate;
        let over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    drop(gate.pause_within(Duration::from_millis(1)));
                    std::thread::sleep(PERIOD);
                }
            });
            std::thread::sleep(PERIOD * 5);
            let start = Instant::now();
            for _ in 0..5 {
                let stop = gate.stop_others();
                over.store(stop.is_err(), Ordering::Relaxed);
                drop(stop.unwrap());
            }
            over.store(true, Ordering::Relaxed);
            assert!(start.elapsed() < PERIOD * 100, "{:?}", start.elapsed());
        });
    }
}
