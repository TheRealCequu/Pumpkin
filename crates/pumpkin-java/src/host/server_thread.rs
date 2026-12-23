//! The Java main thread. All Bukkit code that is not asynchronous runs on it, one job after
//! another, while the caller waits and lends the job what it is doing.

use std::{
    cell::Cell,
    collections::VecDeque,
    hint, mem,
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use jni::Env;
use pumpkin_core::world::{ThreadContext, ThreadOrigin};
use pumpkin_region::gate::{self, CurrentTick};
use tracing::error;

use super::{JobError, access, lock, wait_for_java, with_env};

/// How long a waiting thread looks for the result before it sleeps. Most jobs are shorter than
/// waking a thread up.
const SPIN: Duration = Duration::from_micros(20);

/// A tick that takes this long does not come in time for a job that waits for it.
const TICK_PATIENCE: Duration = Duration::from_secs(5);

thread_local! {
    static IS_SERVER_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// Whether this is the Java main thread.
#[must_use]
pub fn is_current() -> bool {
    IS_SERVER_THREAD.get()
}

#[derive(Clone, Default)]
pub struct ServerThread {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    /// The Java thread waits here for work, [`ServerThread::close`] for its end.
    changed: Condvar,
    /// Tells a spinning Java thread that there is work, without the lock.
    has_work: AtomicBool,
    running: Mutex<Option<Running>>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Arc<dyn Run>>,
    /// They run at the start of the next server tick.
    on_tick: VecDeque<(Instant, Arc<dyn Run>)>,
    ticking: bool,
    closed: bool,
    ended: bool,
}

/// The job the Java thread is busy with.
#[derive(Clone, Copy)]
pub struct Running {
    pub what: &'static str,
    pub since: Instant,
}

impl ServerThread {
    /// Runs `work` on the Java main thread. `what` names the job in the log, where every
    /// failure ends up.
    ///
    /// The job works in the context of the thread that polls first, so its changes belong to
    /// the region that waits for it. On the Java main thread itself it runs at once.
    ///
    /// Dropping the future takes a waiting job back. A running one can't be stopped, so a tick
    /// waits for it even then.
    pub fn run<T: Send + 'static>(
        &self,
        what: &'static str,
        work: impl FnOnce(&mut Env<'_>) -> Result<T, JobError> + Send + 'static,
    ) -> impl Future<Output = Result<T, JobError>> + Send + 'static {
        self.shared.run(what, false, move || with_env(work))
    }

    /// Like [`Self::run`], for work that belongs to no region, like a command of the console: it
    /// runs at the start of the next server tick, as a part of it. A tick that calls this does
    /// not wait for another one.
    pub fn run_on_tick<T: Send + 'static>(
        &self,
        what: &'static str,
        work: impl FnOnce(&mut Env<'_>) -> Result<T, JobError> + Send + 'static,
    ) -> impl Future<Output = Result<T, JobError>> + Send + 'static {
        self.shared.run(what, true, move || with_env(work))
    }

    /// The Java part of a server tick: first the jobs that waited for it, then `work`.
    pub fn tick(
        &self,
        work: impl FnOnce(&mut Env<'_>) -> Result<(), JobError> + Send + 'static,
    ) -> impl Future<Output = Result<(), JobError>> + Send + 'static {
        self.shared.tick(move || with_env(work))
    }

    /// From now on [`Self::tick`] is called on every server tick.
    pub fn start_ticking(&self) {
        lock(&self.shared.queue).ticking = true;
    }

    /// There was the last tick. Refuses the jobs that still wait for one.
    pub fn stop_ticking(&self) {
        let mut queue = lock(&self.shared.queue);
        queue.ticking = false;
        let waiting = mem::take(&mut queue.on_tick);
        drop(queue);
        for (_, job) in waiting {
            job.refuse();
        }
    }

    #[must_use]
    pub fn running(&self) -> Option<Running> {
        *lock(&self.shared.running)
    }

    #[must_use]
    pub fn has_ended(&self) -> bool {
        lock(&self.shared.queue).ended
    }

    /// Refuses all further work and lets the thread end after its current job. Returns whether
    /// it did within `patience`.
    pub fn close(&self, patience: Duration) -> bool {
        let mut queue = lock(&self.shared.queue);
        queue.closed = true;
        let refused = queue.take_all();
        self.shared.wake(&queue);
        drop(queue);
        for job in refused {
            job.refuse();
        }
        let queue = lock(&self.shared.queue);
        let (queue, _) = self
            .shared
            .changed
            .wait_timeout_while(queue, patience, |queue| !queue.ended)
            .unwrap_or_else(PoisonError::into_inner);
        queue.ended
    }

    /// The body of the Java main thread. Returns when the thread was closed.
    pub(crate) fn work(&self) {
        IS_SERVER_THREAD.set(true);
        gate::serve_ticks();
        while let Some(job) = self.shared.next() {
            *lock(&self.shared.running) = Some(Running {
                what: job.what(),
                since: Instant::now(),
            });
            job.run();
            *lock(&self.shared.running) = None;
        }
        IS_SERVER_THREAD.set(false);
        lock(&self.shared.queue).ended = true;
        self.shared.changed.notify_all();
    }
}

impl Queue {
    fn take_all(&mut self) -> Vec<Arc<dyn Run>> {
        let waiting = self.on_tick.drain(..).map(|(_, job)| job);
        self.jobs.drain(..).chain(waiting).collect()
    }
}

impl Shared {
    fn run<T, F>(
        self: &Arc<Self>,
        what: &'static str,
        on_tick: bool,
        work: F,
    ) -> impl Future<Output = Result<T, JobError>> + Send + 'static + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, JobError> + Send + 'static,
    {
        let shared = Arc::clone(self);
        async move {
            if is_current() {
                return logged(what, work);
            }
            wait_for_java(shared.submit(what, on_tick, work)?).await
        }
    }

    fn submit<T, F>(
        &self,
        what: &'static str,
        on_tick: bool,
        work: F,
    ) -> Result<Waiting<T, F>, JobError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, JobError> + Send + 'static,
    {
        let context = ThreadContext::capture();
        let loose = context.origin() == ThreadOrigin::Loose;
        let job = |context| {
            Arc::new(Job {
                what,
                tick: gate::current_tick(),
                state: Mutex::new(State::Queued {
                    work,
                    context,
                    waker: None,
                }),
                finished: AtomicBool::new(false),
                ended: Condvar::new(),
            })
        };

        let mut queue = lock(&self.queue);
        if queue.closed {
            drop(queue);
            context.restore();
            return Err(JobError::Closed);
        }
        let job = if on_tick && loose && queue.ticking {
            context.restore();
            let job = job(None);
            queue
                .on_tick
                .push_back((Instant::now(), Arc::clone(&job) as Arc<dyn Run>));
            job
        } else {
            let job = job(Some(context));
            queue.jobs.push_back(Arc::clone(&job) as Arc<dyn Run>);
            job
        };
        self.wake(&queue);
        drop(queue);
        Ok(Waiting {
            job,
            loose,
            polled: false,
        })
    }

    fn wake(&self, queue: &Queue) {
        self.has_work
            .store(!queue.jobs.is_empty() || queue.closed, Ordering::Release);
        self.changed.notify_all();
    }

    /// The next job, or `None` once the thread is closed.
    fn next(&self) -> Option<Arc<dyn Run>> {
        spin_until(|| self.has_work.load(Ordering::Acquire));
        let mut queue = lock(&self.queue);
        loop {
            if queue
                .on_tick
                .front()
                .is_some_and(|(since, _)| since.elapsed() >= TICK_PATIENCE)
                && let Some((_, job)) = queue.on_tick.pop_front()
            {
                queue.jobs.push_back(job);
            }
            if let Some(job) = queue.jobs.pop_front() {
                self.has_work
                    .store(!queue.jobs.is_empty() || queue.closed, Ordering::Release);
                return Some(job);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .changed
                .wait_timeout(queue, TICK_PATIENCE)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn tick<F>(
        self: &Arc<Self>,
        work: F,
    ) -> impl Future<Output = Result<(), JobError>> + Send + 'static + use<F>
    where
        F: FnOnce() -> Result<(), JobError> + Send + 'static,
    {
        let shared = Arc::clone(self);
        self.run("the server tick", false, move || {
            // A job that asks for another tick gets the next one.
            let jobs = mem::take(&mut lock(&shared.queue).on_tick);
            for (_, job) in jobs {
                job.run();
            }
            work()
        })
    }
}

fn spin_until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() && start.elapsed() < SPIN {
        hint::spin_loop();
    }
}

fn logged<T>(
    what: &'static str,
    work: impl FnOnce() -> Result<T, JobError>,
) -> Result<T, JobError> {
    work().inspect_err(|error| error!("Java failed at {what}: {error}"))
}

trait Run: Send + Sync {
    fn what(&self) -> &'static str;
    fn run(&self);
    fn refuse(&self);
}

struct Job<T, F> {
    what: &'static str,
    tick: CurrentTick,
    state: Mutex<State<T, F>>,
    finished: AtomicBool,
    /// A dropped future waits here for the end of a running job.
    ended: Condvar,
}

enum State<T, F> {
    Queued {
        work: F,
        /// `None` for a job that runs as a part of a tick.
        context: Option<ThreadContext>,
        waker: Option<Waker>,
    },
    Running {
        waker: Option<Waker>,
    },
    Done {
        result: Result<T, JobError>,
        context: Option<ThreadContext>,
    },
    /// Taken back, or the result was picked up.
    Gone,
}

impl<T, F> Job<T, F> {
    fn finish(&self, result: Result<T, JobError>, context: Option<ThreadContext>) {
        let mut state = lock(&self.state);
        let before = mem::replace(&mut *state, State::Done { result, context });
        self.finished.store(true, Ordering::Release);
        drop(state);
        self.ended.notify_all();
        if let State::Queued {
            waker: Some(waker), ..
        }
        | State::Running { waker: Some(waker) } = before
        {
            waker.wake();
        }
    }
}

impl<T: Send, F: FnOnce() -> Result<T, JobError> + Send> Run for Job<T, F> {
    fn what(&self) -> &'static str {
        self.what
    }

    fn run(&self) {
        let mut state = lock(&self.state);
        let State::Queued {
            work,
            mut context,
            waker,
        } = mem::replace(&mut *state, State::Gone)
        else {
            return;
        };
        *state = State::Running { waker };
        drop(state);

        let work = || logged(self.what, work);
        let result = match &mut context {
            Some(context) => self.tick.run(|| context.enter(work)),
            None => work(),
        };
        access::end_job();
        self.finish(result, context);
    }

    fn refuse(&self) {
        let mut state = lock(&self.state);
        if let State::Queued { context, .. } = &mut *state {
            let context = context.take();
            drop(state);
            self.finish(Err(JobError::Closed), context);
        }
    }
}

struct Waiting<T, F> {
    job: Arc<Job<T, F>>,
    /// Whether the job belongs to no tick.
    loose: bool,
    polled: bool,
}

impl<T, F> Future for Waiting<T, F> {
    type Output = Result<T, JobError>;

    fn poll(mut self: Pin<&mut Self>, task: &mut Context<'_>) -> Poll<Self::Output> {
        if !mem::replace(&mut self.polled, true) {
            spin_until(|| self.job.finished.load(Ordering::Acquire));
        }
        let mut state = lock(&self.job.state);
        match &mut *state {
            State::Queued { waker, .. } | State::Running { waker } => {
                *waker = Some(task.waker().clone());
                Poll::Pending
            }
            State::Done { .. } | State::Gone => {
                let State::Done { result, context } = mem::replace(&mut *state, State::Gone) else {
                    return Poll::Ready(Err(JobError::Closed));
                };
                drop(state);
                if let Some(context) = context {
                    context.restore();
                }
                Poll::Ready(result)
            }
        }
    }
}

impl<T, F> Drop for Waiting<T, F> {
    fn drop(&mut self) {
        let mut state = lock(&self.job.state);
        if !self.loose {
            state = self
                .job
                .ended
                .wait_while(state, |state| matches!(state, State::Running { .. }))
                .unwrap_or_else(PoisonError::into_inner);
        }
        if matches!(*state, State::Running { .. }) {
            return;
        }
        let state = mem::replace(&mut *state, State::Gone);
        if let State::Queued {
            context: Some(context),
            ..
        }
        | State::Done {
            context: Some(context),
            ..
        } = state
        {
            context.restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{future::poll_fn, sync::mpsc, thread};

    use tokio::{runtime::Builder, time::timeout};

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn wait<F: Future>(future: F) -> F::Output {
        let runtime = Builder::new_current_thread().enable_time().build();
        let answer = runtime.map(|runtime| runtime.block_on(async { timeout(LONG, future).await }));
        answer.expect("a runtime").expect("it froze")
    }

    fn start() -> ServerThread {
        let main = ServerThread::default();
        let body = main.clone();
        thread::spawn(move || body.work());
        main
    }

    #[test]
    fn an_event_inside_an_event_runs_at_once() {
        let main = start();
        let shared = Arc::clone(&main.shared);
        let outer = main.shared.run("outer", false, move || {
            assert!(is_current());
            wait(shared.run("inner", true, || Ok(is_current())))
        });
        assert!(wait(outer).is_ok_and(|inside| inside));
        assert!(!is_current());
        assert!(main.close(LONG));
    }

    #[test]
    fn a_command_waits_for_the_next_tick() {
        let main = start();
        main.start_ticking();
        let (log, seen) = mpsc::channel();
        let write = |line: &'static str| {
            let log = log.clone();
            move || {
                log.send(line)
                    .map_err(|error| JobError::Java(error.to_string()))
            }
        };

        let mut command = Box::pin(main.shared.run("command", true, write("command")));
        let waits = wait(poll_fn(|task| {
            Poll::Ready(command.as_mut().poll(task).is_pending())
        }));
        assert!(waits);
        wait(main.shared.run("event", false, write("event"))).expect("the event");
        wait(main.shared.tick(write("scheduler"))).expect("the tick");
        wait(command).expect("the command");
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            ["event", "command", "scheduler"]
        );

        let mut late = Box::pin(main.shared.run("late", true, write("late")));
        assert!(wait(poll_fn(|task| {
            Poll::Ready(late.as_mut().poll(task).is_pending())
        })));
        main.stop_ticking();
        assert!(matches!(wait(late), Err(JobError::Closed)));
        assert!(main.close(LONG));
    }

    #[test]
    fn a_job_nobody_waits_for_is_taken_back() {
        let main = ServerThread::default();
        let ran = Arc::new(AtomicBool::new(false));
        let mark = Arc::clone(&ran);
        let mut job = Box::pin(main.shared.run("job", false, move || {
            mark.store(true, Ordering::Release);
            Ok(())
        }));
        assert!(wait(poll_fn(|task| Poll::Ready(
            job.as_mut().poll(task).is_pending()
        ))));
        drop(job);

        let body = main.clone();
        let thread = thread::spawn(move || body.work());
        wait(main.shared.run("next", false, || Ok(()))).expect("the next job");
        assert!(!ran.load(Ordering::Acquire));
        assert!(main.close(LONG));
        thread.join().expect("the thread");
        let late = wait(main.shared.run("late", false, || Ok(())));
        assert!(matches!(late, Err(JobError::Closed)));
    }
}
