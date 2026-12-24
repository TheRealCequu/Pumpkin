use std::sync::Arc;

use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};

/// An event that occurs when an entity's food level changes.
#[cancellable]
#[derive(Event, Clone)]
pub struct FoodLevelChangeEvent {
    /// Entity ID.
    pub entity_id: i32,
    /// The new food level.
    pub food_level: u8,
    /// The item that was eaten, if that is the reason.
    pub item: Option<ItemStack>,
    /// The entity, if it is a player.
    pub player: Option<Arc<Player>>,
}

impl FoodLevelChangeEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        food_level: u8,
        item: Option<ItemStack>,
        player: Option<Arc<Player>>,
    ) -> Self {
        Self {
            entity_id,
            food_level,
            item,
            player,
            cancelled: false,
        }
    }
}
