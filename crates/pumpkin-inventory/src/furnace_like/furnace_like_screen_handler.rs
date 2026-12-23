use std::any::Any;
use std::sync::Arc;

use crate::{
    inventory::Inventory,
    window_property::{ExperienceContainer, PropertyDelegate},
};
use pumpkin_data::data_component_impl::CookingFuelImpl;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::recipes::{CookingRecipeKind, CookingRecipeType};
use pumpkin_data::screen::WindowType;

use crate::{
    player::player_inventory::PlayerInventory,
    screen_handler::{InventoryPlayer, ScreenHandler, ScreenHandlerBehaviour, ScreenProperty},
};

use super::furnace_like_slot::{FurnaceLikeSlot, FurnaceLikeSlotType, FurnaceOutputSlot};

#[must_use]
pub fn can_smelt_item(item: &pumpkin_data::item::Item, window_type: WindowType) -> bool {
    let kind = match window_type {
        WindowType::Furnace => CookingRecipeKind::Smelting,
        WindowType::BlastFurnace => CookingRecipeKind::Blasting,
        WindowType::Smoker => CookingRecipeKind::Smoking,
        _ => return false,
    };

    pumpkin_data::recipes::RECIPES_COOKING
        .iter()
        .any(|recipe| match (recipe, &kind) {
            (CookingRecipeType::Smelting(r), CookingRecipeKind::Smelting)
            | (CookingRecipeType::Blasting(r), CookingRecipeKind::Blasting)
            | (CookingRecipeType::Smoking(r), CookingRecipeKind::Smoking) => {
                r.ingredient.match_item(item)
            }
            _ => false,
        })
}

pub struct FurnaceLikeScreenHandler {
    pub inventory: Arc<dyn Inventory>,
    pub property_delegate: Arc<dyn PropertyDelegate>,
    pub experience_container: Arc<dyn ExperienceContainer>,
    pub window_type: WindowType,
    pub behaviour: ScreenHandlerBehaviour,
}

impl FurnaceLikeScreenHandler {
    pub const INGREDIENT_SLOT: usize = 0;
    pub const FUEL_SLOT: usize = 1;
    pub const RESULT_SLOT: usize = 2;
    pub const SLOT_COUNT: usize = 3;
    pub const DATA_COUNT: usize = 4;
    pub const INV_SLOT_START: usize = 3;
    pub const INV_SLOT_END: usize = 30;
    pub const USE_ROW_SLOT_START: usize = 30;
    pub const USE_ROW_SLOT_END: usize = 39;

    pub fn new(
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        inventory: Arc<dyn Inventory>,
        property_delegate: &Arc<dyn PropertyDelegate>,
        experience_container: Arc<dyn ExperienceContainer>,
        window_type: WindowType,
    ) -> Self {
        let mut handler = Self {
            inventory,
            property_delegate: property_delegate.clone(),
            experience_container,
            window_type,
            behaviour: ScreenHandlerBehaviour::new(sync_id, Some(window_type)),
        };

        for i in 0..4 {
            handler.add_property(ScreenProperty::new(property_delegate.clone(), i));
        }

        handler.add_inventory_slots();
        let player_inventory: Arc<dyn Inventory> = player_inventory.clone();
        handler.add_player_slots(&player_inventory);

        handler
    }

    fn add_inventory_slots(&mut self) {
        self.add_slot(Arc::new(FurnaceLikeSlot::new(
            self.inventory.clone(),
            FurnaceLikeSlotType::Top,
        )));
        self.add_slot(Arc::new(FurnaceLikeSlot::new(
            self.inventory.clone(),
            FurnaceLikeSlotType::Bottom,
        )));
        self.add_slot(Arc::new(FurnaceOutputSlot::new(
            self.inventory.clone(),
            self.experience_container.clone(),
        )));
    }

    #[must_use]
    pub fn can_smelt(&self, item_stack: &ItemStack) -> bool {
        can_smelt_item(item_stack.item, self.window_type)
    }

    #[must_use]
    pub fn is_fuel(&self, item_stack: &ItemStack) -> bool {
        item_stack.get_data_component::<CookingFuelImpl>().is_some()
    }

    #[must_use]
    pub fn get_burn_progress(&self) -> f32 {
        let current = self.property_delegate.get_property(2);
        let total = self.property_delegate.get_property(3);
        if total != 0 && current != 0 {
            ((current as f32) / (total as f32)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn get_lit_progress(&self) -> f32 {
        let mut lit_duration = self.property_delegate.get_property(1);
        if lit_duration == 0 {
            lit_duration = 200;
        }
        ((self.property_delegate.get_property(0) as f32) / (lit_duration as f32)).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn is_lit(&self) -> bool {
        self.property_delegate.get_property(0) > 0
    }
}

impl ScreenHandler for FurnaceLikeScreenHandler {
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
    }

    fn quick_move(&mut self, player: &dyn InventoryPlayer, slot_index: i32) -> ItemStack {
        let Some(slot) = self.get_behaviour().slots.get(slot_index as usize).cloned() else {
            return ItemStack::EMPTY.clone();
        };

        let moved = self.move_from_slot(&slot, |handler, stack| match slot_index {
            0 | 1 => handler.insert_item(stack, 3, 39, false),
            2 => handler.insert_item(stack, 3, 39, true),
            _ if handler.can_smelt(stack) => handler.insert_item(stack, 0, 1, false),
            _ if handler.is_fuel(stack) => handler.insert_item(stack, 1, 2, false),
            3..30 => handler.insert_item(stack, 30, 39, false),
            30..39 => handler.insert_item(stack, 3, 30, false),
            _ => false,
        });
        let Some((clicked, stack)) = moved else {
            return ItemStack::EMPTY.clone();
        };

        if slot_index == 2 {
            slot.on_quick_move_crafted(stack.clone(), clicked.clone());
        }
        let mut taken_stack = clicked.clone();
        taken_stack.set_count(clicked.item_count - stack.item_count);
        slot.on_take_item(player, &taken_stack);

        clicked
    }
}

pub type FurnaceScreenHandler = FurnaceLikeScreenHandler;
pub type SmokerScreenHandler = FurnaceLikeScreenHandler;
pub type BlastFurnaceScreenHandler = FurnaceLikeScreenHandler;

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use pumpkin_data::item::Item;

    use super::*;
    use crate::{
        SimpleInventory, brewing::brewing_screen_handler::BrewingScreenHandler,
        crafting::crafting_screen_handler::tests::TestPlayer, entity_equipment::EntityEquipment,
        mount_screen_handler::MountScreenHandler, slot::Slot,
    };

    struct Nothing;
    impl PropertyDelegate for Nothing {
        fn get_property(&self, _index: i32) -> i32 {
            0
        }
        fn set_property(&self, _index: i32, _value: i32) {}
        fn get_properties_size(&self) -> i32 {
            4
        }
    }
    impl ExperienceContainer for Nothing {
        fn extract_experience(&self) -> i32 {
            0
        }
    }

    /// Shift-clicks dirt, which none of these menus takes, so it goes to the hotbar.
    fn quick_moves_dirt_to_the_hotbar<H: ScreenHandler + 'static>(
        open: impl FnOnce(&Arc<PlayerInventory>) -> H,
    ) -> bool {
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(rustc_hash::FxHashMap::default()),
        ));
        inventory.set_stack(9, ItemStack::new(5, &Item::DIRT));
        let mut handler = open(&inventory);
        let player = TestPlayer::new(inventory.clone());
        let (done, moved) = mpsc::channel();
        std::thread::spawn(move || {
            let slots = &handler.get_behaviour().slots;
            let is_dirt = |slot: &Arc<dyn Slot>| slot.get_stack().item.id == Item::DIRT.id;
            let clicked = slots.iter().position(is_dirt).unwrap();
            handler.quick_move(&player, clicked as i32);
            let _ = done.send((0..9).any(|slot| inventory.get_stack(slot).item_count == 5));
        });
        moved.recv_timeout(Duration::from_secs(10)).unwrap_or(false)
    }

    #[test]
    fn dirt_moves_within_the_inventory_of_the_player() {
        let container = |size| Arc::new(SimpleInventory::new(size)) as Arc<dyn Inventory>;
        let properties: Arc<dyn PropertyDelegate> = Arc::new(Nothing);
        assert!(quick_moves_dirt_to_the_hotbar(|inventory| {
            FurnaceLikeScreenHandler::new(
                1,
                inventory,
                container(3),
                &properties,
                Arc::new(Nothing),
                WindowType::Furnace,
            )
        }));
        assert!(quick_moves_dirt_to_the_hotbar(|inventory| {
            BrewingScreenHandler::new(1, inventory, container(5), &properties)
        }));
        let equipped = |item| {
            let slot = container(1);
            slot.set_stack(0, ItemStack::new(1, item));
            slot
        };
        let (saddle, armor) = (equipped(&Item::SADDLE), equipped(&Item::IRON_HORSE_ARMOR));
        assert!(quick_moves_dirt_to_the_hotbar(|inventory| {
            MountScreenHandler::new(1, inventory, container(0), saddle, armor, 0)
        }));
    }
}
