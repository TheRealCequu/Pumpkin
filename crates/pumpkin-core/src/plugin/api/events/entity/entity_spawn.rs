use super::creature_spawn::CreatureSpawnReason;
use crate::{entity::EntityBase, world::World};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when an entity is spawned into a world.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntitySpawnEvent {
    /// The ID of the spawned entity.
    pub entity_id: i32,

    /// The registry name of the entity type.
    pub entity_type: String,

    /// The position where the entity is spawned.
    pub position: Vector3<f64>,

    /// The world in which the entity is spawned.
    pub world: Arc<World>,

    /// The entity itself, which no world has yet.
    pub entity: Option<Arc<dyn EntityBase>>,

    /// [`CreatureSpawnReason::Default`] for most of what is no creature.
    pub reason: CreatureSpawnReason,
}

impl EntitySpawnEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        entity_type: String,
        position: Vector3<f64>,
        world: Arc<World>,
    ) -> Self {
        Self {
            entity_id,
            entity_type,
            position,
            world,
            entity: None,
            reason: CreatureSpawnReason::Default,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn with_entity(mut self, entity: Arc<dyn EntityBase>, reason: CreatureSpawnReason) -> Self {
        self.entity = Some(entity);
        self.reason = reason;
        self
    }
}
