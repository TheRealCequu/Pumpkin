use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};

use crate::{
    entity::EntityBase,
    world::{World, explosion::BlockInteraction},
};

/// An event that occurs when an entity explodes.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityExplodeEvent {
    pub world: Arc<World>,

    /// The ID of the exploding entity.
    pub entity_id: i32,

    /// The exploding entity. It may have left the world already.
    pub entity: Option<Arc<dyn EntityBase>>,

    /// The position where the explosion occurred.
    pub position: Vector3<f64>,

    /// The part of the destroyed blocks that drops.
    pub yield_rate: f32,

    /// The list of block positions affected by the explosion.
    pub affected_blocks: Vec<BlockPos>,

    /// What the explosion does to the blocks.
    pub interaction: BlockInteraction,
}

impl EntityExplodeEvent {
    #[must_use]
    pub fn new(
        world: Arc<World>,
        entity_id: i32,
        entity: Option<Arc<dyn EntityBase>>,
        position: Vector3<f64>,
        yield_rate: f32,
        affected_blocks: Vec<BlockPos>,
        interaction: BlockInteraction,
    ) -> Self {
        Self {
            world,
            entity_id,
            entity,
            position,
            yield_rate,
            affected_blocks,
            interaction,
            cancelled: false,
        }
    }
}
