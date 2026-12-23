use crate::entity::EntityBase;
use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::collections::HashMap;
use std::sync::Arc;

/// An event that occurs when a splash potion impacts and applies effects.
#[cancellable]
#[derive(Event, Clone)]
pub struct PotionSplashEvent {
    /// Potion entity ID.
    pub entity_id: i32,
    /// Splash location.
    pub location: BlockPos,
    /// Potion item name.
    pub potion_item: String,
    /// Affected entity IDs.
    pub affected_entities: Vec<i32>,
    /// How strong the potion works on each of the affected entities, from 0 to 1. Entities that
    /// are missing here get nothing.
    pub intensities: HashMap<i32, f64>,
    /// The entity the potion hit.
    pub hit_entity: Option<Arc<dyn EntityBase>>,
    /// The block the potion hit and the side of it.
    pub hit_block: Option<(BlockPos, BlockDirection)>,
}

impl PotionSplashEvent {
    #[must_use]
    pub fn new(
        entity_id: i32,
        location: BlockPos,
        potion_item: String,
        affected_entities: Vec<i32>,
    ) -> Self {
        Self {
            entity_id,
            location,
            potion_item,
            affected_entities,
            intensities: HashMap::new(),
            hit_entity: None,
            hit_block: None,
            cancelled: false,
        }
    }
}
