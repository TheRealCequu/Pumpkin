use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

use crate::world::World;

/// An event that occurs when a world is saved.
#[cancellable]
#[derive(Event, Clone)]
pub struct WorldSaveEvent {
    /// World name.
    pub world_name: String,
    pub world: Arc<World>,
}

impl WorldSaveEvent {
    #[must_use]
    pub const fn new(world_name: String, world: Arc<World>) -> Self {
        Self {
            world_name,
            world,
            cancelled: false,
        }
    }
}
