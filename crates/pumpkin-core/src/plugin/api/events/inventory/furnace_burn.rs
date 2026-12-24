use crate::world::World;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when an item is consumed as fuel in a furnace.
#[cancellable]
#[derive(Event, Clone)]
pub struct FurnaceBurnEvent {
    pub world: Arc<World>,
    /// The position of the furnace block.
    pub block_pos: BlockPos,
    /// The registry key of the fuel item.
    pub fuel_item: String,
    pub fuel: ItemStack,
    /// The burn time in ticks.
    pub burn_time: u32,
    /// Whether the fire starts. Listeners may change it.
    pub is_burning: bool,
    /// Whether one fuel item goes away. Listeners may change it.
    pub consumes_fuel: bool,
}

impl FurnaceBurnEvent {
    #[must_use]
    pub fn new(world: Arc<World>, block_pos: BlockPos, fuel: ItemStack, burn_time: u32) -> Self {
        Self {
            world,
            block_pos,
            fuel_item: fuel.item.registry_key.to_string(),
            fuel,
            burn_time,
            is_burning: true,
            consumes_fuel: true,
            cancelled: false,
        }
    }
}
