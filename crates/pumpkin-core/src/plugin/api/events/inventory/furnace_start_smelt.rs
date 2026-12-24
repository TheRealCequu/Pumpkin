use crate::world::World;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a furnace starts smelting an item.
#[cancellable]
#[derive(Event, Clone)]
pub struct FurnaceStartSmeltEvent {
    pub world: Arc<World>,
    /// The position of the furnace block.
    pub block_pos: BlockPos,
    /// The registry key of the item to smelt.
    pub source_item: String,
    pub source: ItemStack,
    /// The recipe with its namespace.
    pub recipe_id: &'static str,
    /// Total cooking time required in ticks.
    pub cooking_time: u32,
}

impl FurnaceStartSmeltEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        source: ItemStack,
        recipe_id: &'static str,
        cooking_time: u32,
    ) -> Self {
        Self {
            world,
            block_pos,
            source_item: source.item.registry_key.to_string(),
            source,
            recipe_id,
            cooking_time,
            cancelled: false,
        }
    }
}
