use crate::entity::EntityBase;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a pig is struck by lightning and transforms.
#[cancellable]
#[derive(Event, Clone)]
pub struct PigZapEvent {
    /// Pig entity ID.
    pub entity_id: i32,
    /// Lightning bolt entity ID.
    pub lightning_id: i32,
    /// Resulting pig zombie entity ID.
    pub pig_zombie_id: i32,
    /// The entity the pig turns into, which isn't in the world yet.
    pub pig_zombie: Option<Arc<dyn EntityBase>>,
}

impl PigZapEvent {
    #[must_use]
    pub const fn new(entity_id: i32, lightning_id: i32, pig_zombie_id: i32) -> Self {
        Self {
            entity_id,
            lightning_id,
            pig_zombie_id,
            pig_zombie: None,
            cancelled: false,
        }
    }
}
