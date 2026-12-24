//! Screens that plugins open and close. `Screens.java` is the other half.

use std::{
    any::Any,
    sync::{Arc, Mutex, PoisonError},
};

use pumpkin_core::{entity::player::Player, plugin::player::inventory_close::InventoryCloseReason};
use pumpkin_data::{Block, item_stack::ItemStack, screen::WindowType};
use pumpkin_inventory::{
    inventory::Inventory,
    player::player_inventory::PlayerInventory,
    screen_handler::{
        InventoryPlayer, ScreenHandler, ScreenHandlerBehaviour, ScreenHandlerFactory,
        SharedScreenHandler, ValidityCheck,
    },
    slot::{NormalSlot, Slot},
};
use pumpkin_util::{math::position::BlockPos, text::TextComponent};

use crate::{
    calls::{self, inventory, message},
    host::{
        access::{Access, claim_block, claim_entity, claim_player},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::inventory::{
        BlockScreen, CloseScreenRequest, OpenScreenRequest, OpenScreenResponse, SlotsScreen,
        open_screen_request::Screen,
    },
};

/// In the order of Minecraft's menu types.
const WINDOW_TYPES: [WindowType; 26] = [
    WindowType::Generic9x1,
    WindowType::Generic9x2,
    WindowType::Generic9x3,
    WindowType::Generic9x4,
    WindowType::Generic9x5,
    WindowType::Generic9x6,
    WindowType::Generic3x3,
    WindowType::Crafter3x3,
    WindowType::Jukebox,
    WindowType::Anvil,
    WindowType::Beacon,
    WindowType::BlastFurnace,
    WindowType::BrewingStand,
    WindowType::Crafting,
    WindowType::Enchantment,
    WindowType::Furnace,
    WindowType::Grindstone,
    WindowType::Hopper,
    WindowType::Lectern,
    WindowType::Loom,
    WindowType::Merchant,
    WindowType::ShulkerBox,
    WindowType::Smithing,
    WindowType::Smoker,
    WindowType::CartographyTable,
    WindowType::Stonecutter,
];

pub fn open_screen(request: OpenScreenRequest) -> CallResult<OpenScreenResponse> {
    let player = claim_player(calls::id(request.player.as_ref())?, Access::Write)?;
    let title = message::text(&request.title)?;
    let opened = match request.screen.ok_or("a screen is missing")? {
        Screen::Slots(screen) => open_slots(&player, &screen, title)?,
        Screen::Block(screen) => open_block(&player, &screen, title)?,
        Screen::Mount(id) => {
            let entity = claim_entity(calls::id(Some(&id))?, Access::Write)?;
            let before = current(&player);
            entity
                .get_mob()
                .and_then(|mob| mob.as_abstract_horse())
                .ok_or("this has no inventory that could be opened")?
                .open_custom_inventory_screen(&player);
            !Arc::ptr_eq(&before, &current(&player))
        }
    };
    Ok(OpenScreenResponse { opened })
}

fn current(player: &Player) -> SharedScreenHandler {
    lock(&player.current_screen_handler).clone()
}

fn open_block(
    player: &Arc<Player>,
    screen: &BlockScreen,
    title: TextComponent,
) -> CallResult<bool> {
    let place = screen.place.as_ref().ok_or("a place is missing")?;
    let position = BlockPos::new(place.x, place.y, place.z);
    let world = claim_block(calls::id(place.world.as_ref())?, &position, Access::Write)?;
    let block = Block::from_name(&screen.block)
        .ok_or_else(|| format!("there is no block {}", screen.block))?;
    let server = crate::server()?;
    let factory = server
        .block_registry
        .get_screen_handler_factory(block, player, &position, server, &world)
        .ok_or("this block has no screen here")?;
    let is_there = world.get_block(&position).id == block.id;
    let titled = Titled {
        factory: factory.as_ref(),
        title,
    };
    let Some(sync_id) = player.open_handled_screen(&titled, is_there.then_some(position)) else {
        return Ok(false);
    };
    // Plugins open screens from far away. When the block goes, the screen is closed anyway.
    let handler = current(player);
    let mut handler = handler.lock().unwrap_or_else(PoisonError::into_inner);
    if handler.sync_id() == sync_id {
        handler.get_behaviour_mut().validity_checks.clear();
    }
    Ok(true)
}

struct Titled<'a> {
    factory: &'a dyn ScreenHandlerFactory,
    title: TextComponent,
}

impl ScreenHandlerFactory for Titled<'_> {
    fn create_screen_handler(
        &self,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        player: &dyn InventoryPlayer,
    ) -> Option<SharedScreenHandler> {
        self.factory
            .create_screen_handler(sync_id, player_inventory, player)
    }

    fn get_display_name(&self) -> TextComponent {
        self.title.clone()
    }
}

struct SlotsFactory {
    window_type: WindowType,
    slots: Vec<Arc<dyn Slot>>,
    checks: Mutex<Vec<ValidityCheck>>,
    title: TextComponent,
}

fn open_slots(
    player: &Arc<Player>,
    screen: &SlotsScreen,
    title: TextComponent,
) -> CallResult<bool> {
    let window_type = *WINDOW_TYPES
        .get(screen.window_type as usize)
        .ok_or("this is no menu type")?;
    let mut mirrors = Vec::new();
    for slot in &screen.slots {
        if !mirrors.iter().any(|(id, _)| *id == slot.mirror) {
            mirrors.push((slot.mirror, inventory::shared(slot.mirror)?));
        }
    }
    let slots = screen
        .slots
        .iter()
        .map(|slot| -> CallResult<Arc<dyn Slot>> {
            let (inventory, _) = &mirrors
                .iter()
                .find(|(id, _)| *id == slot.mirror)
                .ok_or("a mirror is missing")?
                .1;
            let index = slot.slot as usize;
            if index >= inventory.size() {
                return Err("the inventory has no such slot".into());
            }
            let normal = NormalSlot::new(inventory.clone(), index);
            Ok(if slot.take_only {
                Arc::new(TakeOnlySlot(normal))
            } else {
                Arc::new(normal)
            })
        })
        .collect::<CallResult<Vec<_>>>()?;
    let factory = SlotsFactory {
        window_type,
        slots,
        checks: Mutex::new(mirrors.into_iter().map(|(_, (_, check))| check).collect()),
        title,
    };
    Ok(player.open_handled_screen(&factory, None).is_some())
}

impl ScreenHandlerFactory for SlotsFactory {
    fn create_screen_handler(
        &self,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        _player: &dyn InventoryPlayer,
    ) -> Option<SharedScreenHandler> {
        let mut screen = PluginScreen {
            behaviour: ScreenHandlerBehaviour::new(sync_id, Some(self.window_type)),
            top: self.slots.len(),
        };
        screen.behaviour.validity_checks = std::mem::take(&mut *lock(&self.checks));
        for slot in &self.slots {
            screen.add_slot(slot.clone());
        }
        if self.window_type != WindowType::Lectern {
            let player_inventory: Arc<dyn Inventory> = player_inventory.clone();
            screen.add_player_slots(&player_inventory);
        }
        Some(Arc::new(Mutex::new(screen)))
    }

    fn get_display_name(&self) -> TextComponent {
        self.title.clone()
    }
}

/// Slots of any inventories above those of the player.
struct PluginScreen {
    behaviour: ScreenHandlerBehaviour,
    top: usize,
}

impl ScreenHandler for PluginScreen {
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

    fn quick_move(&mut self, player: &dyn InventoryPlayer, slot_index: i32) -> ItemStack {
        let slot = self.behaviour.slots[slot_index as usize].clone();
        let (top, all) = (self.top as i32, self.behaviour.slots.len() as i32);
        // Both halves can be the inventory of the same player, or two players look into each
        // other's. So nothing is locked while the items are on their way.
        let mut moving = ItemStack::EMPTY.clone();
        slot.update_stack(&mut |stack| {
            moving = std::mem::replace(stack, ItemStack::EMPTY.clone());
            !moving.is_empty()
        });
        if moving.is_empty() {
            return moving;
        }
        let before = moving.clone();
        if slot_index < top {
            self.insert_item(&mut moving, top, all, true);
        } else {
            self.insert_item(&mut moving, 0, top, false);
        }
        let has_moved = moving.item_count < before.item_count;
        put_back(slot.as_ref(), moving, player);
        // It came out where it went in. Vanilla would try again for ever.
        if !has_moved || (slot.has_stack() && self.is_shown_twice(slot.as_ref())) {
            return ItemStack::EMPTY.clone();
        }
        before
    }
}

impl PluginScreen {
    /// Whether another slot of the screen has the same item, as in one's own inventory.
    fn is_shown_twice(&self, slot: &dyn Slot) -> bool {
        let inventory = slot.get_inventory();
        self.behaviour
            .slots
            .iter()
            .filter(|other| {
                other.get_index() == slot.get_index()
                    && std::ptr::addr_eq(
                        Arc::as_ptr(&other.get_inventory()),
                        Arc::as_ptr(&inventory),
                    )
            })
            .count()
            > 1
    }
}

/// Somebody else can have used the slot meanwhile.
fn put_back(slot: &dyn Slot, mut rest: ItemStack, player: &dyn InventoryPlayer) {
    if rest.is_empty() {
        return;
    }
    slot.update_stack(&mut |stack| {
        if stack.is_empty() {
            *stack = std::mem::replace(&mut rest, ItemStack::EMPTY.clone());
            return true;
        }
        if !stack.are_items_and_components_equal(&rest) {
            return false;
        }
        let room = stack.get_max_stack_size().saturating_sub(stack.item_count);
        let count = room.min(rest.item_count);
        stack.increment(count);
        rest.decrement(count);
        count > 0
    });
    // Only a part of it may have room.
    player.get_inventory().insert_stack_anywhere(&mut rest);
    if !rest.is_empty() {
        player.drop_item(rest, false);
    }
}

struct TakeOnlySlot(NormalSlot);

impl Slot for TakeOnlySlot {
    fn get_inventory(&self) -> Arc<dyn Inventory> {
        self.0.get_inventory()
    }

    fn get_index(&self) -> usize {
        self.0.get_index()
    }

    fn set_id(&self, index: usize) {
        self.0.set_id(index);
    }

    fn mark_dirty(&self) {
        self.0.mark_dirty();
    }

    fn can_insert(&self, _stack: &ItemStack) -> bool {
        false
    }
}

pub fn close_screen(request: CloseScreenRequest) -> CallResult<()> {
    let player = claim_player(calls::id(request.player.as_ref())?, Access::Write)?;
    player.close_screen(match request.reason.as_str() {
        "UNKNOWN" => InventoryCloseReason::Unknown,
        "CANT_USE" => InventoryCloseReason::CantUse,
        "OPEN_NEW" => InventoryCloseReason::OpenNew,
        "PLAYER" => InventoryCloseReason::Player,
        "DISCONNECT" => InventoryCloseReason::Disconnect,
        "DEATH" => InventoryCloseReason::Death,
        _ => InventoryCloseReason::Plugin,
    });
    Ok(())
}
