use std::sync::Arc;

use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::entity::{EntityBase, projectile::ProjectileHit};

/// What a thrown potion hit.
#[derive(Clone)]
pub enum SplashHit {
    Block(BlockPos, BlockDirection),
    Entity(Arc<dyn EntityBase>),
}

impl From<&ProjectileHit> for SplashHit {
    fn from(hit: &ProjectileHit) -> Self {
        match hit {
            ProjectileHit::Block { pos, face, .. } => Self::Block(*pos, *face),
            ProjectileHit::Entity { entity, .. } => Self::Entity(Arc::clone(entity)),
        }
    }
}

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
    /// The part of the effects that each of them gets, from 0 to 1.
    pub intensities: Vec<f64>,
    /// What the potion hit.
    pub hit: Option<SplashHit>,
}

impl PotionSplashEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        location: BlockPos,
        potion_item: String,
        affected_entities: Vec<i32>,
        intensities: Vec<f64>,
        hit: Option<SplashHit>,
    ) -> Self {
        Self {
            entity_id,
            location,
            potion_item,
            affected_entities,
            intensities,
            hit,
            cancelled: false,
        }
    }
}
