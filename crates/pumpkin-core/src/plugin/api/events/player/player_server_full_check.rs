use pumpkin_macros::{Event, cancellable};
use pumpkin_util::text::TextComponent;
use uuid::Uuid;

/// An event that occurs when somebody joins, after the server looked for a free place.
///
/// It starts cancelled if there is none. Plugins can let players in all the same.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerServerFullCheckEvent {
    pub player_uuid: Uuid,

    pub player_name: String,

    /// The message for a player that may not join.
    pub kick_message: TextComponent,
}
