//! What plugins ask of the server. `rpc GetBiome` of the service `WorldCalls` in `proto/` ends
//! up in `world::get_biome`; the build script writes everything in between.

#![allow(
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "the code of the build script calls all of them in the same way"
)]

use uuid::Uuid;

use crate::{host::ffi::CallResult, proto::patchbukkit::common};

/// Calls that only answer that they are not there yet. To connect one, take it out of the list
/// and write a function with the same name.
macro_rules! not_connected {
    ($($name:ident($request:ty) -> $answer:ty;)*) => {$(
        pub fn $name(_: $request) -> $crate::host::ffi::CallResult<$answer> {
            Err($crate::host::ffi::CallError::NotConnected)
        }
    )*};
}

pub mod command;
pub mod config;
pub mod entity;
pub mod events;
pub mod fast_path;
pub mod inventory;
pub mod itemstack;
pub mod location;
pub mod log;
pub mod message;
pub mod nbt;
pub mod player;
pub mod plugin_data;
pub mod scheduler;
pub mod screen;
pub mod server;
pub mod world;

/// How often a chunk that nobody else needs may unload between loading and using it.
const MOST_RETRIES: usize = 20;

/// Repeats what answers `None` when the chunk it has just loaded is gone again.
pub fn while_loaded<T>(mut work: impl FnMut() -> CallResult<Option<T>>) -> CallResult<T> {
    for _ in 0..MOST_RETRIES {
        if let Some(answer) = work()? {
            return Ok(answer);
        }
    }
    Err("the chunk is unloaded again and again".into())
}

/// Reads an id that a call needs.
pub fn id(uuid: Option<&common::Uuid>) -> CallResult<Uuid> {
    let uuid = uuid.ok_or("an id is missing")?;
    uuid.value
        .parse()
        .map_err(|_| format!("{:?} is no id", uuid.value).into())
}

impl From<Uuid> for common::Uuid {
    fn from(id: Uuid) -> Self {
        Self {
            value: id.to_string(),
        }
    }
}
