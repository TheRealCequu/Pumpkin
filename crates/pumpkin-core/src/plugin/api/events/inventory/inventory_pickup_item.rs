use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use super::inventory_move_item::ItemContainer;
use crate::world::World;

/// An event that occurs when a container (like a hopper) picks up an item entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryPickupItemEvent {
    /// The world of the container.
    pub world: Option<Arc<World>>,

    /// The block position of the container.
    pub block_pos: BlockPos,

    /// The hopper minecart that is the container, `None` if it is the block.
    pub container_entity_id: Option<i32>,

    /// The entity ID of the picked up item.
    pub item_entity_id: i32,

    /// The registry key of the item.
    pub item_id: String,
}

impl InventoryPickupItemEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        container: ItemContainer,
        item_entity_id: i32,
        item_id: String,
    ) -> Self {
        Self {
            world: Some(world),
            block_pos: container.position,
            container_entity_id: container.entity_id,
            item_entity_id,
            item_id,
            cancelled: false,
        }
    }
}
