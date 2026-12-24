//! The threads for asynchronous events and for work that must not hold up the server. Plugins
//! may block on them, for example on a database.

use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    mem,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

use jni::{Env, JavaVM, strings::JNIString, vm::AttachConfig};
use pumpkin_core::containment;
use tokio::sync::oneshot;
use tracing::error;
use uuid::Uuid;

use super::{JobError, lock, server_thread, wait_for_java, with_env};

const NAME: &str = "Phynix Async Events";
/// What Java threads usually get. Plugins recurse deeply.
pub const STACK_SIZE: usize = 8 * 1024 * 1024;
/// All of them may wait for a database, while the rest of the server goes on.
const MAX_THREADS: usize = 64;
const IDLE_TIME: Duration = Duration::from_mins(1);

thread_local! {
    static IS_POOL_THREAD: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Default)]
pub struct AsyncPool {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    lanes: Lanes<Box<dyn FnOnce() + Send>>,
    threads: usize,
    idle: usize,
    started: usize,
    closed: bool,
}

/// What a job is and for which player. A chat listener that waits for the main thread must not
/// hold up the packets of its player, because the main thread may be waiting for them.
type Key = (&'static str, Uuid);

/// Jobs in the order they may run. Those with the same key never run at the same time.
struct Lanes<J> {
    ready: VecDeque<(Option<Key>, J)>,
    /// What waits for the running or ready job of a key.
    behind: HashMap<Key, VecDeque<J>>,
}

impl<J> Default for Lanes<J> {
    fn default() -> Self {
        Self {
            ready: VecDeque::new(),
            behind: HashMap::new(),
        }
    }
}

impl<J> Lanes<J> {
    /// Returns whether the job can run right away.
    fn push(&mut self, key: Option<Key>, job: J) -> bool {
        if let Some(key) = key {
            if let Some(behind) = self.behind.get_mut(&key) {
                behind.push_back(job);
                return false;
            }
            self.behind.insert(key, VecDeque::new());
        }
        self.ready.push_back((key, job));
        true
    }

    fn next(&mut self) -> Option<(Option<Key>, J)> {
        self.ready.pop_front()
    }

    /// Call it after the job of a key ended.
    fn done(&mut self, key: Key) {
        if let Some(behind) = self.behind.get_mut(&key) {
            if let Some(job) = behind.pop_front() {
                self.ready.push_back((Some(key), job));
            } else {
                self.behind.remove(&key);
            }
        }
    }
}

impl AsyncPool {
    /// Runs `work` on a thread of the pool. `what` names the job, also in the log, where every
    /// failure ends up. Jobs with the same name keep their order for one `player`.
    ///
    /// Called on a Java thread of the bridge it runs at once: the main thread must never wait
    /// for the pool, because the pool may wait for the main thread.
    pub async fn run<T: Send + 'static>(
        &self,
        player: Option<Uuid>,
        what: &'static str,
        work: impl FnOnce(&mut Env<'_>) -> Result<T, JobError> + Send + 'static,
    ) -> Result<T, JobError> {
        let work =
            move || with_env(work).inspect_err(|error| error!("Java failed at {what}: {error}"));
        if server_thread::is_current() || IS_POOL_THREAD.get() {
            return work();
        }
        let is_contained = containment::is_contained();
        let (answer, result) = oneshot::channel();
        self.push(
            player.map(|player| (what, player)),
            Box::new(move || {
                let result = if is_contained {
                    // Whoever waits hears that the job is gone.
                    let Ok(result) = containment::contain(what, work) else {
                        return;
                    };
                    result
                } else {
                    work()
                };
                // Nobody waits for it any more if this fails.
                let _ = answer.send(result);
            }),
        )?;
        wait_for_java(result).await.unwrap_or(Err(JobError::Closed))
    }

    fn push(&self, key: Option<Key>, job: Box<dyn FnOnce() + Send>) -> Result<(), JobError> {
        let mut state = lock(&self.shared.state);
        if state.closed {
            return Err(JobError::Closed);
        }
        if !state.lanes.push(key, job) {
            return Ok(());
        }
        if state.idle >= state.lanes.ready.len() || state.threads >= MAX_THREADS {
            self.shared.changed.notify_one();
            return Ok(());
        }
        state.threads += 1;
        state.started += 1;
        let name = format!("{NAME} #{}", state.started);
        drop(state);

        let java_name = JNIString::from(name.as_str());
        let pool = self.clone();
        let started = std::thread::Builder::new()
            .name(name)
            .stack_size(STACK_SIZE)
            .spawn(move || {
                let attached: Result<(), JobError> =
                    JavaVM::singleton().map_err(JobError::from).and_then(|vm| {
                        vm.attach_current_thread_with_config(
                            || AttachConfig::new().thread_name(&java_name).scoped(true),
                            None,
                            |_| {
                                pool.work();
                                Ok(())
                            },
                        )
                    });
                if let Err(error) = attached {
                    error!("Could not attach a thread to Java: {error}");
                    pool.lose_thread();
                }
            });
        if let Err(error) = started {
            error!("Could not start a thread for asynchronous events: {error}");
            self.lose_thread();
        }
        Ok(())
    }

    /// Call it for a thread that never worked. Without any other thread its jobs are dropped,
    /// because whoever waits for them, a tick for example, would wait forever.
    fn lose_thread(&self) {
        let mut state = lock(&self.shared.state);
        state.threads -= 1;
        let lost = if state.threads == 0 {
            mem::take(&mut state.lanes)
        } else {
            Lanes::default()
        };
        drop(state);
        drop(lost);
    }

    fn work(&self) {
        IS_POOL_THREAD.set(true);
        let mut state = lock(&self.shared.state);
        loop {
            if let Some((key, job)) = state.lanes.next() {
                drop(state);
                job();
                state = lock(&self.shared.state);
                if let Some(key) = key {
                    state.lanes.done(key);
                }
                continue;
            }
            if state.closed {
                break;
            }
            state.idle += 1;
            let (woken, wait) = self
                .shared
                .changed
                .wait_timeout_while(state, IDLE_TIME, |state| {
                    state.lanes.ready.is_empty() && !state.closed
                })
                .unwrap_or_else(PoisonError::into_inner);
            state = woken;
            state.idle -= 1;
            if wait.timed_out() && state.lanes.ready.is_empty() {
                break;
            }
        }
        state.threads -= 1;
    }

    /// Refuses all further work. What is running or waiting still ends.
    pub fn close(&self) {
        lock(&self.shared.state).closed = true;
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::timeout;

    use super::*;

    /// Without Java no thread can be attached, as when the machine has no threads left.
    #[tokio::test]
    async fn nobody_waits_for_a_thread_that_did_not_start() {
        let pool = AsyncPool::default();
        for _ in 0..2 {
            let job = pool.run(Some(Uuid::nil()), "test", |_| Ok(()));
            let answer = timeout(Duration::from_secs(20), job).await;
            assert!(matches!(answer.expect("it froze"), Err(JobError::Closed)));
        }
    }

    #[test]
    fn jobs_of_one_player_keep_their_order() {
        let [alice, bob] = [1, 2].map(|id| ("chat", Uuid::from_u128(id)));
        let mut lanes = Lanes::default();
        assert!(lanes.push(Some(alice), "alice 1"));
        assert!(
            !lanes.push(Some(alice), "alice 2"),
            "it waits for the first"
        );
        assert!(lanes.push(Some(bob), "bob"));
        let packet = ("packet", alice.1);
        assert!(lanes.push(Some(packet), "packet"), "chat never delays it");
        assert!(lanes.push(None, "nobody"));

        assert_eq!(lanes.next(), Some((Some(alice), "alice 1")));
        assert_eq!(lanes.next(), Some((Some(bob), "bob")));
        assert_eq!(lanes.next(), Some((Some(packet), "packet")));
        assert_eq!(lanes.next(), Some((None, "nobody")));
        assert_eq!(lanes.next(), None);

        lanes.done(alice);
        assert_eq!(lanes.next(), Some((Some(alice), "alice 2")));
        lanes.done(alice);
        assert!(
            lanes.push(Some(alice), "alice 3"),
            "nothing is left before it"
        );
    }
}
