use crate::world::World;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector2::Vector2;
use std::sync::Arc;

/// An event that occurs when a chunk is loaded in a world.
///
/// It comes once for each load, from the tick after the chunk is there. Cancelling has no effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct ChunkLoad {
    /// The world in which the chunk is loaded.
    pub world: Arc<World>,

    /// Chunk coordinates.
    pub chunk_pos: Vector2<i32>,

    /// Whether the chunk has just been generated.
    pub is_new: bool,
}

impl ChunkLoad {
    #[must_use]
    pub const fn new(world: Arc<World>, chunk_pos: Vector2<i32>, is_new: bool) -> Self {
        Self {
            world,
            chunk_pos,
            is_new,
            cancelled: false,
        }
    }
}
