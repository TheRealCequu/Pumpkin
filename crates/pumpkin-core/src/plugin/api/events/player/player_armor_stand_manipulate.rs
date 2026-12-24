use pumpkin_data::{data_component_impl::EquipmentSlot, item_stack::ItemStack};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;
use std::sync::Arc;

use super::PlayerEvent;
use crate::entity::player::Player;

/// An event that occurs when a player manipulates an armor stand.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerArmorStandManipulateEvent {
    /// The player manipulating the armor stand.
    pub player: Arc<Player>,

    /// The ID of the armor stand entity.
    pub armor_stand_id: i32,

    /// The index of `equipment_slot`.
    pub slot: u8,

    pub equipment_slot: EquipmentSlot,

    /// The hand it is done with.
    pub hand: Hand,

    /// What the player holds, which goes to the armor stand.
    pub player_item: ItemStack,

    /// What the player gets for it.
    pub armor_stand_item: ItemStack,
}

impl PlayerEvent for PlayerArmorStandManipulateEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
