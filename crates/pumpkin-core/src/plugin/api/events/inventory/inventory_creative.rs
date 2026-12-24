use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a creative mode player sets an inventory slot.
#[cancellable]
#[derive(Event, Clone)]
pub struct InventoryCreativeEvent {
    /// The player taking creative action.
    pub player: Arc<Player>,

    /// The target slot index.
    pub slot: i16,

    /// The item ID set into the slot.
    pub item_id: String,

    /// The item count set.
    pub item_count: u8,

    /// The item with its components. Listeners may change it.
    pub item: ItemStack,
}

impl InventoryCreativeEvent {
    #[must_use]
    pub fn new(player: Arc<Player>, slot: i16, item: ItemStack) -> Self {
        Self {
            player,
            slot,
            item_id: item.item.registry_key.to_string(),
            item_count: item.item_count,
            item,
            cancelled: false,
        }
    }
}
