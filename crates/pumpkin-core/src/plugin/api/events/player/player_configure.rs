use std::net::SocketAddr;

use pumpkin_macros::Event;
use pumpkin_util::text::TextComponent;
use uuid::Uuid;

use crate::net::PlayerConfig;

/// An event that occurs when a client has its registries and is about to enter the game.
#[derive(Event, Clone)]
pub struct PlayerConfigureEvent {
    pub player_uuid: Uuid,

    pub player_name: String,

    pub address: SocketAddr,

    /// The host and the port that the client connected to.
    pub server_address: (String, u16),

    /// The settings of the client.
    pub config: PlayerConfig,

    /// The message for a player that may not join.
    pub kick_message: Option<TextComponent>,
}
