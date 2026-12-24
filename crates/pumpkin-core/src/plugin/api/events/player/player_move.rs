use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

use crate::{entity::player::Player, world::World};

use super::PlayerEvent;

/// An event that occurs when a player moves.
///
/// If the event is cancelled, the player goes back to `from`. While they steer a vehicle, all
/// positions are those of the vehicle.
///
/// This event contains information about the player, the position from which the player moved, and the position to which the player moved.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerMoveEvent {
    /// The player who moved.
    pub player: Arc<Player>,

    /// The position from which the player moved.
    pub from: Vector3<f64>,

    /// The position to which the player moved.
    pub to: Vector3<f64>,

    /// The world of `to`, the one of the player unless a listener wants another.
    pub to_world: Arc<World>,

    /// Yaw and pitch before the move.
    pub from_look: (f32, f32),

    /// Yaw and pitch after the move. A listener that changes them or `to` teleports the player.
    pub to_look: (f32, f32),
}

impl PlayerMoveEvent {
    /// Creates a new instance of `PlayerMoveEvent`.
    ///
    /// # Arguments
    /// - `player`: A reference to the player who moved.
    /// - `from`: The position from which the player moved.
    /// - `to`: The position to which the player moved.
    /// - `from_look`, `to_look`: Yaw and pitch before and after the move.
    ///
    /// # Returns
    /// A new instance of `PlayerMoveEvent`.
    pub fn new(
        player: Arc<Player>,
        from: Vector3<f64>,
        to: Vector3<f64>,
        from_look: (f32, f32),
        to_look: (f32, f32),
    ) -> Self {
        Self {
            to_world: player.world(),
            player,
            from,
            to,
            from_look,
            to_look,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerMoveEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
