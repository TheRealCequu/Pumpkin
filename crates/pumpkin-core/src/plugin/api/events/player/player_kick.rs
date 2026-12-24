use crate::{entity::player::Player, net::DisconnectReason, world::World};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::text::TextComponent;
use std::sync::Arc;

/// An event that occurs when a player is kicked from the server.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerKickEvent {
    /// The player being kicked.
    pub player: Arc<Player>,

    /// The reason for the kick, without its style.
    pub reason: String,

    /// What the kicked player reads.
    pub message: TextComponent,

    /// What the others read once the player is gone.
    pub leave_message: TextComponent,

    /// What the player is kicked for.
    pub cause: DisconnectReason,
}

impl PlayerKickEvent {
    #[must_use]
    pub fn new(player: Arc<Player>, message: TextComponent, cause: DisconnectReason) -> Self {
        Self {
            reason: message.clone().to_pretty_console(),
            leave_message: World::leave_message(&player),
            player,
            message,
            cause,
            cancelled: false,
        }
    }
}
