use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

/// What sets an entity on fire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombustedBy {
    Block(BlockPos),
    /// The ID of the entity.
    Entity(i32),
}

/// An event that occurs when an entity catches fire.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityCombustEvent {
    /// The ID of the entity that caught fire.
    pub entity_id: i32,

    /// The duration in seconds the entity will burn.
    pub duration_secs: f32,

    /// What sets it on fire, if it is known.
    pub by: Option<CombustedBy>,
}

impl EntityCombustEvent {
    #[must_use]
    pub const fn new(entity_id: i32, duration_secs: f32) -> Self {
        Self {
            entity_id,
            duration_secs,
            by: None,
            cancelled: false,
        }
    }
}
