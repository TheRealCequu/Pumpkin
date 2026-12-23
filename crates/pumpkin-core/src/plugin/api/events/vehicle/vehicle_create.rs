use crate::entity::EntityBase;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs before a boat or minecart is added to the world.
#[cancellable]
#[derive(Event, Clone)]
pub struct VehicleCreateEvent {
    /// The ID of the vehicle entity.
    pub vehicle_id: i32,
    /// The vehicle, which is not in the world yet.
    pub vehicle: Option<Arc<dyn EntityBase>>,
}
