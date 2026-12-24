use crate::world::World;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when fuel is refilled or consumed in a brewing stand.
#[cancellable]
#[derive(Event, Clone)]
pub struct BrewingStandFuelEvent {
    pub world: Arc<World>,
    /// The block position of the brewing stand.
    pub block_pos: BlockPos,
    pub fuel: ItemStack,
    /// The fuel power amount.
    pub fuel_power: u16,
    /// Whether one fuel item goes away. Listeners may change it.
    pub consumes_fuel: bool,
}

impl BrewingStandFuelEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        fuel: ItemStack,
        fuel_power: u16,
    ) -> Self {
        Self {
            world,
            block_pos,
            fuel,
            fuel_power,
            consumes_fuel: true,
            cancelled: false,
        }
    }
}
