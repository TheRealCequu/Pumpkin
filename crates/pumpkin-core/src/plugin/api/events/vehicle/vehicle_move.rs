use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;

/// An event that occurs when a vehicle moves.
#[cancellable]
#[derive(Event, Clone)]
pub struct VehicleMoveEvent {
    /// The ID of the vehicle entity.
    pub vehicle_id: i32,
    /// Starting position.
    pub from: Vector3<f64>,
    /// Target position.
    pub to: Vector3<f64>,
    /// Yaw and pitch at the start.
    pub from_rotation: (f32, f32),
    /// Yaw and pitch at the target.
    pub to_rotation: (f32, f32),
}

impl VehicleMoveEvent {
    #[must_use]
    pub const fn new(vehicle_id: i32, from: Vector3<f64>, to: Vector3<f64>) -> Self {
        Self {
            vehicle_id,
            from,
            to,
            from_rotation: (0.0, 0.0),
            to_rotation: (0.0, 0.0),
            cancelled: false,
        }
    }
}
