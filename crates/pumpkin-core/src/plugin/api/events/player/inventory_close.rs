use std::sync::Arc;

use crate::entity::player::Player;
use pumpkin_data::screen::WindowType;
use pumpkin_macros::Event;

use super::PlayerEvent;

/// Why the inventory of a player is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InventoryCloseReason {
    #[default]
    Unknown,
    /// The block or entity is gone or too far away.
    CantUse,
    /// Another inventory opens.
    OpenNew,
    Player,
    Disconnect,
    Death,
    Plugin,
}

/// Event that is triggered before a player closes an inventory. Its items are still there.
#[derive(Event, Clone)]
pub struct InventoryCloseEvent {
    /// The player who closed the inventory.
    pub player: Arc<Player>,

    /// The window type of the inventory that was closed.
    pub window_type: Option<WindowType>,

    pub reason: InventoryCloseReason,
}

impl InventoryCloseEvent {
    /// Creates a new instance of `InventoryCloseEvent`.
    ///
    /// # Arguments
    ///
    /// - `player`: A reference-counted pointer to the player who triggered the event.
    /// - `window_type`: The window type of the inventory.
    /// - `reason`: Why it is closed.
    ///
    /// # Returns
    ///
    /// A new `InventoryCloseEvent` instance with the specified data.
    pub fn new(
        player: &Arc<Player>,
        window_type: Option<WindowType>,
        reason: InventoryCloseReason,
    ) -> Self {
        Self {
            player: Arc::clone(player),
            window_type,
            reason,
        }
    }
}

impl PlayerEvent for InventoryCloseEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
