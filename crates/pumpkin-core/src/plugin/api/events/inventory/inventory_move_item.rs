use std::sync::Arc;

use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::entity::EntityBase;
use crate::world::World;

/// An event that occurs when an item is moved between inventories.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryMoveItemEvent {
    pub world: Arc<World>,

    /// The source inventory position.
    pub source_pos: BlockPos,

    /// The entity that has the source inventory, if it is not that of a block.
    pub source_entity: Option<Arc<dyn EntityBase>>,

    /// The destination inventory position.
    pub target_pos: BlockPos,

    /// The entity that has the destination inventory, if it is not that of a block.
    pub target_entity: Option<Arc<dyn EntityBase>>,

    /// What the destination gets. Listeners may change it, the source loses the same as before.
    pub item: ItemStack,

    /// Whether the source pushes the item, rather than the destination pulling it.
    pub is_pushed: bool,

    /// Whether a hopper waits after a cancelled event, rather than trying its next slot at once.
    pub hopper_waits: bool,
}

impl InventoryMoveItemEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        source: (BlockPos, Option<Arc<dyn EntityBase>>),
        target: (BlockPos, Option<Arc<dyn EntityBase>>),
        item: ItemStack,
        is_pushed: bool,
    ) -> Self {
        let (source_pos, source_entity) = source;
        let (target_pos, target_entity) = target;
        Self {
            world,
            source_pos,
            source_entity,
            target_pos,
            target_entity,
            item,
            is_pushed,
            hopper_waits: false,
            cancelled: false,
        }
    }
}
