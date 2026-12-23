use pumpkin_data::damage::DamageType;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

use super::HangingBreakCause;
use crate::entity::EntityBase;

/// An event that occurs when a hanging entity is broken by another entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct HangingBreakByEntityEvent {
    /// The hanging entity that was broken.
    pub entity: Arc<dyn EntityBase>,
    /// The entity that hit it, for example an arrow or a TNT.
    pub remover: Arc<dyn EntityBase>,
    /// The entity behind the hit, for example the shooter of the arrow.
    pub causing_entity: Option<Arc<dyn EntityBase>>,
    pub cause: HangingBreakCause,
    /// The damage that broke it, if it was damage.
    pub damage_type: Option<DamageType>,
}
