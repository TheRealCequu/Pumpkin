use std::sync::Arc;

use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::entity::EntityBase;

/// An event that occurs when an experience bottle breaks.
#[cancellable]
#[derive(Event, Clone)]
pub struct ExpBottleEvent {
    /// Bottle entity ID.
    pub entity_id: i32,
    /// Experience amount.
    pub experience: i32,
    /// Location of the bottle break.
    pub location: BlockPos,
    /// Whether to show the particle effect.
    pub show_effect: bool,
    /// What the bottle hit, if it was an entity.
    pub hit_entity: Option<Arc<dyn EntityBase>>,
    /// The block that the bottle hit and the side of it.
    pub hit_block: Option<(BlockPos, BlockDirection)>,
}

impl ExpBottleEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        experience: i32,
        location: BlockPos,
        show_effect: bool,
    ) -> Self {
        Self {
            entity_id,
            experience,
            location,
            show_effect,
            hit_entity: None,
            hit_block: None,
            cancelled: false,
        }
    }
}
