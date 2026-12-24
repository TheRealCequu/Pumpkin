//! The calls from Java into the server. `NativeCall.java` is the other half.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashSet,
    ffi::c_int,
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
    sync::{LazyLock, Mutex},
};

use prost::Message;
use pumpkin_core::entity::player::Player;
use tracing::warn;

use super::lock;

/// The address of a call. The build script writes one function per call, which passes its name
/// and its handler to [`serve`].
pub type Call = unsafe extern "C" fn(*const u8, usize, *mut isize) -> *const u8;

pub struct Service {
    /// The Java class, with slashes.
    pub class: &'static str,
    /// The names of the calls, with commas. A jar of another version has other ones.
    pub names: &'static str,
    /// In the order of the names.
    pub calls: &'static [Call],
}

pub const SERVICES: &[&Service] = include!(concat!(env!("OUT_DIR"), "/services.rs"));

/// Why a call has no answer. The plugin gets a `NativeCallException` with this text.
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("Phynix does not support this yet")]
    NotConnected,
    #[error("{0}")]
    Failed(Cow<'static, str>),
}

impl From<&'static str> for CallError {
    fn from(reason: &'static str) -> Self {
        Self::Failed(reason.into())
    }
}

impl From<String> for CallError {
    fn from(reason: String) -> Self {
        Self::Failed(reason.into())
    }
}

pub type CallResult<T> = Result<T, CallError>;

thread_local! {
    /// The last answer or the text of the last error. Java copies it before it can make the next
    /// call.
    static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// How much of its stack a thread may use before calls fail. Java threads have
/// [`STACK_SIZE`](super::async_pool::STACK_SIZE), and the rest is for the work of the last call.
const STACK_LIMIT: usize = super::async_pool::STACK_SIZE / 2;

/// Events stop before calls do, so that the plugins can still finish the events they are in.
pub const EVENT_STACK_LIMIT: usize = STACK_LIMIT / 4 * 3;

/// Whether the thread uses less than `limit` bytes of its stack. A listener that causes its own
/// event again and again would otherwise end the whole server: only Java can survive the end of
/// a stack.
#[must_use]
pub fn has_stack(limit: usize) -> bool {
    thread_local! {
        static TOP: Cell<usize> = const { Cell::new(0) };
    }
    let here = 0u8;
    let here = (&raw const here).addr();
    let top = TOP.get().max(here);
    TOP.set(top);
    top - here < limit
}

/// Answers a call.
///
/// # Safety
///
/// `request` must point to `length` bytes and `answer_length` must be writable.
pub unsafe fn serve<I: Message + Default, O: Message>(
    name: &'static str,
    request: *const u8,
    length: usize,
    answer_length: *mut isize,
    handler: impl FnOnce(I) -> CallResult<O>,
) -> *const u8 {
    let request = if length == 0 {
        &[]
    } else {
        // SAFETY: the caller promises it.
        unsafe { slice::from_raw_parts(request, length) }
    };
    let result = guarded(name, || {
        if !has_stack(STACK_LIMIT) {
            return Err("too many calls inside each other".into());
        }
        let request = I::decode(request).map_err(|error| error.to_string())?;
        handler(request)
    });
    ANSWER.with_borrow_mut(|answer| {
        *answer = match &result {
            Ok(message) => message.encode_to_vec(),
            Err(error) => error.to_string().into_bytes(),
        };
        let length = answer.len().cast_signed();
        // SAFETY: the caller promises it.
        unsafe { answer_length.write(if result.is_ok() { length } else { -1 - length }) };
        answer.as_ptr()
    })
}

/// Runs a call that answers with a number, which is negative for an error. Java asks for the
/// text of the error afterwards.
pub fn serve_number(name: &'static str, handler: impl FnOnce() -> CallResult<c_int>) -> c_int {
    guarded(name, handler).unwrap_or_else(|error| {
        ANSWER.set(error.to_string().into_bytes());
        -1
    })
}

pub extern "C" fn error_text() -> *const u8 {
    ANSWER.with_borrow(Vec::as_ptr)
}

pub extern "C" fn error_length() -> usize {
    ANSWER.with_borrow(Vec::len)
}

/// Runs the handler of a call. A panic becomes an error, and the first error of every call ends
/// up in the log.
fn guarded<T>(name: &'static str, handler: impl FnOnce() -> CallResult<T>) -> CallResult<T> {
    static LOGGED: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);

    // The server starts tasks for some changes.
    let _runtime = crate::server().ok().map(|server| server.runtime.enter());
    let result = catch_unwind(AssertUnwindSafe(|| Player::hit_by_plugin(handler)))
        .unwrap_or_else(|_| Err("the server panicked, see the log".into()));
    if let Err(error) = &result
        && lock(&LOGGED).insert(name)
    {
        warn!("A Java plugin called {name}: {error}. This is logged once.");
    }
    result
}

#[cfg(test)]
#[expect(clippy::panic, reason = "one test needs a panic")]
mod tests {
    use super::*;
    use crate::proto::patchbukkit::common;

    fn call(request: &[u8]) -> (isize, Vec<u8>) {
        let mut length = 0;
        // SAFETY: both pointers come from references.
        let answer = unsafe {
            serve(
                "Test.call",
                request.as_ptr(),
                request.len(),
                &raw mut length,
                |request: common::Uuid| match request.value.as_str() {
                    "echo" => Ok(request),
                    "panic" => std::panic::panic_any("test"),
                    _ => Err(CallError::NotConnected),
                },
            )
        };
        let size = if length < 0 { -1 - length } else { length };
        // SAFETY: the answer stays until the next call of this thread.
        let answer = unsafe { slice::from_raw_parts(answer, size.unsigned_abs()) };
        (length, answer.to_vec())
    }

    #[test]
    fn java_gets_an_answer_or_a_reason() {
        let request = |text: &str| {
            common::Uuid {
                value: text.to_owned(),
            }
            .encode_to_vec()
        };
        let echo = request("echo");
        assert_eq!(call(&echo), (echo.len().cast_signed(), echo));

        for (bad, reason) in [
            (request("else"), "Phynix does not support this yet"),
            (request("panic"), "the server panicked, see the log"),
        ] {
            let length = -1 - reason.len().cast_signed();
            assert_eq!(call(&bad), (length, reason.as_bytes().to_vec()));
        }
        assert!(call(&[0xFF]).0 < 0, "this is no message");
    }
}
