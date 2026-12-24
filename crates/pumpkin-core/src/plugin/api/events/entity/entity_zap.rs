use std::sync::Arc;

use crate::entity::EntityBase;
use pumpkin_macros::{Event, cancellable};

/// An event that occurs when lightning turns an entity other than a pig into another one.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityZapEvent {
    /// The ID of the original entity.
    pub entity_id: i32,
    /// Lightning bolt entity ID.
    pub lightning_id: i32,
    /// The new entity, which isn't in the world yet.
    pub new_entity: Arc<dyn EntityBase>,
}
