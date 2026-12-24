use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

use crate::{entity::EntityBase, world::World};

/// An event that occurs when a dispenser shears an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockShearEntityEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub target: Arc<dyn EntityBase>,
    pub item: ItemStack,
    /// What the entity drops. A listener may change it.
    pub drops: Vec<ItemStack>,
}

impl BlockShearEntityEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        target: Arc<dyn EntityBase>,
        item: ItemStack,
        drops: Vec<ItemStack>,
    ) -> Self {
        Self {
            block_pos,
            world,
            target,
            item,
            drops,
            cancelled: false,
        }
    }
}
