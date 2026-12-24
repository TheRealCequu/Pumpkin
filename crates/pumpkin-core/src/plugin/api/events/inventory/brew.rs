use crate::world::World;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a brewing stand finishes brewing potion(s).
#[cancellable]
#[derive(Event, Clone)]
pub struct BrewEvent {
    pub world: Arc<World>,
    /// The block position of the brewing stand.
    pub block_pos: BlockPos,
    /// The remaining fuel power.
    pub fuel_level: u8,
    /// What the three bottles become. Listeners may change it.
    pub results: [ItemStack; 3],
}

impl BrewEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        fuel_level: u8,
        results: [ItemStack; 3],
    ) -> Self {
        Self {
            world,
            block_pos,
            fuel_level,
            results,
            cancelled: false,
        }
    }
}
