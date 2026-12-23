//! Inventories, ender chests and equipment.

use crate::proto::patchbukkit::{common, itemstack};

not_connected! {
    open_ender_chest(common::Uuid) -> ();
    update_inventory(common::Uuid) -> ();
    get_player_inventory(common::Uuid) -> itemstack::GetPlayerInventoryResponse;
    set_player_inventory_slot(itemstack::SetPlayerInventorySlotRequest) -> ();
    set_player_selected_slot(itemstack::SetPlayerSelectedSlotRequest) -> ();
    set_player_equipment(itemstack::SetPlayerEquipmentRequest) -> ();
    clear_player_inventory(common::Uuid) -> ();
    get_entity_equipment(common::Uuid) -> itemstack::GetEntityEquipmentResponse;
    get_player_ender_chest(common::Uuid) -> itemstack::GetPlayerEnderChestResponse;
    set_player_ender_chest_slot(itemstack::SetPlayerEnderChestSlotRequest) -> ();
    clear_player_ender_chest(common::Uuid) -> ();
}
