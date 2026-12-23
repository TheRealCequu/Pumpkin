use crate::entity::EntityBase;
use pumpkin_data::damage::DamageType;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a vehicle takes damage.
#[cancellable]
#[derive(Event, Clone)]
pub struct VehicleDamageEvent {
    /// The ID of the vehicle entity.
    pub vehicle_id: i32,
    /// The damage amount.
    pub damage: f32,
    /// What hit the vehicle, for example an arrow.
    pub attacker_id: Option<i32>,
    /// Who is behind that, for example the shooter.
    pub causing_entity: Option<Arc<dyn EntityBase>>,
    pub damage_type: Option<DamageType>,
}
