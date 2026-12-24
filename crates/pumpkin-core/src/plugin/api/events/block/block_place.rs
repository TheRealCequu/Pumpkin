use pumpkin_data::{Block, BlockStateId};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::{Hand, math::position::BlockPos};
use std::sync::Arc;

use crate::entity::player::Player;

use super::BlockEvent;

/// An event that occurs when a block is placed.
///
/// The block already stands in the world. It is taken back when the event is cancelled, and stays
/// as it is when a listener changes it. The neighbours learn of it after the event.
///
/// This event contains information about the player placing the block, the block being placed,
/// the block being placed against, and whether the player can build.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockPlaceEvent {
    /// The player placing the block.
    pub player: Arc<Player>,

    /// The block that is being placed.
    pub block_placed: &'static Block,

    /// The block that the new block is being placed against.
    pub block_placed_against: &'static Block,

    /// The position where the block is being placed.
    pub block_position: BlockPos,

    /// A boolean indicating whether the player can build. The block is taken back without it.
    pub can_build: bool,

    /// The state that was there before.
    pub replaced: BlockStateId,

    /// The position of the block that the player has clicked.
    pub clicked_position: BlockPos,

    /// The hand that holds the block.
    pub hand: Hand,

    /// Where the second half of the block stands, and the state that was there before.
    pub second_half: Option<(BlockPos, BlockStateId)>,
}

impl BlockPlaceEvent {
    #[expect(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        block_placed: &'static Block,
        block_placed_against: &'static Block,
        block_position: BlockPos,
        can_build: bool,
        replaced: BlockStateId,
        clicked_position: BlockPos,
        hand: Hand,
        second_half: Option<(BlockPos, BlockStateId)>,
    ) -> Self {
        Self {
            player,
            block_placed,
            block_placed_against,
            block_position,
            can_build,
            replaced,
            clicked_position,
            hand,
            second_half,
            cancelled: false,
        }
    }
}

impl BlockEvent for BlockPlaceEvent {
    fn get_block(&self) -> &Block {
        self.block_placed
    }
}
