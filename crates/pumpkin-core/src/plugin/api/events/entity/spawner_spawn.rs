use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::entity::EntityBase;

/// An event that occurs when a monster spawner spawns an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct SpawnerSpawnEvent {
    /// Spawned entity ID.
    pub entity_id: i32,
    /// Spawner block position.
    pub spawner_pos: BlockPos,
    /// The entity itself. No world has it yet.
    pub entity: Option<Arc<dyn EntityBase>>,
}

impl SpawnerSpawnEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        spawner_pos: BlockPos,
        entity: Option<Arc<dyn EntityBase>>,
    ) -> Self {
        Self {
            entity_id,
            spawner_pos,
            entity,
            cancelled: false,
        }
    }
}
