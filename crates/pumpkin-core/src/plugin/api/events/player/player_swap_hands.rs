use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player swaps items between main hand and offhand.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerSwapHandItemsEvent {
    /// The player swapping hand items.
    pub player: Arc<Player>,
    /// What comes into the main hand.
    pub main_hand_item: ItemStack,
    /// What comes into the offhand.
    pub off_hand_item: ItemStack,
}

impl PlayerSwapHandItemsEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        main_hand_item: ItemStack,
        off_hand_item: ItemStack,
    ) -> Self {
        Self {
            player,
            main_hand_item,
            off_hand_item,
            cancelled: false,
        }
    }
}
