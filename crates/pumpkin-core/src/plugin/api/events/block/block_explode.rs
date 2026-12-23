use std::sync::Arc;

use pumpkin_data::BlockStateId;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::world::{BlockInteraction, World};

/// An event that occurs when a block explodes.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockExplodeEvent {
    pub world: Arc<World>,
    pub block_pos: BlockPos,
    pub yield_rate: f32,
    pub affected_blocks: Vec<BlockPos>,

    /// What happens to the blocks.
    pub interaction: BlockInteraction,

    /// The block that has exploded. It is gone already.
    pub exploded: Option<BlockStateId>,
}

impl BlockExplodeEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        yield_rate: f32,
        affected_blocks: Vec<BlockPos>,
        interaction: BlockInteraction,
        exploded: Option<BlockStateId>,
    ) -> Self {
        Self {
            world,
            block_pos,
            yield_rate,
            affected_blocks,
            interaction,
            exploded,
            cancelled: false,
        }
    }
}
