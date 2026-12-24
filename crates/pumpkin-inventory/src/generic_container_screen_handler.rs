//! Generic container screen handler.
//!
//! This module provides a generic screen handler for simple containers like:
//! - Chests (single, double, ender chest)
//! - Hoppers
//! - Dispensers/Droppers
//! - Barrels
//!
//! These containers have a simple grid layout with no special behaviors
//! (no smelting, no crafting, just item storage).

use std::{any::Any, sync::Arc};

use crate::inventory::Inventory;
use pumpkin_data::{item_stack::ItemStack, screen::WindowType};

use crate::{
    player::player_inventory::PlayerInventory,
    screen_handler::{InventoryPlayer, ScreenHandler, ScreenHandlerBehaviour, ScreenProperty},
    slot::{NormalSlot, ShulkerBoxSlot, Slot},
    window_property::PropertyDelegate,
};

/// Creates a generic 9x3 container (single chest).
///
/// Used for single chests, ender chests, and similar containers.
pub fn create_generic_9x3(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
) -> GenericContainerScreenHandler {
    GenericContainerScreenHandler::new(
        WindowType::Generic9x3,
        sync_id,
        player_inventory,
        inventory,
        3,
        9,
        player.is_spectator(),
    )
}

pub fn create_shulker_box(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
) -> GenericContainerScreenHandler {
    GenericContainerScreenHandler::new(
        WindowType::ShulkerBox,
        sync_id,
        player_inventory,
        inventory,
        3,
        9,
        player.is_spectator(),
    )
}

pub fn create_jukebox(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
    jukebox_data: Arc<dyn PropertyDelegate>,
) -> GenericContainerScreenHandler {
    let mut handler = GenericContainerScreenHandler::new(
        WindowType::Jukebox,
        sync_id,
        player_inventory,
        inventory,
        3,
        9,
        player.is_spectator(),
    );
    handler.add_property(ScreenProperty::new(jukebox_data, 0));
    handler
}

/// Creates a generic 9x6 container (double chest).
///
/// Used for double chests and similar large containers.
pub fn create_generic_9x6(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
) -> GenericContainerScreenHandler {
    GenericContainerScreenHandler::new(
        WindowType::Generic9x6,
        sync_id,
        player_inventory,
        inventory,
        6,
        9,
        player.is_spectator(),
    )
}

/// Creates a generic 3x3 container.
///
/// Used for dispensers, droppers, and similar containers.
pub fn create_generic_3x3(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
) -> GenericContainerScreenHandler {
    GenericContainerScreenHandler::new(
        WindowType::Generic3x3,
        sync_id,
        player_inventory,
        inventory,
        3,
        3,
        player.is_spectator(),
    )
}

/// Creates a hopper container (5 slots).
///
/// Hoppers have a single row of 5 slots.
pub fn create_hopper(
    sync_id: u8,
    player_inventory: &Arc<PlayerInventory>,
    inventory: Arc<dyn Inventory>,
    player: &dyn InventoryPlayer,
) -> GenericContainerScreenHandler {
    GenericContainerScreenHandler::new(
        WindowType::Hopper,
        sync_id,
        player_inventory,
        inventory,
        1,
        5,
        player.is_spectator(),
    )
}

/// Generic container screen handler.
///
/// Handles simple grid-based containers without special behaviors.
/// The container grid is followed by the player's inventory (27 slots + 9 hotbar).
pub struct GenericContainerScreenHandler {
    /// The container's inventory.
    pub inventory: Arc<dyn Inventory>,
    /// Number of rows in the container grid.
    pub rows: u8,
    /// Number of columns in the container grid.
    pub columns: u8,
    /// Whether the opener is in spectator mode.
    pub is_spectator: bool,
    viewer_registered: bool,
    /// Core screen handler behavior (slots, sync ID, listeners).
    behaviour: ScreenHandlerBehaviour,
}

impl GenericContainerScreenHandler {
    /// Creates a new generic container screen handler.
    ///
    /// # Arguments
    /// - `screen_type` - The window type for this container
    /// - `sync_id` - The sync ID for client-server matching
    /// - `player_inventory` - The player's inventory
    /// - `inventory` - The container's inventory
    /// - `rows` - Number of rows in the container
    /// - `columns` - Number of columns in the container
    /// - `is_spectator` - Whether the opener is a spectator
    fn new(
        screen_type: WindowType,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        inventory: Arc<dyn Inventory>,
        rows: u8,
        columns: u8,
        is_spectator: bool,
    ) -> Self {
        let mut handler = Self {
            inventory,
            rows,
            columns,
            is_spectator,
            viewer_registered: !is_spectator,
            behaviour: ScreenHandlerBehaviour::new(sync_id, Some(screen_type)),
        };

        if !is_spectator {
            handler.inventory.on_open();
        }

        handler.add_inventory_slots();
        let player_inventory: Arc<dyn Inventory> = player_inventory.clone();
        handler.add_player_slots(&player_inventory);

        handler
    }

    /// Adds slots for the container's inventory grid.
    fn add_inventory_slots(&mut self) {
        let is_shulker_box = self.window_type() == Some(WindowType::ShulkerBox);
        for i in 0..self.rows {
            for j in 0..self.columns {
                let slot = NormalSlot::new(self.inventory.clone(), (j + i * self.columns) as usize);
                let slot: Arc<dyn Slot> = if is_shulker_box {
                    Arc::new(ShulkerBoxSlot(slot))
                } else {
                    Arc::new(slot)
                };
                self.add_slot(slot);
            }
        }
    }
}

impl ScreenHandler for GenericContainerScreenHandler {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn get_behaviour(&self) -> &ScreenHandlerBehaviour {
        &self.behaviour
    }

    fn get_behaviour_mut(&mut self) -> &mut ScreenHandlerBehaviour {
        &mut self.behaviour
    }

    fn on_closed(&mut self, player: &dyn InventoryPlayer) {
        self.default_on_closed(player);
        if std::mem::take(&mut self.viewer_registered) {
            self.inventory.on_close();
        }
    }

    /// Quick move logic for generic containers.
    ///
    /// - From container: Move to player inventory (end first)
    /// - From player inventory: Move to container (start first)
    fn quick_move(&mut self, _player: &dyn InventoryPlayer, slot_index: i32) -> ItemStack {
        // Assuming bounds check passed for slot_index by caller or within quick_move spec
        let slot = self.get_behaviour().slots[slot_index as usize].clone();
        let container_slots = i32::from(self.rows * self.columns);
        let slots = self.get_behaviour().slots.len() as i32;

        self.move_from_slot(&slot, |handler, stack| {
            if slot_index < container_slots {
                // Move from inventory to player area (end)
                handler.insert_item(stack, container_slots, slots, true)
            } else {
                // Move from player area to inventory (start)
                handler.insert_item(stack, 0, container_slots, false)
            }
        })
        .map_or_else(|| ItemStack::EMPTY.clone(), |(before, _)| before)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use pumpkin_data::{data_component_impl::ContainerImpl, item::Item};
    use pumpkin_protocol::java::server::play::SlotActionType;

    use super::*;
    use crate::{
        crafting::crafting_screen_handler::tests::TestPlayer,
        entity_equipment::EntityEquipment,
        inventory::{Clearable, SimpleInventory},
    };

    /// What somebody else does with the first slot of a container and their own items.
    type Rival = fn(&SimpleInventory, &mut Vec<ItemStack>);

    fn takes_one(items: &SimpleInventory, stash: &mut Vec<ItemStack>) {
        stash.push(items.remove_stack_specific(0, 1));
    }

    fn fills_the_gap(items: &SimpleInventory, stash: &mut Vec<ItemStack>) {
        if items.get_stack(0).is_empty()
            && let Some(stack) = stash.pop()
        {
            items.set_stack(0, stack);
        }
    }

    fn exchanges_all(items: &SimpleInventory, stash: &mut Vec<ItemStack>) {
        if let Some(stack) = stash.pop() {
            let taken = items.remove_stack(0);
            items.set_stack(0, stack);
            stash.insert(0, taken);
        }
    }

    /// A container whose other user is quicker than anyone who reads a slot to write it later.
    struct Contested {
        items: SimpleInventory,
        rival: Rival,
        stash: Mutex<Vec<ItemStack>>,
    }

    impl Clearable for Contested {
        fn clear(&self) {
            self.items.clear();
        }
    }

    impl Inventory for Contested {
        fn size(&self) -> usize {
            self.items.size()
        }
        fn is_empty(&self) -> bool {
            self.items.is_empty()
        }
        fn get_stack(&self, slot: usize) -> ItemStack {
            let stack = self.items.get_stack(slot);
            (self.rival)(&self.items, &mut self.stash.lock().unwrap());
            stack
        }
        fn remove_stack(&self, slot: usize) -> ItemStack {
            self.items.remove_stack(slot)
        }
        fn remove_stack_specific(&self, slot: usize, amount: u8) -> ItemStack {
            self.items.remove_stack_specific(slot, amount)
        }
        fn set_stack(&self, slot: usize, stack: ItemStack) {
            self.items.set_stack(slot, stack);
        }
        fn update_stack(
            &self,
            slot: usize,
            update: &mut dyn FnMut(&mut ItemStack) -> bool,
        ) -> bool {
            self.items.update_stack(slot, update)
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    /// Clicks once and returns how much stone and dirt there was before and after.
    fn click(
        rival: Rival,
        [slot, cursor, hotbar]: [&ItemStack; 3],
        packets: &[(i32, i32, SlotActionType)],
    ) -> [[usize; 2]; 2] {
        let container = Arc::new(Contested {
            items: SimpleInventory::new(27),
            rival,
            stash: Mutex::new(vec![ItemStack::new(8, &Item::DIRT)]),
        });
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(rustc_hash::FxHashMap::default()),
        ));
        let player = TestPlayer::new(inventory.clone());
        let mut menu = create_generic_9x3(1, &inventory, container.clone(), &player);
        let held = menu.get_behaviour().cursor_stack.clone();
        container.items.set_stack(0, slot.clone());
        *held.lock().unwrap() = cursor.clone();
        inventory.set_stack(0, hotbar.clone());

        let count = || {
            let mut stacks: Vec<_> = (0..27).map(|i| container.items.get_stack(i)).collect();
            stacks.extend((0..PlayerInventory::MAIN_SIZE).map(|i| inventory.get_stack(i)));
            stacks.extend(container.stash.lock().unwrap().iter().cloned());
            stacks.extend(player.drops.lock().unwrap().iter().cloned());
            stacks.push(held.lock().unwrap().clone());
            [&Item::STONE, &Item::DIRT].map(|item| {
                stacks
                    .iter()
                    .filter(|stack| stack.item == item)
                    .map(|stack| usize::from(stack.item_count))
                    .sum::<usize>()
            })
        };
        let before = count();
        for (slot, button, action) in packets {
            menu.on_slot_click(*slot, *button, action.clone(), &player);
        }
        [before, count()]
    }

    #[test]
    fn a_click_neither_doubles_nor_loses_contested_items() {
        use SlotActionType::{Pickup, PickupAll, QuickCraft, QuickMove, Swap};

        let clicks = [
            ("take or place", vec![(0, 0, Pickup)]),
            ("take half or place one", vec![(0, 1, Pickup)]),
            ("move out", vec![(0, 0, QuickMove)]),
            ("move in", vec![(54, 0, QuickMove)]),
            ("number key", vec![(0, 0, Swap)]),
            ("double click", vec![(1, 0, PickupAll)]),
            (
                "drag",
                vec![
                    (-999, 0, QuickCraft),
                    (0, 1, QuickCraft),
                    (1, 1, QuickCraft),
                    (-999, 2, QuickCraft),
                ],
            ),
        ];
        let rivals: [(&str, Rival); 3] = [
            ("takes one", takes_one),
            ("fills the gap", fills_the_gap),
            ("exchanges all", exchanges_all),
        ];
        let stacks = [
            ItemStack::EMPTY.clone(),
            ItemStack::new(32, &Item::STONE),
            ItemStack::new(4, &Item::DIRT),
        ];

        let mut wrong = Vec::new();
        for (click_name, packets) in &clicks {
            for (rival_name, rival) in rivals {
                for case in 0..27 {
                    let content = [case / 9, case / 3 % 3, case % 3].map(|i| &stacks[i]);
                    let [before, after] = click(rival, content, packets);
                    if before != after {
                        let content =
                            content.map(|stack| (stack.item_count, stack.item.registry_key));
                        wrong.push(format!(
                            "{click_name}, rival {rival_name}, {content:?}: {before:?} -> {after:?}"
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_filled_shulker_box_can_be_exchanged() {
        let mut shulker = ItemStack::new(1, &Item::SHULKER_BOX);
        shulker.set_data_component(ContainerImpl {
            items: vec![(0, ItemStack::new(3, &Item::DIAMOND))].into(),
        });
        let dirt = ItemStack::new(4, &Item::DIRT);
        let container = Arc::new(SimpleInventory::new(27));
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(rustc_hash::FxHashMap::default()),
        ));
        let player = TestPlayer::new(inventory.clone());
        let mut menu = create_generic_9x3(1, &inventory, container.clone(), &player);
        let cursor = menu.get_behaviour().cursor_stack.clone();

        container.set_stack(0, shulker.clone());
        menu.on_slot_click(0, 0, SlotActionType::Swap, &player);
        assert!(container.is_empty());
        assert!(inventory.get_stack(0).are_equal(&shulker));

        container.set_stack(0, dirt.clone());
        menu.on_slot_click(0, 0, SlotActionType::Swap, &player);
        assert!(container.get_stack(0).are_equal(&shulker));
        assert!(inventory.get_stack(0).are_equal(&dirt));

        *cursor.lock().unwrap() = dirt.clone();
        menu.on_slot_click(0, 0, SlotActionType::Pickup, &player);
        assert!(container.get_stack(0).are_equal(&dirt));
        assert!(cursor.lock().unwrap().are_equal(&shulker));
    }

    type Create = fn(
        u8,
        &Arc<PlayerInventory>,
        Arc<dyn Inventory>,
        &dyn InventoryPlayer,
    ) -> GenericContainerScreenHandler;

    #[test]
    fn shift_clicks_know_the_size_of_small_containers() {
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(rustc_hash::FxHashMap::default()),
        ));
        let player = TestPlayer::new(inventory.clone());
        let dirt = ItemStack::new(4, &Item::DIRT);
        for (size, create) in [(5, create_hopper as Create), (9, create_generic_3x3)] {
            let container = Arc::new(SimpleInventory::new(size));
            for slot in 0..size {
                container.set_stack(slot, ItemStack::new(64, &Item::STONE));
            }
            let mut menu = create(1, &inventory, container.clone(), &player);
            // The last slot before the hotbar
            inventory.set_stack(35, dirt.clone());
            menu.on_slot_click(size as i32 + 26, 0, SlotActionType::QuickMove, &player);
            assert!(inventory.get_stack(35).are_equal(&dirt));

            // Everything of the player is full but the first row
            for slot in (0..9).chain(18..PlayerInventory::MAIN_SIZE) {
                inventory.set_stack(slot, dirt.copy_with_count(64));
            }
            menu.on_slot_click(0, 0, SlotActionType::QuickMove, &player);
            assert!(container.get_stack(0).is_empty());
            assert_eq!(inventory.get_stack(17).item_count, 64);
            inventory.clear();
        }
    }
}
