use pumpkin_data::damage::DamageType;
use pumpkin_macros::{Event, cancellable};

/// An event that occurs when a vehicle is destroyed.
#[cancellable]
#[derive(Event, Clone)]
pub struct VehicleDestroyEvent {
    /// The ID of the vehicle entity.
    pub vehicle_id: i32,
    /// What hit the vehicle, for example an arrow.
    pub attacker_id: Option<i32>,
    /// ID of the entity behind the attacker, such as the shooter of an arrow.
    pub cause_id: Option<i32>,
    /// `None` if the vehicle does not know it.
    pub damage_type: Option<DamageType>,
}

impl VehicleDestroyEvent {
    #[must_use]
    pub const fn new(
        vehicle_id: i32,
        attacker_id: Option<i32>,
        cause_id: Option<i32>,
        damage_type: Option<DamageType>,
    ) -> Self {
        Self {
            vehicle_id,
            attacker_id,
            cause_id,
            damage_type,
            cancelled: false,
        }
    }
}
