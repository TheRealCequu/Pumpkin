use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;
use std::sync::Arc;

/// An event that occurs when a player has finished eating or drinking, before it has an effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerItemConsumeEvent {
    /// The player consuming the item.
    pub player: Arc<Player>,

    /// The registry name of the item being consumed.
    pub item_name: String,

    /// The item being consumed. Another one takes effect in its place.
    pub item: ItemStack,

    /// The hand that holds the item.
    pub hand: Hand,

    /// What the hand holds afterwards, if a listener decides that.
    pub replacement: Option<ItemStack>,
}

impl PlayerItemConsumeEvent {
    #[must_use]
    pub fn new(player: Arc<Player>, item: ItemStack, hand: Hand) -> Self {
        Self {
            player,
            item_name: item.item.registry_key.to_string(),
            item,
            hand,
            replacement: None,
            cancelled: false,
        }
    }
}
