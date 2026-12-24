use crate::world::World;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// Why the time of a world jumps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeSkipReason {
    Command,
    /// The players have slept through the night.
    NightSkip,
    Custom,
}

/// An event that occurs before the time of a world jumps.
#[cancellable]
#[derive(Event, Clone)]
pub struct TimeSkipEvent {
    pub world: Arc<World>,

    pub reason: TimeSkipReason,

    /// Ticks skipped, back in time if it is negative.
    pub skip_amount: i64,
}

impl TimeSkipEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, reason: TimeSkipReason, skip_amount: i64) -> Self {
        Self {
            world,
            reason,
            skip_amount,
            cancelled: false,
        }
    }
}
