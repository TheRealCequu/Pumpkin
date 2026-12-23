use crate::world::World;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a furnace smelts an item.
#[cancellable]
#[derive(Event, Clone)]
pub struct FurnaceSmeltEvent {
    pub world: Arc<World>,
    /// The position of the furnace block.
    pub block_pos: BlockPos,
    /// The registry key of the source item being smelted.
    pub source_item: String,
    pub source: ItemStack,
    /// The registry key of the resulting smelted item.
    pub result_item: String,
    /// What comes out. Listeners may change it.
    pub result: ItemStack,
    /// The recipe with its namespace.
    pub recipe_id: &'static str,
}

impl FurnaceSmeltEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        source: ItemStack,
        result: ItemStack,
        recipe_id: &'static str,
    ) -> Self {
        Self {
            world,
            block_pos,
            source_item: source.item.registry_key.to_string(),
            source,
            result_item: result.item.registry_key.to_string(),
            result,
            recipe_id,
            cancelled: false,
        }
    }
}
