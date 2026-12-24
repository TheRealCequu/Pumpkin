use crate::entity::{EntityBase, player::Player};
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player drops an item.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerDropItemEvent {
    /// The player dropping the item.
    pub player: Arc<Player>,

    /// The registry name of the dropped item.
    pub item_name: String,

    /// The stack count of dropped items.
    pub count: u8,

    /// The item as it will lie there. No world has it yet, and it has left the inventory already.
    pub item: Option<Arc<dyn EntityBase>>,
}

impl PlayerDropItemEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item_name: String, count: u8) -> Self {
        Self {
            player,
            item_name,
            count,
            item: None,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn with_item(mut self, item: Arc<dyn EntityBase>) -> Self {
        self.item = Some(item);
        self
    }
}
