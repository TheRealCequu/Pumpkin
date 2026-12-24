use super::PlayerEvent;
use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player clicks a recipe in the recipe book.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerRecipeBookClickEvent {
    /// The player.
    pub player: Arc<Player>,
    /// Its name, or `display_` and the number of the client if the server does not know the name.
    pub recipe_id: String,
    /// Whether Shift was held (craft max).
    pub make_all: bool,
    /// An item that fits for each slot of the grid, row by row.
    pub grid: Vec<ItemStack>,
}

impl PlayerRecipeBookClickEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, recipe_id: String, make_all: bool) -> Self {
        Self {
            player,
            recipe_id,
            make_all,
            grid: Vec::new(),
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerRecipeBookClickEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
