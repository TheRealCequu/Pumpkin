use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::entity::EntityBase;
use crate::world::World;

/// An event that occurs when a container (like a hopper) picks up an item entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryPickupItemEvent {
    pub world: Arc<World>,

    /// The block position of the container.
    pub block_pos: BlockPos,

    /// The entity that has the container, if it is not that of a block.
    pub container_entity: Option<Arc<dyn EntityBase>>,

    /// The item entity.
    pub item: Arc<dyn EntityBase>,
}

impl InventoryPickupItemEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        container: (BlockPos, Option<Arc<dyn EntityBase>>),
        item: Arc<dyn EntityBase>,
    ) -> Self {
        let (block_pos, container_entity) = container;
        Self {
            world,
            block_pos,
            container_entity,
            item,
            cancelled: false,
        }
    }
}
