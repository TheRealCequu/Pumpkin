use std::sync::Arc;

use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};

use super::PlayerEvent;
use crate::entity::{EntityBase, player::Player};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemFrameChangeAction {
    Place,
    Remove,
    Rotate,
}

/// An event that occurs when a player puts an item into an item frame, turns it or takes it out.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerItemFrameChangeEvent {
    pub player: Arc<Player>,
    pub frame: Arc<dyn EntityBase>,
    /// The item that is put in, turned or taken out. A listener may change it.
    pub item: ItemStack,
    pub action: ItemFrameChangeAction,
}

impl PlayerEvent for PlayerItemFrameChangeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
