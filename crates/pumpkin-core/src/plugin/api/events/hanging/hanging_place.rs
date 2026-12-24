use pumpkin_data::{BlockDirection, item_stack::ItemStack};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::{Hand, math::position::BlockPos};
use std::sync::Arc;

use crate::entity::{EntityBase, player::Player};

/// An event that occurs when a hanging entity is placed.
#[cancellable]
#[derive(Event, Clone)]
pub struct HangingPlaceEvent {
    /// The hanging entity being placed. Only a leash knot is in the world already.
    pub entity: Arc<dyn EntityBase>,
    /// The player placing the entity, if placed by a player.
    pub player: Option<Arc<Player>>,
    /// The block the entity hangs in, for a leash knot the fence.
    pub block_pos: BlockPos,
    /// The face of the block that was clicked, `None` for a leash knot.
    pub block_face: Option<BlockDirection>,
    /// The hand that places it.
    pub hand: Hand,
    /// The item it is placed from, `None` for a leash knot.
    pub item: Option<ItemStack>,
}

impl HangingPlaceEvent {
    #[must_use]
    pub const fn new(
        entity: Arc<dyn EntityBase>,
        player: Option<Arc<Player>>,
        block_pos: BlockPos,
        block_face: Option<BlockDirection>,
        hand: Hand,
        item: Option<ItemStack>,
    ) -> Self {
        Self {
            entity,
            player,
            block_pos,
            block_face,
            hand,
            item,
            cancelled: false,
        }
    }
}
