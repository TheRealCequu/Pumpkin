use crate::world::World;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

/// Where a lightning bolt comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightningCause {
    Command,
    /// From a plugin.
    Custom,
    Spawner,
    Trident,
    /// A skeleton horse trap.
    Trap,
    Weather,
    Enchantment,
    Unknown,
}

/// An event that occurs when a lightning bolt strikes in a world.
#[cancellable]
#[derive(Event, Clone)]
pub struct LightningStrikeEvent {
    pub world: Arc<World>,

    pub cause: LightningCause,

    /// The location of the strike.
    pub position: Vector3<f64>,

    /// Whether this strike was spawned by an effect.
    pub is_effect: bool,
}

impl LightningStrikeEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        position: Vector3<f64>,
        is_effect: bool,
        cause: LightningCause,
    ) -> Self {
        Self {
            world,
            cause,
            position,
            is_effect,
            cancelled: false,
        }
    }
}
