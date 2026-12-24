//! The border between the server and Java: threads, native calls and the access to the worlds.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use futures::executor;
use jni::{Env, JavaVM, errors::Error, jni_sig, jni_str, objects::JString};
use pumpkin_region::gate;
use pumpkin_world::chunk::{TrackedMutex, TrackedMutexGuard};
use tokio::task::unconstrained;

pub mod access;
pub mod async_pool;
pub mod ffi;
pub mod players;
pub mod server_thread;
pub mod watchdog;

/// Why a job on a Java thread has no result.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("Java is not running")]
    Closed,
    #[error("{0}")]
    Java(String),
    #[error("the server's side panicked")]
    Panicked,
}

impl From<Error> for JobError {
    fn from(error: Error) -> Self {
        Self::Java(error.to_string())
    }
}

/// Room for the references a job usually creates. It grows when a job needs more.
const LOCAL_REFERENCES: usize = 32;

/// Runs `work` with the JNI environment of this thread. Every reference it creates is gone
/// afterwards, and an exception or a panic becomes an error.
fn with_env<T>(work: impl FnOnce(&mut Env<'_>) -> Result<T, JobError>) -> Result<T, JobError> {
    // Notes where the stack begins.
    let _ = ffi::has_stack(usize::MAX);
    JavaVM::singleton()?.attach_current_thread(|env| {
        env.with_local_frame(LOCAL_REFERENCES, |env| {
            let result =
                catch_unwind(AssertUnwindSafe(|| work(env))).unwrap_or(Err(JobError::Panicked));
            match env.exception_catch() {
                Ok(()) => result,
                Err(error) => Err(exception_text(env, &error).map_or(error.into(), JobError::Java)),
            }
        })
    })
}

/// The whole stack trace, with the causes.
fn exception_text(env: &mut Env<'_>, error: &Error) -> Option<String> {
    let Error::CaughtJavaException { exception, .. } = error else {
        return None;
    };
    let text = env
        .new_local_ref(exception)
        .and_then(|exception| {
            env.call_static_method(
                jni_str!("org/patchbukkit/bridge/NativeLoop"),
                jni_str!("stackTrace"),
                jni_sig!("(Ljava/lang/Throwable;)Ljava/lang/String;"),
                &[(&exception).into()],
            )
        })
        .and_then(jni::JValueOwned::l)
        .and_then(|text| JString::cast_local(env, text))
        .and_then(|text| text.try_to_string(env));
    env.exception_clear();
    text.ok()
}

/// Waits for a Java thread. A tick waits without anything else on its thread, and a plugin can
/// stop it meanwhile.
async fn wait_for_java<F: Future>(answer: F) -> F::Output {
    match crate::server() {
        Ok(server) if gate::current_tick().is_some() => {
            server.parked(|| executor::block_on(unconstrained(answer)))
        }
        _ => answer.await,
    }
}

/// Locks a mutex, no matter whether a thread panicked with it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Like [`lock`], for what a chunk keeps the version of.
pub fn lock_chunk<T>(mutex: &TrackedMutex<T>) -> TrackedMutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Like [`lock`].
pub fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

/// Like [`lock`].
pub fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}
