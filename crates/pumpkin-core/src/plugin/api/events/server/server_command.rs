use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::world::World;

/// An event that occurs when the console or a command block runs a command.
///
/// This event contains information about the command being executed.
#[cancellable]
#[derive(Event, Clone)]
pub struct ServerCommandEvent {
    /// The command being executed.
    pub command: String,
    /// The command block, if it is not the console.
    pub block: Option<(Arc<World>, BlockPos)>,
}

impl ServerCommandEvent {
    /// Creates a new instance of `ServerCommandEvent`.
    ///
    /// # Arguments
    /// * `command` - The command being executed.
    ///
    /// # Returns
    /// A new instance of `ServerCommandEvent`.
    #[must_use]
    pub const fn new(command: String) -> Self {
        Self {
            command,
            block: None,
            cancelled: false,
        }
    }
}
