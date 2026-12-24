use pumpkin_data::{BlockStateId, item_stack::ItemStack};
use pumpkin_macros::{Event, cancellable};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

use crate::{
    entity::{EntityBase, player::Player},
    world::World,
};

/// An event that occurs when a block drops items into the world.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockDropItemEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    /// Who has broken the block. All of its items are in one event then, even if there are none.
    pub player: Option<Arc<Player>>,
    pub items: Vec<ItemStack>,
    /// What the block was, if a player has broken it.
    pub broken_state: Option<BlockStateId>,
    /// What the block entity of the broken block had saved.
    pub broken_entity: Option<NbtCompound>,
    /// What will appear for each of the items if a player has broken the block. The stacks in
    /// `items` count.
    pub entities: Vec<Arc<dyn EntityBase>>,
}

impl BlockDropItemEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        player: Option<Arc<Player>>,
        items: Vec<ItemStack>,
    ) -> Self {
        Self {
            block_pos,
            world,
            player,
            items,
            broken_state: None,
            broken_entity: None,
            entities: Vec::new(),
            cancelled: false,
        }
    }
}
