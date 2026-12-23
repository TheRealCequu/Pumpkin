use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use std::sync::Arc;

use crate::world::World;

/// An event that occurs when a block dispenses an item.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockDispenseEvent {
    pub block_pos: BlockPos,
    pub item_name: String,
    pub world: Arc<World>,

    /// The single item that is dispensed. A listener can put another one in its place.
    pub item: ItemStack,

    /// The speed of an item that is thrown out, and the position in front for everything else.
    pub velocity: Vector3<f64>,
}

impl BlockDispenseEvent {
    #[must_use]
    pub fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        item: ItemStack,
        velocity: Vector3<f64>,
    ) -> Self {
        Self {
            block_pos,
            item_name: item.item.registry_key.to_string(),
            world,
            item,
            velocity,
            cancelled: false,
        }
    }
}
