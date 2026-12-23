use pumpkin_macros::{Event, cancellable};
use pumpkin_util::text::TextComponent;
use std::sync::Arc;

use crate::entity::player::Player;

use super::PlayerEvent;

/// An event that occurs when a player sends a chat message.
///
/// This event contains information about the sender, message, and recipients.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerChatEvent {
    /// The player who sent the message.
    pub player: Arc<Player>,

    /// The message being sent.
    pub message: String,

    /// The recipients of the message. If empty, the message is broadcasted to all players.
    pub recipients: Vec<Arc<Player>>,

    /// The optional 256-byte cryptographic signature of the message.
    pub signature: Option<Vec<u8>>,

    /// What every recipient gets, if a handler has formatted the message itself. Then it does
    /// not go to anybody else.
    pub deliveries: Option<Vec<ChatDelivery>>,
}

/// A chat message as one player gets it.
#[derive(Clone)]
pub struct ChatDelivery {
    pub recipient: Arc<Player>,

    /// The text instead of the message itself.
    pub content: Option<TextComponent>,

    /// One of the constants in [`pumpkin_data::world`], such as `CHAT` or `RAW`.
    pub chat_type: u8,

    pub sender_name: TextComponent,

    pub target_name: Option<TextComponent>,
}

impl PlayerChatEvent {
    /// Creates a new instance of `PlayerChatEvent`.
    ///
    /// # Arguments
    /// - `player`: A reference to the player sending the message.
    /// - `message`: The message being sent.
    /// - `recipients`: The recipients of the message. If empty, the message is broadcasted to all players.
    /// - `signature`: The optional cryptographic signature of the message.
    ///
    /// # Returns
    /// A new instance of `PlayerChatEvent`.
    pub const fn new(
        player: Arc<Player>,
        message: String,
        recipients: Vec<Arc<Player>>,
        signature: Option<Vec<u8>>,
    ) -> Self {
        Self {
            player,
            message,
            recipients,
            signature,
            deliveries: None,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerChatEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
