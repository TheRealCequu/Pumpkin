//! Keeps a panic that one client causes away from everybody else.
//!
//! The first panic stops the server, because the world may be half changed. A packet or a command
//! that panics only ends the connection it came from.

use std::{
    any::Any,
    backtrace::{Backtrace, BacktraceStatus},
    cell::{Cell, RefCell},
    fmt::Display,
    panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind, resume_unwind},
    pin::pin,
    sync::{LockResult, Mutex, PoisonError, TryLockError, TryLockResult},
    task::Poll,
    time::{Duration, Instant},
};

use pumpkin_util::text::TextComponent;
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::{Event, Level, Subscriber, callsite::Identifier, error};
use tracing_subscriber::{Layer, layer::Context};

use crate::{
    crash::{CrashReport, FullBacktrace, Location},
    net::{ClientPlatform, DisconnectReason},
};

/// Crash reports of contained panics per run, so that no client can fill the disk.
const MAX_REPORTS: usize = 20;
/// Log entries about contained panics per [`LOG_WINDOW`], so that no client can fill the log.
const MAX_LOG_ENTRIES: u32 = 10;
/// Lines that one place in the code may log about clients per [`LOG_WINDOW`].
const MAX_CLIENT_LINES: u32 = 60;
const LOG_WINDOW: Duration = Duration::from_secs(60);
/// Characters of a panic message in the log. It can repeat what the client sent.
const MAX_MESSAGE_LENGTH: usize = 300;

thread_local! {
    /// Whether somebody on this thread catches a panic of the current work.
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
    /// What the panic hook leaves for whoever catches the panic.
    static NOTED: RefCell<Option<Noted>> = const { RefCell::new(None) };
}

static LIMITS: Mutex<Limits> = Mutex::new(Limits {
    reported: None,
    window: None,
    logged: 0,
    dropped: 0,
});

struct Noted {
    location: Option<Location>,
    message: String,
    report: Option<CrashReport>,
}

struct Limits {
    /// The places that have a crash report. One each is enough.
    reported: Option<FxHashSet<(String, u32, u32)>>,
    window: Option<Instant>,
    logged: u32,
    dropped: u64,
}

impl Limits {
    fn may_report(&mut self, location: Option<&Location>) -> bool {
        let reported = self.reported.get_or_insert_default();
        let place = location.map_or_else(Default::default, |location| {
            (location.file_name.clone(), location.line, location.column)
        });
        reported.len() < MAX_REPORTS && reported.insert(place)
    }

    /// `None` when there is nothing to log now, else how many panics were left out before.
    fn may_log(&mut self, now: Instant) -> Option<u64> {
        if self
            .window
            .is_none_or(|start| now.duration_since(start) >= LOG_WINDOW)
        {
            self.window = Some(now);
            self.logged = 0;
        }
        if self.logged >= MAX_LOG_ENTRIES {
            self.dropped += 1;
            return None;
        }
        self.logged += 1;
        Some(std::mem::take(&mut self.dropped))
    }
}

fn limits() -> std::sync::MutexGuard<'static, Limits> {
    LIMITS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Restores what was before, also when the work unwinds.
struct Scope(bool);

impl Scope {
    fn enter(contained: bool) -> Self {
        Self(CONTAINED.replace(contained))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CONTAINED.set(self.0);
    }
}

/// What a thread lends to another one that does a part of its work.
#[derive(Default)]
pub(crate) struct Lent {
    contained: bool,
    /// Goes back to the lender, who knows the cause.
    noted: Option<Noted>,
}

impl Lent {
    /// The lender keeps its own, because only who set it may take it back.
    pub(crate) fn of_this_thread() -> Self {
        Self {
            contained: CONTAINED.get(),
            noted: None,
        }
    }

    /// For the thread that does the work, before and after it.
    pub(crate) fn swap(&mut self) {
        self.contained = CONTAINED.replace(self.contained);
        self.noted = NOTED.replace(self.noted.take());
    }

    pub(crate) fn give_back(mut self) {
        if CONTAINED.get()
            && let Some(noted) = self.noted.take()
        {
            NOTED.set(Some(noted));
        }
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // The lender is gone.
        if let Some(noted) = self.noted.take() {
            log(&"a client", noted);
        }
    }
}

/// Whether somebody on this thread catches a panic of the current work.
#[must_use]
pub fn is_contained() -> bool {
    CONTAINED.get()
}

/// The payload of a contained panic. It is logged already.
pub struct Panicked(Box<dyn Any + Send>);

/// For the panic hook, which runs before anybody catches the panic. Returns `false` if nobody
/// contains it, so that it has to stop the server.
pub fn on_panic(info: &PanicHookInfo<'_>) -> bool {
    if !CONTAINED.get() {
        return false;
    }
    // A panic while another one unwinds aborts the process: tell at least about the first.
    if let Some(noted) = NOTED.take() {
        log(&"a client", noted);
    }
    let location = info.location().map(Location::from);
    let report = limits().may_report(location.as_ref()).then(|| {
        let captured = Backtrace::capture();
        let full = if captured.status() == BacktraceStatus::Captured {
            FullBacktrace::Captured
        } else {
            FullBacktrace::ForceCaptured(Backtrace::force_capture())
        };
        CrashReport::new(info, captured, full)
    });
    let message = info.payload_as_str().unwrap_or("<unknown>");
    NOTED.set(Some(Noted {
        location,
        message: message.chars().take(MAX_MESSAGE_LENGTH).collect(),
        report,
    }));
    true
}

fn log(cause: &dyn Display, noted: Noted) {
    let left_out = limits().may_log(Instant::now());
    if let Some(left_out) = left_out {
        let place = noted
            .location
            .map_or_else(String::new, |location| format!(" at {location}"));
        // The message can hold what the client sent, line breaks too.
        let message = noted.message.escape_debug();
        error!("Panic{place}, caused by {cause}: {message}");
        if left_out > 0 {
            error!("{left_out} more panics that clients caused were left out");
        }
    }
    if let Some(report) = noted.report {
        let cause = cause.to_string();
        // Resolving a backtrace takes too long for a tick.
        let _ = std::thread::Builder::new()
            .name("Crash-Report".into())
            .spawn(move || report.save_contained(&cause));
    }
}

fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, Box<dyn Any + Send>> {
    let _scope = Scope::enter(true);
    catch_unwind(AssertUnwindSafe(work))
}

/// Logs what the hook noted, also if somebody further down caught the panic.
fn settle<T>(cause: &dyn Display, result: Result<T, Box<dyn Any + Send>>) -> Result<T, Panicked> {
    if let Some(noted) = NOTED.take() {
        log(cause, noted);
    }
    result.map_err(Panicked)
}

/// Runs what `cause` asked for. A panic ends only this work.
pub fn contain<T>(cause: impl Display, work: impl FnOnce() -> T) -> Result<T, Panicked> {
    settle(&cause, guarded(work))
}

/// Like [`contain`]. What the future hands to other tasks or threads is not contained.
pub async fn contain_future<F: Future>(
    cause: impl Display,
    future: F,
) -> Result<F::Output, Panicked> {
    let mut future = pin!(future);
    std::future::poll_fn(|context| {
        match settle(&cause, guarded(|| future.as_mut().poll(context))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(panicked) => Poll::Ready(Err(panicked)),
        }
    })
    .await
}

/// For a task whose handle somebody may await: after `on_panic`, the panic goes on to the handle.
pub async fn contain_task<F: Future>(
    cause: impl Display,
    on_panic: impl FnOnce(),
    future: F,
) -> F::Output {
    match contain_future(cause, future).await {
        Ok(output) => output,
        Err(Panicked(payload)) => {
            on_panic();
            // Does not run the panic hook again.
            resume_unwind(payload)
        }
    }
}

/// A job for a thread pool, where an uncaught panic would abort the process.
pub fn contain_job(
    cause: impl Display + Send + 'static,
    job: impl FnOnce() + Send + 'static,
) -> impl FnOnce() + Send + 'static {
    move || {
        let _ = contain(cause, job);
    }
}

/// Runs work that belongs to everybody. A thread of a pool can take it over while it waits in the
/// middle of contained work, and a panic in it still has to stop the server.
pub fn uncontained<T>(work: impl FnOnce() -> T) -> T {
    let _scope = Scope::enter(false);
    work()
}

/// Ends the connection of a client whose packet or command panicked.
pub fn disconnect(client: &ClientPlatform) {
    let message = TextComponent::text("Internal server error");
    let kick = || client.try_kick(DisconnectReason::Unknown, &message);
    if contain("the disconnect of a client", kick).is_err() {
        client.cancel();
    }
}

/// Leaves out warnings and errors that a client causes again and again, so that it can't fill the
/// disk. Each place in the code may log [`MAX_CLIENT_LINES`] per [`LOG_WINDOW`].
#[derive(Default)]
pub struct ClientLogLimit {
    lines: Mutex<FxHashMap<Identifier, (Instant, u32)>>,
}

impl<S: Subscriber> Layer<S> for ClientLogLimit {
    fn event_enabled(&self, event: &Event<'_>, _context: Context<'_, S>) -> bool {
        if !CONTAINED.get() || *event.metadata().level() > Level::WARN {
            return true;
        }
        let now = Instant::now();
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        let (start, logged) = lines.entry(event.metadata().callsite()).or_insert((now, 0));
        if now.duration_since(*start) >= LOG_WINDOW {
            (*start, *logged) = (now, 0);
        }
        *logged += 1;
        *logged <= MAX_CLIENT_LINES
    }
}

/// Uses what a poisoned lock holds. A contained panic can poison a lock that the world still needs,
/// and nobody may stop the server or lose what is inside because of that.
pub trait IgnorePoison: Sized {
    #[must_use]
    fn ignore_poison(self) -> Self;
}

impl<G> IgnorePoison for LockResult<G> {
    fn ignore_poison(self) -> Self {
        Ok(self.unwrap_or_else(PoisonError::into_inner))
    }
}

impl<G> IgnorePoison for TryLockResult<G> {
    fn ignore_poison(self) -> Self {
        match self {
            Err(TryLockError::Poisoned(error)) => Ok(error.into_inner()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    use tracing::warn;
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    struct Count(Arc<AtomicU32>);

    impl<S: Subscriber> Layer<S> for Count {
        fn on_event(&self, _event: &Event<'_>, _context: Context<'_, S>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_client_cannot_fill_the_log() {
        let written = Arc::new(AtomicU32::new(0));
        let subscriber = tracing_subscriber::registry()
            .with(Count(written.clone()))
            .with(ClientLogLimit::default());
        tracing::subscriber::with_default(subscriber, || {
            let warn_often = || (0..1000).for_each(|_| warn!("again"));
            assert!(contain("a client", warn_often).is_ok());
            assert_eq!(written.swap(0, Ordering::Relaxed), MAX_CLIENT_LINES);
            // What the server itself has to say is all there.
            warn_often();
            assert_eq!(written.load(Ordering::Relaxed), 1000);
        });
    }
}
