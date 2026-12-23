use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use super::potion_splash::SplashHit;
use crate::entity::EntityBase;

/// An event that occurs when a lingering potion splashes.
#[cancellable]
#[derive(Event, Clone)]
pub struct LingeringPotionSplashEvent {
    /// Potion entity ID.
    pub entity_id: i32,
    /// Location of the splash.
    pub location: BlockPos,
    /// Potion item name.
    pub potion_item: String,
    /// What the potion hit.
    pub hit: Option<SplashHit>,
    /// The cloud that it leaves. No world has it yet.
    pub cloud: Option<Arc<dyn EntityBase>>,
}

impl LingeringPotionSplashEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        location: BlockPos,
        potion_item: String,
        hit: Option<SplashHit>,
        cloud: Option<Arc<dyn EntityBase>>,
    ) -> Self {
        Self {
            entity_id,
            location,
            potion_item,
            hit,
            cloud,
            cancelled: false,
        }
    }
}
