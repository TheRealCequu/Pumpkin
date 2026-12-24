use pumpkin_data::damage::DamageType;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

use crate::entity::EntityBase;

/// Why a hanging entity breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HangingBreakCause {
    /// An entity hit it.
    Entity,
    /// An explosion hit it.
    Explosion,
    /// A block or another hanging entity is in its place.
    Obstruction,
    /// What it hung on is gone.
    Physics,
    /// Any other damage.
    Default,
}

/// An event that occurs when a hanging entity (item frame, painting or leash knot) is broken.
///
/// It is fired for every break. A [`HangingBreakByEntityEvent`] follows when there is a remover.
///
/// [`HangingBreakByEntityEvent`]: super::HangingBreakByEntityEvent
#[cancellable]
#[derive(Event, Clone)]
pub struct HangingBreakEvent {
    /// The hanging entity that was broken.
    pub entity: Arc<dyn EntityBase>,
    /// The entity that hit it, for example an arrow or a TNT.
    pub remover: Option<Arc<dyn EntityBase>>,
    /// The entity behind the hit, for example the shooter of the arrow.
    pub causing_entity: Option<Arc<dyn EntityBase>>,
    pub cause: HangingBreakCause,
    /// The damage that broke it, if it was damage.
    pub damage_type: Option<DamageType>,
}

impl HangingBreakEvent {
    #[must_use]
    pub const fn new(
        entity: Arc<dyn EntityBase>,
        remover: Option<Arc<dyn EntityBase>>,
        cause: HangingBreakCause,
    ) -> Self {
        Self {
            entity,
            remover,
            causing_entity: None,
            cause,
            damage_type: None,
            cancelled: false,
        }
    }
}
