use std::sync::Arc;

use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::world::World;

/// A container that items go into or come out of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemContainer {
    /// The block of the container, one half of a double chest, or the block that the entity is in.
    pub position: BlockPos,

    /// The minecart or boat that is the container, `None` if it is the block.
    pub entity_id: Option<i32>,
}

impl From<BlockPos> for ItemContainer {
    fn from(position: BlockPos) -> Self {
        Self {
            position,
            entity_id: None,
        }
    }
}

/// An event that occurs when an item is moved between inventories.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryMoveItemEvent {
    pub world: Arc<World>,

    /// The source inventory position.
    pub source_pos: BlockPos,

    /// The entity that is the source, `None` if it is the block.
    pub source_entity_id: Option<i32>,

    /// The destination inventory position.
    pub target_pos: BlockPos,

    /// The entity that is the destination, `None` if it is the block.
    pub target_entity_id: Option<i32>,

    /// Whether the source pushes the item. If not, the destination pulls it.
    pub source_is_initiator: bool,

    /// The registry key of the item that the source gives.
    pub item_id: String,

    /// The quantity of item that the source gives.
    pub item_amount: u32,

    /// What the destination gets. A plugin may put something else here.
    pub item: ItemStack,
}

impl InventoryMoveItemEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        source: ItemContainer,
        target: ItemContainer,
        source_is_initiator: bool,
        item: ItemStack,
    ) -> Self {
        Self {
            world,
            source_pos: source.position,
            source_entity_id: source.entity_id,
            target_pos: target.position,
            target_entity_id: target.entity_id,
            source_is_initiator,
            item_id: item.item.registry_key.to_string(),
            item_amount: u32::from(item.item_count),
            item,
            cancelled: false,
        }
    }
}
