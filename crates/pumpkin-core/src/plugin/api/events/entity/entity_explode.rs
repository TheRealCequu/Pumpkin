use std::sync::Arc;

use pumpkin_data::entity::EntityType;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use uuid::Uuid;

use crate::entity::Entity;
use crate::world::{BlockInteraction, World};

/// An event that occurs when an entity explodes.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityExplodeEvent {
    pub world: Arc<World>,

    /// The ID of the exploding entity.
    pub entity_id: i32,

    /// Its unique id and its kind. The entity may be gone from the world already.
    pub entity_uuid: Uuid,
    pub entity_type: &'static EntityType,

    /// The position where the explosion occurred.
    pub position: Vector3<f64>,

    /// The part of the destroyed blocks that drops.
    pub yield_rate: f32,

    /// The list of block positions affected by the explosion.
    pub affected_blocks: Vec<BlockPos>,

    /// What happens to the blocks.
    pub interaction: BlockInteraction,
}

impl EntityExplodeEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        entity: &Entity,
        position: Vector3<f64>,
        yield_rate: f32,
        affected_blocks: Vec<BlockPos>,
        interaction: BlockInteraction,
    ) -> Self {
        Self {
            world,
            entity_id: entity.entity_id,
            entity_uuid: entity.entity_uuid,
            entity_type: entity.entity_type,
            position,
            yield_rate,
            affected_blocks,
            interaction,
            cancelled: false,
        }
    }
}
