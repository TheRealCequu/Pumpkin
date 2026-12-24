use crate::entity::EntityBase;
use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when a projectile hits an entity or block.
#[cancellable]
#[derive(Event, Clone)]
pub struct ProjectileHitEvent {
    /// The ID of the projectile entity.
    pub entity_id: i32,
    /// Hit position.
    pub hit_position: Vector3<f64>,
    /// ID of hit entity if applicable.
    pub hit_entity_id: Option<i32>,
    /// The entity that is hit.
    pub hit_entity: Option<Arc<dyn EntityBase>>,
    /// The block that is hit and the side of it.
    pub hit_block: Option<(BlockPos, BlockDirection)>,
}

impl ProjectileHitEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        hit_position: Vector3<f64>,
        hit_entity_id: Option<i32>,
    ) -> Self {
        Self {
            entity_id,
            hit_position,
            hit_entity_id,
            hit_entity: None,
            hit_block: None,
            cancelled: false,
        }
    }
}
