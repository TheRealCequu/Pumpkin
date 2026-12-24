//! Lets one thread reach into every region while no tick runs.
//!
//! Every region tick and the server tick pass through the gate ([`Gate::begin_tick`]). It can be
//! held in two ways:
//!
//! - [`Gate::stop_others`] waits until every other tick has ended or stands still in
//!   [`Gate::parked`]. It is for a thread that ticks wait for: those ticks can't end before it is
//!   done.
//! - [`Gate::pause`] waits until every other tick has really ended.
//!
//! A tick that waits in `parked` may only go on when nobody has stopped it. A pause does not hold
//! it back, because the pause waits for its end.
//!
//! Whoever wants to close the gate pays for it, not the regions:
//!
//! - While they wait for a long tick, others may still begin and end.
//! - After the gate was open for a moment, every tick that was due then has its turn before the
//!   gate closes again, for [`CATCH_UP_LIMIT`] at most. A pause that waits already allows that once.
//!
//! So ticks go on even when the gate is closed over and over, and one slow world doesn't slow the
//! others down.
//!
//! The gate only knows ticks. Other threads that change a world are not held back.

use std::{
    cell::Cell,
    fmt,
    marker::PhantomData,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread::ThreadId,
    time::{Duration, Instant},
};

/// Stands for the server tick where others have the id of their [`crate::TickHandle`].
pub const SERVER_TICK: u64 = 0;

/// How long [`Gate::stop_others`] waits. A tick that holds up the others for longer is probably
/// waiting for the thread that wants to stop it.
pub const STOP_LIMIT: Duration = Duration::from_secs(10);

/// How long commands of the console and functions wait for the ticks in progress.
pub const PAUSE_LIMIT: Duration = Duration::from_secs(5);

/// How long whoever closes the gate keeps back new ticks for the end of those in progress. Longer
/// ones no longer hold up the others.
const SHORT_WAIT: Duration = Duration::from_millis(5);

/// How long the ticks that were due when the gate opened can keep it from closing again. The rest
/// of them comes first the next time.
const CATCH_UP_LIMIT: Duration = Duration::from_millis(100);

/// And how many times as long as it was closed. With more regions than the threads can tick, some
/// are always due, and those who close the gate for a moment must not wait for them each time.
const CATCH_UP_FACTOR: u32 = 4;

/// Not a number of any tick.
const NO_TICK: u64 = 0;

thread_local! {
    /// The number of the tick that runs on this thread.
    static CURRENT_TICK: Cell<u64> = const { Cell::new(NO_TICK) };
    static SERVES_TICKS: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as one that ticks wait for in [`Gate::parked`]. From now on
/// [`Gate::pause`] stops the others here instead of waiting for their end.
pub fn serve_ticks() {
    SERVES_TICKS.set(true);
}

/// The tick of a thread. See [`current_tick`].
#[derive(Clone, Copy)]
pub struct CurrentTick(u64);

/// The tick that runs on this thread, to go on with it on another one.
#[must_use]
pub fn current_tick() -> CurrentTick {
    CurrentTick(CURRENT_TICK.get())
}

impl CurrentTick {
    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != NO_TICK
    }

    /// Runs a part of the tick on this thread. The thread it came from must wait meanwhile.
    pub fn run<R>(self, work: impl FnOnce() -> R) -> R {
        let _outer = Outer(CURRENT_TICK.replace(self.0));
        work()
    }
}

/// Gives the thread its former tick back.
struct Outer(u64);

impl Drop for Outer {
    fn drop(&mut self) {
        CURRENT_TICK.set(self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits for its beginning.
    Waiting,
    Running,
    /// Stands still, and can be stopped there.
    Parked,
    /// Done with waiting, but somebody has stopped it.
    Resuming,
}

struct Entry {
    number: u64,
    /// [`SERVER_TICK`] or the id of a tick handle.
    owner: u64,
    phase: Phase,
    began: Instant,
    /// It occupies one of the threads that the ticks in the queue wait for.
    on_worker: bool,
    /// A pause gave up waiting for it, so the next one doesn't wait again.
    hangs: bool,
    /// It waits for a pause of its own, so no pause waits for it.
    pauses: bool,
}

struct State {
    ticks: Vec<Entry>,
    /// Pauses, also those that still wait for the end of a tick.
    pauses: usize,
    /// Who has stopped the others or waits for that, and how many times.
    holder: Option<(ThreadId, usize)>,
    /// How many of the pauses and the holder are done with waiting.
    held: usize,
    /// Since when one of them waits.
    asked: Instant,
    opened: Instant,
    /// How long the ticks may catch up from then on.
    catch_up: Duration,
    /// Since when the first tick in the queue of the scheduler is due, or when it will be.
    first_due: Option<Instant>,
    /// The threads for the ticks in that queue.
    workers: usize,
    /// Threads that sleep until something changes.
    sleepers: usize,
    closed_since: Option<Instant>,
    closed_before: Duration,
}

impl Default for State {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            ticks: Vec::new(),
            pauses: 0,
            holder: None,
            held: 0,
            asked: now,
            opened: now,
            catch_up: Duration::ZERO,
            first_due: None,
            workers: 0,
            sleepers: 0,
            closed_since: None,
            closed_before: Duration::ZERO,
        }
    }
}

impl State {
    fn phase(&mut self, number: u64) -> Option<&mut Phase> {
        let entry = self.ticks.iter_mut().find(|tick| tick.number == number);
        entry.map(|tick| &mut tick.phase)
    }

    fn set_pauses(&mut self, number: u64, pauses: bool) {
        if let Some(tick) = self.ticks.iter_mut().find(|tick| tick.number == number) {
            tick.pauses = pauses;
        }
    }

    /// The pauses and the stop, also those that still wait.
    fn closers(&self) -> usize {
        self.pauses + usize::from(self.holder.is_some())
    }

    /// Whether ticks may not begin now.
    fn is_closed(&self, now: Instant) -> bool {
        self.closers() > 0
            && (self.held > 0 || !(self.waits_for_long(now) || self.is_catching_up(now)))
    }

    /// Whether a tick from before somebody asked to close the gate is still not over.
    fn waits_for_long(&self, now: Instant) -> bool {
        now.duration_since(self.asked) >= SHORT_WAIT
            && self.ticks.iter().any(|tick| {
                let is_busy = match tick.phase {
                    Phase::Waiting => false,
                    Phase::Running => true,
                    // Only a pause waits for its end.
                    Phase::Parked | Phase::Resuming => self.holder.is_none() && !tick.pauses,
                };
                is_busy && tick.began <= self.asked
            })
    }

    /// Whether there are still ticks that were due when the gate opened, and a thread for them.
    fn is_catching_up(&self, now: Instant) -> bool {
        self.first_due.is_some_and(|due| due <= self.opened)
            && now.duration_since(self.opened) < self.catch_up
            && self.workers_in(|phase| matches!(phase, Phase::Parked | Phase::Resuming))
                < self.workers
    }

    fn workers_in(&self, phase: impl Fn(Phase) -> bool) -> usize {
        let ticks = self.ticks.iter();
        ticks.filter(|it| it.on_worker && phase(it.phase)).count()
    }

    /// Call it when somebody begins to wait until they have the gate for themselves.
    fn ask(&mut self, now: Instant) {
        if self.closers() == self.held + 1 {
            self.asked = now;
        }
    }

    /// Call it when a pause or a stop is over.
    fn open(&mut self, now: Instant) {
        // Only once for somebody who already waits, or they would wait without end.
        if self.held == 0 && (self.closers() == 0 || self.opened < self.asked) {
            self.opened = now;
            let closed = self.closed_since.map(|since| now.duration_since(since));
            self.catch_up = CATCH_UP_LIMIT.min(closed.unwrap_or_default() * CATCH_UP_FACTOR);
        }
    }

    /// Call it when ticks begin. Whoever waits until they caught up gets in line behind them, so
    /// that a long one among them doesn't hold up the others either.
    fn begin(&mut self, now: Instant) {
        if self.pauses == 0 && self.held == 0 && self.is_catching_up(now) {
            self.asked = now;
        }
    }

    /// When the gate closes or opens without any change of a tick.
    fn next_change(&self, now: Instant) -> Option<Instant> {
        [self.asked + SHORT_WAIT, self.opened + self.catch_up]
            .into_iter()
            .filter(|at| *at > now)
            .min()
    }

    /// Lets those through that may go on now. Returns whether there were any.
    fn let_through(&mut self, now: Instant) -> bool {
        self.begin(now);
        let is_closed = self.is_closed(now);
        if is_closed {
            self.closed_since.get_or_insert(now);
        } else if let Some(since) = self.closed_since.take() {
            self.closed_before += now.duration_since(since);
        }
        let may_resume = !is_closed || self.holder.is_none();
        let mut any = false;
        for tick in &mut self.ticks {
            match tick.phase {
                Phase::Waiting if !is_closed => tick.began = now,
                Phase::Resuming if may_resume => {}
                _ => continue,
            }
            tick.phase = Phase::Running;
            any = true;
        }
        any
    }
}

#[derive(Default)]
pub struct Gate {
    state: Mutex<State>,
    changed: Condvar,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sleep<'a>(&self, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        state.sleepers += 1;
        state = self
            .changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
        state.sleepers -= 1;
        state
    }

    /// Sleeps until something changes after the caller `checked` it. `false` when the time was over
    /// before.
    fn sleep_until<'a>(
        &self,
        mut state: MutexGuard<'a, State>,
        end: Option<Instant>,
        checked: Instant,
    ) -> (MutexGuard<'a, State>, bool) {
        let now = Instant::now();
        if end.is_some_and(|end| end <= now) {
            return (state, false);
        }
        let Some(until) = end.into_iter().chain(state.next_change(checked)).min() else {
            return (self.sleep(state), true);
        };
        state.sleepers += 1;
        state = self
            .changed
            .wait_timeout(state, until.saturating_duration_since(now))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        state.sleepers -= 1;
        (state, true)
    }

    /// Whether nothing is left that is `busy`, for somebody who waits for that.
    fn is_free(&self, state: &mut State, now: Instant, busy: impl Fn(&Entry) -> bool) -> bool {
        self.let_through(state, now);
        state.is_closed(now) && !state.ticks.iter().any(busy)
    }

    fn let_through(&self, state: &mut State, now: Instant) {
        if state.let_through(now) {
            self.notify(state);
        }
    }

    fn notify(&self, state: &State) {
        if state.sleepers > 0 {
            self.changed.notify_all();
        }
    }

    fn register(&self, state: &mut State, owner: u64, phase: Phase) -> Tick<'_> {
        // Unique among all gates, so a thread never finds its tick in the wrong one.
        static NUMBER: AtomicU64 = AtomicU64::new(NO_TICK + 1);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        state.ticks.push(Entry {
            number,
            owner,
            phase,
            began: Instant::now(),
            on_worker: false,
            hangs: false,
            pauses: false,
        });
        Tick {
            gate: self,
            number,
            _outer: Outer(CURRENT_TICK.replace(number)),
            not_send: PhantomData,
        }
    }

    /// Begins a tick on this thread unless the gate is closed.
    #[must_use]
    pub fn try_begin_tick(&self, owner: u64) -> Option<Tick<'_>> {
        let mut state = self.lock();
        let is_open = state.closers() == 0 || !state.is_closed(Instant::now());
        is_open.then(|| {
            let tick = self.register(&mut state, owner, Phase::Running);
            state.begin(Instant::now());
            tick
        })
    }

    /// Begins a tick on this thread as soon as the gate is open. `None` when `give_up` became
    /// true meanwhile. It is asked again after each [`Self::wake`], with the gate locked.
    #[must_use]
    pub fn begin_tick(&self, owner: u64, give_up: impl Fn() -> bool) -> Option<Tick<'_>> {
        let mut state = self.lock();
        let tick = self.register(&mut state, owner, Phase::Waiting);
        self.let_through(&mut state, Instant::now());
        while state.phase(tick.number) == Some(&mut Phase::Waiting) {
            if give_up() {
                // The end of `tick` needs the lock.
                drop(state);
                return None;
            }
            state = self.sleep(state);
        }
        drop(state);
        Some(tick)
    }

    /// Whether the tick of `owner` stands still or waits until it may go on.
    pub(crate) fn is_waiting(&self, owner: u64) -> bool {
        let state = self.lock();
        let mut ticks = state.ticks.iter();
        ticks.any(|tick| tick.owner == owner && tick.phase != Phase::Running)
    }

    /// How long the gate has been closed in total, so that no tick could begin.
    #[must_use]
    pub fn closed_time(&self) -> Duration {
        let state = self.lock();
        let now = state.closed_since.map(|since| since.elapsed());
        state.closed_before + now.unwrap_or_default()
    }

    pub(crate) fn set_workers(&self, workers: usize) {
        self.lock().workers = workers;
    }

    /// Tells since when the first tick in the queue is due. The gate stays open for those that
    /// were due when it opened.
    pub(crate) fn set_first_due(&self, due: Option<Instant>) {
        self.lock().first_due = due;
    }

    /// Lets the waiting ticks ask again whether to give up.
    pub fn wake(&self) {
        drop(self.lock());
        self.changed.notify_all();
    }

    /// Runs `wait` while the tick of this thread counts as standing still. Others can change its
    /// region meanwhile. Without a tick, or inside another call, this only runs `wait`.
    ///
    /// A lock that `wait` returns stays taken while others have stopped this tick, so they must
    /// not need it.
    pub fn parked<R>(&self, wait: impl FnOnce() -> R) -> R {
        let number = CURRENT_TICK.get();
        let parks = number != NO_TICK && self.park(&mut self.lock(), number);
        let _parked = parks.then(|| Parked { gate: self, number });
        wait()
    }

    fn park(&self, state: &mut State, number: u64) -> bool {
        let Some(phase) = state.phase(number) else {
            return false;
        };
        if *phase != Phase::Running {
            return false;
        }
        *phase = Phase::Parked;
        self.notify(state);
        true
    }

    /// Waits until every other tick has ended or stands still, and holds them back from then on
    /// until the guard is dropped. Fails when that takes longer than [`STOP_LIMIT`]. A thread with a tick of
    /// its own then still waits until it may go on.
    ///
    /// The caller must not hold a lock that a tick can wait for.
    pub fn stop_others(self: &Arc<Self>) -> Result<Stopped, StopError> {
        self.stop_others_within(STOP_LIMIT)
    }

    fn stop_others_within(self: &Arc<Self>, limit: Duration) -> Result<Stopped, StopError> {
        let me = std::thread::current().id();
        let end = Some(Instant::now() + limit);
        let mut state = self.lock();
        if let Some((_, depth)) = state.holder.as_mut().filter(|(thread, _)| *thread == me) {
            *depth += 1;
            return Ok(Stopped::new(self));
        }
        // Somebody else may stop the tick of this thread while it waits.
        let number = CURRENT_TICK.get();
        let parks = self.park(&mut state, number);
        let parked = parks.then(|| Parked { gate: self, number });
        while state.holder.is_some() {
            let in_time;
            (state, in_time) = self.sleep_until(state, end, Instant::now());
            if !in_time {
                drop(state);
                return Err(StopError::Taken);
            }
        }
        state.holder = Some((me, 1));
        state.ask(Instant::now());
        let busy = |tick: &Entry| tick.phase == Phase::Running && tick.number != number;
        loop {
            let now = Instant::now();
            if self.is_free(&mut state, now, busy) {
                break;
            }
            let in_time;
            (state, in_time) = self.sleep_until(state, end, now);
            if !in_time {
                let running = state.ticks.iter().filter(|tick| busy(tick));
                let running = running.map(|tick| tick.owner).collect();
                state.holder = None;
                self.reopen(state, false);
                return Err(StopError::StillRunning(running));
            }
        }
        state.held += 1;
        drop(state);
        let stopped = Stopped::new(self);
        // It goes on, because this thread holds the gate now.
        drop(parked);
        Ok(stopped)
    }

    /// After a pause or a stop is over, or was given up.
    fn reopen(&self, mut state: MutexGuard<'_, State>, opens: bool) {
        let now = Instant::now();
        if opens {
            state.open(now);
        }
        state.let_through(now);
        self.notify(&state);
    }

    /// Waits until every other tick has ended and holds back new ones from then on until the guard is dropped.
    /// `None` in the tick of a region, which could wait for another one that does the same.
    ///
    /// Where ticks wait for this thread ([`serve_ticks`]), it stops them instead, and `None`
    /// means that this failed.
    #[must_use]
    pub fn pause(self: &Arc<Self>) -> Option<Pause> {
        match self.pause_until(None) {
            Ok(pause) => Some(pause),
            Err(StopError::InRegion) => None,
            Err(err) => {
                tracing::error!("Can't pause: {err}");
                None
            }
        }
    }

    /// Like [`Self::pause`], but gives up after `limit`. While the tick that it waited for in vain
    /// still runs, the next call gives up at once, but not where [`Self::pause`] stops the others.
    pub fn pause_within(self: &Arc<Self>, limit: Duration) -> Result<Pause, StopError> {
        self.pause_until(Some(limit))
    }

    fn pause_until(self: &Arc<Self>, limit: Option<Duration>) -> Result<Pause, StopError> {
        let mut state = self.lock();
        let number = CURRENT_TICK.get();
        let me = std::thread::current().id();
        if SERVES_TICKS.get() || state.holder.is_some_and(|(thread, _)| thread == me) {
            drop(state);
            let stopped = self.stop_others_within(limit.unwrap_or(STOP_LIMIT))?;
            return Ok(Pause(Held::Stopped(stopped)));
        }
        let is_region = |tick: &Entry| tick.number == number && tick.owner != SERVER_TICK;
        if state.ticks.iter().any(is_region) {
            return Err(StopError::InRegion);
        }
        let end = limit.map(|limit| Instant::now() + limit);
        state.pauses += 1;
        let since = Instant::now();
        state.ask(since);
        // The ticks that this waits for can wait for somebody who stops the others.
        let parks = self.park(&mut state, number);
        state.set_pauses(number, true);
        loop {
            let busy = |tick: &Entry| tick.number != number && tick.phase != Phase::Waiting;
            let now = Instant::now();
            if self.is_free(&mut state, now, busy) && state.holder.is_none() {
                break;
            }
            let mut in_time = !state.ticks.iter().any(|tick| tick.hangs && busy(tick));
            if in_time {
                (state, in_time) = self.sleep_until(state, end, now);
                // Whoever stopped the others keeps their ticks from ending.
                if !in_time && state.holder.is_none() {
                    for tick in state
                        .ticks
                        .iter_mut()
                        .filter(|tick| busy(tick) && tick.began <= since)
                    {
                        tick.hangs = true;
                    }
                }
            }
            if !in_time {
                // A tick that began a moment ago is not to blame.
                let late: Vec<_> = state
                    .ticks
                    .iter()
                    .filter(|tick| tick.hangs && busy(tick))
                    .map(|tick| tick.owner)
                    .collect();
                state.set_pauses(number, false);
                state.pauses -= 1;
                self.reopen(state, false);
                // Waits until this tick may go on.
                drop(parks.then(|| Parked { gate: self, number }));
                return Err(if late.is_empty() {
                    StopError::Taken
                } else {
                    StopError::StillRunning(late)
                });
            }
        }
        state.held += 1;
        state.set_pauses(number, false);
        if let Some(phase) = state.phase(number) {
            *phase = Phase::Running;
        }
        drop(state);
        Ok(Pause(Held::Paused(self.clone())))
    }
}

/// A tick in progress, or one that waits for the gate.
#[must_use]
pub struct Tick<'a> {
    gate: &'a Gate,
    number: u64,
    _outer: Outer,
    /// The thread knows its tick.
    not_send: PhantomData<*const ()>,
}

impl Tick<'_> {
    /// Tells that a worker took this tick of `owner` out of the queue, and since when the next one
    /// there is due.
    pub(crate) fn came_from_queue(&self, owner: u64, next_due: Option<Instant>) {
        let mut state = self.gate.lock();
        state.first_due = next_due;
        if let Some(tick) = state.ticks.iter_mut().find(|it| it.number == self.number) {
            tick.owner = owner;
            tick.on_worker = true;
        }
    }
}

impl Drop for Tick<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        if let Some(at) = state.ticks.iter().position(|it| it.number == self.number) {
            state.ticks.swap_remove(at);
        }
        self.gate.notify(&state);
    }
}

/// Lets the tick of this thread go on when it is dropped.
struct Parked<'a> {
    gate: &'a Gate,
    number: u64,
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        let me = std::thread::current().id();
        if let Some(phase) = state.phase(self.number) {
            *phase = Phase::Resuming;
        }
        if state.holder.is_some_and(|(thread, _)| thread == me) {
            if let Some(phase) = state.phase(self.number) {
                *phase = Phase::Running;
            }
        } else {
            self.gate.let_through(&mut state, Instant::now());
        }
        while state.phase(self.number) == Some(&mut Phase::Resuming) {
            state = self.gate.sleep(state);
        }
    }
}

/// No other tick runs as long as this exists.
#[must_use]
pub struct Stopped {
    gate: Arc<Gate>,
    /// The gate knows the thread that closed it.
    not_send: PhantomData<*const ()>,
}

impl Stopped {
    fn new(gate: &Arc<Gate>) -> Self {
        Self {
            gate: gate.clone(),
            not_send: PhantomData,
        }
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        if let Some((_, depth)) = &mut state.holder {
            *depth -= 1;
            if *depth > 0 {
                return;
            }
        }
        state.holder = None;
        state.held -= 1;
        self.gate.reopen(state, true);
    }
}

enum Held {
    Paused(Arc<Gate>),
    Stopped(#[expect(dead_code, reason = "opens the gate when it is dropped")] Stopped),
}

/// Holds back new ticks until dropped.
#[must_use]
pub struct Pause(Held);

impl Drop for Pause {
    fn drop(&mut self) {
        if let Held::Paused(gate) = &self.0 {
            let mut state = gate.lock();
            state.pauses -= 1;
            state.held -= 1;
            gate.reopen(state, true);
        }
    }
}

/// Why the others could not be stopped in time.
#[derive(Debug, PartialEq, Eq)]
pub enum StopError {
    /// The tick of a region can't wait for the others.
    InRegion,
    /// Another thread has stopped them and goes on with its work.
    Taken,
    /// These ticks neither ended nor stood still. See [`SERVER_TICK`].
    StillRunning(Vec<u64>),
}

impl fmt::Display for StopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InRegion => f.write_str("the tick of a region can't pause the others"),
            Self::Taken => f.write_str("another thread keeps the ticks stopped"),
            Self::StillRunning(ticks) => write!(f, "{} ticks don't end", ticks.len()),
        }
    }
}

impl std::error::Error for StopError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RegionScheduler, TickOutcome, Tickable};
    use rand::{RngExt, SeedableRng, rngs::StdRng};
    use std::{
        sync::{
            atomic::{AtomicBool, AtomicUsize},
            mpsc::{Sender, channel},
        },
        thread::{scope, sleep},
    };

    const SHORT: Duration = Duration::from_millis(30);

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "waited for {what}"
            );
            sleep(Duration::from_millis(1));
        }
    }

    fn begin(gate: &Gate, owner: u64) -> Tick<'_> {
        gate.begin_tick(owner, || false).unwrap()
    }

    fn phases(gate: &Gate) -> Vec<Phase> {
        gate.lock().ticks.iter().map(|tick| tick.phase).collect()
    }

    type Job = (Box<dyn FnOnce() + Send>, Sender<()>);

    /// A thread that ticks wait for, like the main thread of the Java plugins.
    struct Main(Sender<Job>);

    impl Main {
        fn new() -> Self {
            let (sender, jobs) = channel::<Job>();
            std::thread::spawn(move || {
                serve_ticks();
                for (job, done) in jobs {
                    job();
                    let _ = done.send(());
                }
            });
            Self(sender)
        }

        fn run(&self, gate: &Gate, job: impl FnOnce() + Send + 'static) {
            let (done, wait) = channel();
            self.0.send((Box::new(job), done)).unwrap();
            gate.parked(|| wait.recv().unwrap());
        }
    }

    #[test]
    fn a_tick_can_pause_the_others_while_a_long_one_runs() {
        let gate = Arc::new(Gate::default());
        scope(|scope| {
            let long = begin(&gate, 1);
            scope.spawn(|| {
                let _tick = begin(&gate, SERVER_TICK);
                drop(gate.pause_within(Duration::from_secs(5)).unwrap());
            });
            sleep(SHORT);
            drop(long);
        });
    }

    #[test]
    fn a_tick_that_never_parks_is_named_and_the_gate_opens_again() {
        let gate = Arc::new(Gate::default());
        let (end, wait) = channel::<()>();
        scope(|scope| {
            let of_tick = &gate;
            let stuck = scope.spawn(move || {
                let _tick = begin(of_tick, 7);
                let _ = wait.recv();
            });
            wait_until("the tick", || !phases(&gate).is_empty());
            let start = Instant::now();
            let error = gate.stop_others_within(SHORT).err();
            assert_eq!(error, Some(StopError::StillRunning(vec![7])));
            assert!(start.elapsed() < Duration::from_secs(5));
            assert!(gate.try_begin_tick(8).is_some(), "the gate stays closed");
            drop(end);
            stuck.join().unwrap();
            assert!(gate.stop_others_within(SHORT).is_ok());
        });
    }

    /// A parked tick stays where it is until the last of several nested stops is over.
    #[test]
    fn nested_stops_end_with_the_outer_one() {
        let gate = Arc::new(Gate::default());
        let went_on = AtomicBool::new(false);
        let (end, wait) = channel::<()>();
        scope(|scope| {
            let (gate_of_tick, went_on) = (&gate, &went_on);
            scope.spawn(move || {
                let _tick = begin(gate_of_tick, 1);
                gate_of_tick.parked(|| wait.recv().unwrap());
                went_on.store(true, Ordering::SeqCst);
            });
            wait_until("a parked tick", || phases(&gate) == [Phase::Parked]);
            let outer = gate.stop_others().unwrap();
            let inner = gate.stop_others().unwrap();
            // What the server does in its tick, called by a plugin.
            drop(gate.pause().unwrap());
            drop(inner);
            end.send(()).unwrap();
            wait_until("the end of its wait", || phases(&gate) == [Phase::Resuming]);
            assert!(gate.try_begin_tick(2).is_none());
            sleep(SHORT);
            assert!(!went_on.load(Ordering::SeqCst));
            drop(outer);
            wait_until("the tick", || went_on.load(Ordering::SeqCst));
        });
        assert!(gate.try_begin_tick(2).is_some());
    }

    /// The server tick pauses while a region tick waits for a plugin that stops the others. Each
    /// of the three needs one of the others to go on.
    #[test]
    fn a_pause_lets_a_stop_through() {
        let gate = Arc::new(Gate::default());
        let main = Main::new();
        scope(|scope| {
            scope.spawn(|| {
                let _tick = begin(&gate, 1);
                let of_job = gate.clone();
                main.run(&gate, move || {
                    wait_until("the pause", || of_job.lock().pauses > 0);
                    drop(of_job.stop_others().unwrap());
                });
                let _ = main.0.send((Box::new(|| {}), channel().0));
            });
            wait_until("the region", || !phases(&gate).is_empty());
            let _tick = begin(&gate, SERVER_TICK);
            let pause = gate.pause().unwrap();
            assert_eq!(phases(&gate), [Phase::Running], "a tick has not ended");
            // A function of a datapack can fire an event too.
            let of_job = gate.clone();
            let paused = Arc::new(AtomicBool::new(false));
            let seen = paused.clone();
            main.run(&gate, move || {
                seen.store(of_job.pause().is_some(), Ordering::SeqCst);
            });
            assert!(paused.load(Ordering::SeqCst));
            drop(pause);
        });
    }

    #[test]
    fn a_pause_gives_up_on_a_tick_that_hangs() {
        let gate = Arc::new(Gate::default());
        scope(|scope| {
            let of_ticks = &gate;
            // Ends when the sender is dropped, also by an assertion that fails.
            let run = |owner| {
                let (end, wait) = channel::<()>();
                let ticks = phases(of_ticks).len();
                scope.spawn(move || {
                    let _tick = begin(of_ticks, owner);
                    let _ = wait.recv();
                });
                wait_until("a tick", || phases(of_ticks).len() > ticks);
                end
            };
            let hanging = run(1);
            let server_tick = begin(&gate, SERVER_TICK);
            let late = StopError::StillRunning(vec![1]);
            assert_eq!(gate.pause_within(SHORT).err(), Some(late));
            assert_eq!(phases(&gate), [Phase::Running; 2]);
            // Others go on, and nobody waits for the same tick again.
            let healthy = run(2);
            let start = Instant::now();
            let late = StopError::StillRunning(vec![1]);
            assert_eq!(gate.pause_within(STOP_LIMIT).err(), Some(late));
            assert!(start.elapsed() < STOP_LIMIT / 2);
            drop(hanging);
            wait_until("its end", || phases(&gate).len() == 2);
            assert!(!gate.lock().ticks.iter().any(|tick| tick.hangs));
            drop(healthy);
            assert!(gate.pause_within(STOP_LIMIT).is_ok());
            drop(server_tick);
        });
    }

    /// The server tick can run on a thread of the simulation pool.
    #[test]
    fn a_tick_pauses_from_another_thread() {
        let gate = Arc::new(Gate::default());
        let _tick = begin(&gate, SERVER_TICK);
        let tick = current_tick();
        let (sender, paused) = channel();
        let of_pool = gate.clone();
        std::thread::spawn(move || {
            tick.run(|| sender.send(of_pool.pause().is_some()).unwrap());
        });
        assert_eq!(paused.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    /// Whoever closes the gate again at once must not keep the others out for ever.
    #[test]
    fn waiting_ticks_pass_between_two_stops() {
        let gate = Arc::new(Gate::default());
        let ticks = AtomicUsize::new(0);
        let stop = gate.stop_others().unwrap();
        scope(|scope| {
            scope.spawn(|| {
                for _ in 0..20 {
                    let _tick = begin(&gate, 1);
                    gate.parked(|| {});
                    ticks.fetch_add(1, Ordering::SeqCst);
                }
            });
            wait_until("a waiting tick", || phases(&gate) == [Phase::Waiting]);
            let mut stop = Some(stop);
            let mut stops = 0;
            while ticks.load(Ordering::SeqCst) < 20 {
                drop(stop.take());
                stop = Some(gate.stop_others().unwrap());
                stops += 1;
                assert!(stops < 10_000, "only {ticks:?} ticks");
                // Long enough for the tick to come back to the closed gate.
                sleep(Duration::from_micros(200));
            }
        });
        assert!(phases(&gate).is_empty());
    }

    /// Ticks, plugins and pauses at random. While someone has stopped the others, nobody else may
    /// run, and all of them have to finish.
    #[test]
    fn many_threads_stop_each_other() {
        /// Whoever works on the world right now, one bit each.
        static BUSY: AtomicU64 = AtomicU64::new(0);
        static ALONE: AtomicBool = AtomicBool::new(false);
        fn work(bit: u64) {
            BUSY.fetch_or(bit, Ordering::SeqCst);
            assert!(!ALONE.load(Ordering::SeqCst), "{bit} runs beside a stop");
            std::thread::yield_now();
            BUSY.fetch_and(!bit, Ordering::SeqCst);
        }
        fn alone(gate: &Arc<Gate>, nested: bool) {
            let _stop = gate.stop_others().unwrap();
            assert!(!ALONE.swap(true, Ordering::SeqCst), "two stops at once");
            let _inner = nested.then(|| gate.stop_others().unwrap());
            for _ in 0..3 {
                assert_eq!(BUSY.load(Ordering::SeqCst), 0);
                std::thread::yield_now();
            }
            ALONE.store(false, Ordering::SeqCst);
        }
        let gate = Arc::new(Gate::default());
        let main = Main::new();
        let stops = AtomicUsize::new(0);
        scope(|scope| {
            for thread in 0..8 {
                let (gate, main, stops) = (&gate, &main, &stops);
                scope.spawn(move || {
                    let mut random = StdRng::seed_from_u64(thread);
                    // One thread is the server tick, one has no tick, like a login.
                    for _ in 0..1500 {
                        let _tick = (thread != 7).then(|| begin(gate, thread));
                        for _ in 0..random.random_range(0..4) {
                            if thread != 7 {
                                work(1 << thread);
                            }
                            let nested = random.random();
                            match random.random_range(0..8) {
                                0 => alone(gate, nested),
                                1 | 2 => {
                                    let of_job = gate.clone();
                                    main.run(gate, move || alone(&of_job, nested));
                                }
                                3 => main.run(gate, || {}),
                                4 if thread == SERVER_TICK => {
                                    let _pause = gate.pause().unwrap();
                                    assert_eq!(BUSY.load(Ordering::SeqCst), 0);
                                }
                                _ => continue,
                            }
                            stops.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                });
            }
        });
        assert!(stops.load(Ordering::SeqCst) > 1000);
        let state = gate.lock();
        assert!(state.ticks.is_empty() && state.pauses == 0 && state.holder.is_none());
    }

    struct Counter(AtomicUsize);

    impl Tickable for Counter {
        fn tick(&self) -> TickOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            TickOutcome::Ticked
        }

        fn period(&self) -> Duration {
            Duration::from_millis(1)
        }

        fn panicked(&self, message: &str) {
            panic!("{message}");
        }
    }

    /// Regions are born and die while a plugin has stopped the ticks, and the server can stop
    /// without waiting for that plugin.
    #[test]
    fn a_stopped_scheduler_takes_new_handles_and_ends() {
        let gate = Arc::new(Gate::default());
        let scheduler = RegionScheduler::new(2, 256 * 1024, gate.clone()).unwrap();
        let jobs: Vec<_> = (0..4)
            .map(|_| Arc::new(Counter(AtomicUsize::new(0))))
            .collect();
        let count = |job: usize| jobs[job].0.load(Ordering::SeqCst);
        let old = scheduler.schedule(jobs[0].clone());
        scheduler
            .schedule_alone(jobs[1].clone(), "Lone".into())
            .unwrap();
        wait_until("ticks", || count(0) > 2 && count(1) > 2);
        let stop = gate.stop_others().unwrap();
        let before = [count(0), count(1)];
        scheduler.schedule(jobs[2].clone());
        scheduler
            .schedule_alone(jobs[3].clone(), "Late".into())
            .unwrap();
        sleep(SHORT);
        assert_eq!(
            [count(0), count(1), count(2), count(3)],
            [before[0], before[1], 0, 0]
        );
        // Whoever unloads a world waits for this.
        scheduler.cancel(&old);
        assert!(!old.is_running());
        drop(stop);
        wait_until("the new ones", || count(2) > 2 && count(3) > 2);
        assert_eq!(count(0), before[0]);

        let _stop = gate.stop_others().unwrap();
        let (ended, end) = channel();
        std::thread::spawn(move || {
            scheduler.stop();
            ended.send(()).unwrap();
        });
        assert_eq!(end.recv_timeout(Duration::from_secs(5)), Ok(()));
    }

    /// The ticks on the only worker wait for the thread that wants to stop them, so the due ones
    /// behind them can't have their turn before.
    #[test]
    fn a_stop_does_not_wait_for_ticks_without_a_thread() {
        struct Waits(Arc<Gate>, Sender<Sender<()>>);
        impl Tickable for Waits {
            fn tick(&self) -> TickOutcome {
                let (done, wait) = channel();
                self.1.send(done).unwrap();
                let _ = self.0.parked(|| wait.recv());
                TickOutcome::Ticked
            }
            fn period(&self) -> Duration {
                Duration::ZERO
            }
            fn panicked(&self, message: &str) {
                panic!("{message}");
            }
        }
        let gate = Arc::new(Gate::default());
        let (sender, jobs) = channel();
        let stop = gate.stop_others().unwrap();
        let scheduler = RegionScheduler::new(1, 256 * 1024, gate.clone()).unwrap();
        for _ in 0..3 {
            scheduler.schedule(Arc::new(Waits(gate.clone(), sender.clone())));
        }
        wait_until("a waiting tick", || phases(&gate) == [Phase::Waiting]);
        drop(stop);
        let start = Instant::now();
        let job = jobs.recv().unwrap();
        drop(gate.stop_others().unwrap());
        assert!(
            start.elapsed() < CATCH_UP_LIMIT / 2,
            "{:?}",
            start.elapsed()
        );
        drop((job, jobs));
    }
}
