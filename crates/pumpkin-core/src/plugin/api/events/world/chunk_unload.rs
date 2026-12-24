use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector2::Vector2;
use std::sync::Arc;

use crate::world::World;

/// An event that occurs when a chunk is unloaded.
///
/// The chunk is gone already, so cancelling has no effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct ChunkUnloadEvent {
    pub world: Arc<World>,

    /// Chunk coordinates.
    pub chunk_pos: Vector2<i32>,
}

impl ChunkUnloadEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, chunk_pos: Vector2<i32>) -> Self {
        Self {
            world,
            chunk_pos,
            cancelled: false,
        }
    }
}
