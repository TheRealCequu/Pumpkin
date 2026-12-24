use pumpkin_data::{BlockStateId, item_stack::ItemStack};
use pumpkin_macros::{Event, cancellable};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use std::sync::Arc;

use crate::{entity::player::Player, world::World};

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
    /// Where the items appear, in their order, if a player has broken the block.
    pub positions: Vec<Vector3<f64>>,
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
            positions: Vec::new(),
            cancelled: false,
        }
    }
}
