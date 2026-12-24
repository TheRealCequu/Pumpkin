use std::sync::Arc;

use pumpkin_data::{Block, BlockStateId};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::{math::position::BlockPos, resource_location::ToResourceLocation};

use crate::entity::EntityBase;

/// An event that occurs when an entity changes a block in the world.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityChangeBlockEvent {
    /// The ID of the entity.
    pub entity_id: i32,
    /// The entity. A block that begins to fall is not in the world yet.
    pub entity: Option<Arc<dyn EntityBase>>,
    /// Position of the block.
    pub block_pos: BlockPos,
    /// The new block state identifier.
    pub new_block: String,
    pub new_state_id: BlockStateId,
}

impl EntityChangeBlockEvent {
    #[must_use]
    pub fn new(
        entity_id: i32,
        entity: Option<Arc<dyn EntityBase>>,
        block_pos: BlockPos,
        new_state_id: BlockStateId,
    ) -> Self {
        Self {
            entity_id,
            entity,
            block_pos,
            new_block: Block::from_state_id(new_state_id).to_resource_location(),
            new_state_id,
            cancelled: false,
        }
    }
}
