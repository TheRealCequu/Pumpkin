use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::Event;
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player extracts items from a furnace output slot.
#[derive(Event, Clone)]
pub struct FurnaceExtractEvent {
    /// The player taking the item.
    pub player: Arc<Player>,

    /// The position of the furnace block.
    pub block_pos: BlockPos,

    /// The registry key of the extracted item.
    pub item_id: String,

    /// The extracted item.
    pub item: ItemStack,

    /// The amount of item extracted.
    pub item_amount: u32,

    /// The experience gained from extracting. Listeners may change it.
    pub exp_gained: f32,
}

impl FurnaceExtractEvent {
    #[must_use]
    pub fn new(player: Arc<Player>, block_pos: BlockPos, item: ItemStack, exp_gained: f32) -> Self {
        Self {
            player,
            block_pos,
            item_id: item.item.registry_key.to_string(),
            item_amount: item.item_count.into(),
            item,
            exp_gained,
        }
    }
}
