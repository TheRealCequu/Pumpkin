use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player has dragged items across several slots, before they get them.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryDragEvent {
    /// The player dragging items.
    pub player: Arc<Player>,
    /// Each slot gets a single item.
    pub single_items: bool,
    pub old_cursor: ItemStack,
    /// What stays on the cursor. Listeners may change it.
    pub cursor: ItemStack,
    /// The slots of the window with what they hold afterwards.
    pub slots: Vec<(usize, ItemStack)>,
}

impl InventoryDragEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        single_items: bool,
        old_cursor: ItemStack,
        cursor: ItemStack,
        slots: Vec<(usize, ItemStack)>,
    ) -> Self {
        Self {
            player,
            single_items,
            old_cursor,
            cursor,
            slots,
            cancelled: false,
        }
    }
}
