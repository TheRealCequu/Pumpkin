use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::world::World;

/// An event that occurs when a sponge absorbs water.
#[cancellable]
#[derive(Event, Clone)]
pub struct SpongeAbsorbEvent {
    pub world: Arc<World>,
    pub block_pos: BlockPos,

    /// The water that goes away. A listener can take blocks out.
    pub blocks: Vec<BlockPos>,
}

impl SpongeAbsorbEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, block_pos: BlockPos, blocks: Vec<BlockPos>) -> Self {
        Self {
            world,
            block_pos,
            blocks,
            cancelled: false,
        }
    }
}
