use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};

use crate::entity::{EntityBase, player::Player};

/// An event that occurs each time a player touches an item that can be picked up, even without
/// room for it.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerAttemptPickupItemEvent {
    /// The player that touches the item.
    pub player: Arc<Player>,

    /// The item that lies there.
    pub item: Arc<dyn EntityBase>,

    /// How many of the stack the player has no room for.
    pub remaining: u8,
}

impl PlayerAttemptPickupItemEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item: Arc<dyn EntityBase>, remaining: u8) -> Self {
        Self {
            player,
            item,
            remaining,
            cancelled: false,
        }
    }
}
