use crate::entity::player::Player;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::Event;
use std::sync::Arc;

/// An event that occurs when the open menu of a player has worked out a result: a crafting grid,
/// an anvil, a grindstone, a smithing table, a stonecutter, a loom or a cartography table.
#[derive(Event, Clone)]
pub struct MenuResultEvent {
    pub player: Arc<Player>,
    /// What the player can take. Listeners may change it, and it stays until the items in the menu
    /// change.
    pub result: ItemStack,
    /// The levels that an anvil takes. Listeners may change them.
    pub repair_cost: i32,
    /// The name that the player gives the item in an anvil.
    pub item_name: Option<String>,
}

impl MenuResultEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        result: ItemStack,
        repair_cost: i32,
        item_name: Option<String>,
    ) -> Self {
        Self {
            player,
            result,
            repair_cost,
            item_name,
        }
    }
}
