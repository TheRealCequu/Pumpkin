//! Events of inventories. `InventoryEvents.java` is the other half.

use std::sync::{Arc, PoisonError};

use pumpkin_core::{
    entity::{EntityBase, player::Player},
    plugin::{
        block::crafter_craft::CrafterCraftEvent,
        enchantment::{EnchantItemEvent, PrepareItemEnchantEvent},
        entity::entity_pickup_item::EntityPickupItemEvent,
        inventory::{
            brew::BrewEvent, brewing_stand_fuel::BrewingStandFuelEvent,
            furnace_burn::FurnaceBurnEvent, furnace_extract::FurnaceExtractEvent,
            furnace_smelt::FurnaceSmeltEvent, furnace_start_smelt::FurnaceStartSmeltEvent,
            inventory_creative::InventoryCreativeEvent, inventory_drag::InventoryDragEvent,
            inventory_move_item::InventoryMoveItemEvent, inventory_open::InventoryOpenEvent,
            inventory_pickup_item::InventoryPickupItemEvent, menu_result::MenuResultEvent,
            trade_select::TradeSelectEvent,
        },
        player::{
            inventory_close::{InventoryCloseEvent, InventoryCloseReason},
            inventory_interact::InventoryClickEvent,
            player_attempt_pickup_item::PlayerAttemptPickupItemEvent,
            player_drop_item::PlayerDropItemEvent,
            player_pickup_arrow::PlayerPickupArrowEvent,
            player_recipe_book_click::PlayerRecipeBookClickEvent,
            player_swap_hands::PlayerSwapHandItemsEvent,
            player_take_lectern_book::PlayerTakeLecternBookEvent,
        },
    },
    world::World,
};
use pumpkin_data::{
    Enchantment, item_stack::ItemStack, packet::CURRENT_MC_VERSION, screen::WindowType,
};
use pumpkin_protocol::java::server::play::SlotActionType;
use pumpkin_util::math::position::BlockPos;
use tracing::warn;

use super::{Connection, JavaEvent, listen};
use crate::{
    calls::{entity::state, itemstack},
    host::{
        access::{finish_spawning, start_spawning},
        lock, players,
    },
    proto::patchbukkit::{
        events::{self, Event, event::Data},
        inventory::{BlockPlace, Slot},
        itemstack::ItemStack as JavaItem,
    },
};

pub const EVENTS: &[Connection] = &[
    (
        "org.bukkit.event.inventory.InventoryOpenEvent",
        listen::<InventoryOpenEvent>,
    ),
    (
        "org.bukkit.event.inventory.InventoryCloseEvent",
        listen::<InventoryCloseEvent>,
    ),
    // These share their listeners, so a plugin that wants one gets asked for all.
    (
        "org.bukkit.event.inventory.InventoryClickEvent",
        listen_to_clicks,
    ),
    (
        "org.bukkit.event.inventory.InventoryCreativeEvent",
        listen_to_clicks,
    ),
    (
        "org.bukkit.event.inventory.CraftItemEvent",
        listen_to_clicks,
    ),
    (
        "org.bukkit.event.inventory.SmithItemEvent",
        listen_to_clicks,
    ),
    (
        "io.papermc.paper.event.player.CartographyItemEvent",
        listen_to_clicks,
    ),
    (
        "org.bukkit.event.inventory.InventoryDragEvent",
        listen::<InventoryDragEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerDropItemEvent",
        listen::<PlayerDropItemEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerAttemptPickupItemEvent",
        listen::<PlayerAttemptPickupItemEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerPickupItemEvent",
        listen::<EntityPickupItemEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityPickupItemEvent",
        listen::<EntityPickupItemEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerPickupArrowEvent",
        listen::<PlayerPickupArrowEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerSwapHandItemsEvent",
        listen::<PlayerSwapHandItemsEvent>,
    ),
    (
        "org.bukkit.event.inventory.PrepareItemCraftEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "org.bukkit.event.inventory.PrepareAnvilEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "org.bukkit.event.inventory.PrepareGrindstoneEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "org.bukkit.event.inventory.PrepareSmithingEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "com.destroystokyo.paper.event.inventory.PrepareResultEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "org.bukkit.event.inventory.PrepareInventoryResultEvent",
        listen::<MenuResultEvent>,
    ),
    (
        "org.bukkit.event.inventory.TradeSelectEvent",
        listen::<TradeSelectEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerTakeLecternBookEvent",
        listen::<PlayerTakeLecternBookEvent>,
    ),
    (
        "com.destroystokyo.paper.event.player.PlayerRecipeBookClickEvent",
        listen::<PlayerRecipeBookClickEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerRecipeBookClickEvent",
        listen::<PlayerRecipeBookClickEvent>,
    ),
    (
        "org.bukkit.event.block.CrafterCraftEvent",
        listen::<CrafterCraftEvent>,
    ),
    (
        "org.bukkit.event.enchantment.PrepareItemEnchantEvent",
        listen::<PrepareItemEnchantEvent>,
    ),
    (
        "org.bukkit.event.enchantment.EnchantItemEvent",
        listen::<EnchantItemEvent>,
    ),
    (
        "org.bukkit.event.inventory.FurnaceBurnEvent",
        listen::<FurnaceBurnEvent>,
    ),
    (
        "org.bukkit.event.inventory.FurnaceStartSmeltEvent",
        listen::<FurnaceStartSmeltEvent>,
    ),
    (
        "org.bukkit.event.inventory.FurnaceSmeltEvent",
        listen::<FurnaceSmeltEvent>,
    ),
    (
        "org.bukkit.event.inventory.FurnaceExtractEvent",
        listen::<FurnaceExtractEvent>,
    ),
    ("org.bukkit.event.inventory.BrewEvent", listen::<BrewEvent>),
    (
        "org.bukkit.event.inventory.BrewingStandFuelEvent",
        listen::<BrewingStandFuelEvent>,
    ),
    (
        "org.bukkit.event.inventory.InventoryMoveItemEvent",
        listen::<InventoryMoveItemEvent>,
    ),
    (
        "org.bukkit.event.inventory.InventoryPickupItemEvent",
        listen::<InventoryPickupItemEvent>,
    ),
];

fn listen_to_clicks() {
    listen::<InventoryClickEvent>();
    listen::<InventoryCreativeEvent>();
}

/// Java has the screens that players have open, even if no plugin wants the events.
pub fn always_listen() {
    listen::<InventoryOpenEvent>();
    listen::<InventoryCloseEvent>();
}

fn window(
    player: &Player,
    id: u8,
    window_type: Option<WindowType>,
    position: Option<BlockPos>,
) -> events::Window {
    events::Window {
        id: id.into(),
        r#type: window_type.map(|window_type| window_type as u32),
        place: position.map(|position| place(&player.world(), position)),
        entity: player
            .shown_entity(id, window_type)
            .and_then(|entity| player.world().get_entity_by_id(entity))
            .map(|entity| entity.get_entity().entity_uuid.into()),
    }
}

fn place(world: &World, position: BlockPos) -> BlockPlace {
    BlockPlace {
        world: Some(world.uuid.into()),
        x: position.0.x,
        y: position.0.y,
        z: position.0.z,
    }
}

fn current_window(player: &Player) -> events::Window {
    let screen = lock(&player.current_screen_handler).clone();
    let (id, window_type) = {
        let screen = screen.lock().unwrap_or_else(PoisonError::into_inner);
        (screen.sync_id(), screen.window_type())
    };
    window(player, id, window_type, player.open_container_pos.load())
}

/// Takes over an item only if a plugin changed it.
fn take_item(item: &mut ItemStack, changed: Option<&JavaItem>) {
    let changed = changed.map_or_else(|| Ok(ItemStack::EMPTY.clone()), itemstack::from_java);
    match changed {
        Ok(changed) if item.is_empty() && changed.is_empty() => {}
        Ok(changed) if item.are_equal(&changed) => {}
        Ok(changed) => *item = changed,
        Err(error) => warn!("An item of a Java plugin was not taken over: {error}"),
    }
}

impl JavaEvent for InventoryOpenEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryOpen(events::InventoryOpenEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(window(
                    &self.player,
                    self.sync_id,
                    self.window_type,
                    self.block_pos,
                )),
                title: self.title.to_json_for_version(&CURRENT_MC_VERSION),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::InventoryOpen(data) = data {
            super::player::take_text(&mut self.title, &data.title);
        }
    }
}

impl JavaEvent for InventoryCloseEvent {
    fn to_java(&self) -> Option<Event> {
        let reason = match self.reason {
            InventoryCloseReason::Unknown => "UNKNOWN",
            InventoryCloseReason::CantUse => "CANT_USE",
            InventoryCloseReason::OpenNew => "OPEN_NEW",
            InventoryCloseReason::Player => "PLAYER",
            InventoryCloseReason::Disconnect => "DISCONNECT",
            InventoryCloseReason::Death => "DEATH",
            InventoryCloseReason::Plugin => "PLUGIN",
        };
        Some(Event {
            cancelled: false,
            data: Some(Data::InventoryClose(events::InventoryCloseEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(current_window(&self.player)),
                reason: reason.to_owned(),
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}

impl JavaEvent for InventoryClickEvent {
    fn to_java(&self) -> Option<Event> {
        // Bukkit has an event of its own for the end of a drag, and none for its steps.
        if self.mode == SlotActionType::QuickCraft {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryClick(events::InventoryClickEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(window(
                    &self.player,
                    self.sync_id,
                    self.window_type,
                    self.player.open_container_pos.load(),
                )),
                slot: self.raw_slot.into(),
                button: self.button.into(),
                mode: match self.mode {
                    SlotActionType::Pickup => 0,
                    SlotActionType::QuickMove => 1,
                    SlotActionType::Swap => 2,
                    SlotActionType::Clone => 3,
                    SlotActionType::Throw => 4,
                    SlotActionType::QuickCraft => 5,
                    SlotActionType::PickupAll => 6,
                },
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for InventoryDragEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryDrag(events::InventoryDragEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(current_window(&self.player)),
                single_items: self.single_items,
                old_cursor: Some(itemstack::to_java(&self.old_cursor)),
                cursor: Some(itemstack::to_java(&self.cursor)),
                slots: self
                    .slots
                    .iter()
                    .map(|(slot, item)| Slot {
                        slot: *slot as u32,
                        item: Some(itemstack::to_java(item)),
                    })
                    .collect(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::InventoryDrag(data) = data {
            take_item(&mut self.cursor, data.cursor.as_ref());
        }
    }
}

impl JavaEvent for PlayerDropItemEvent {
    fn to_java(&self) -> Option<Event> {
        let item = self.item.as_ref()?;
        if !players::has_joined(&self.player) {
            return None;
        }
        start_spawning(Arc::clone(item));
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerDropItem(events::PlayerDropItemEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                item: Some(state(item.as_ref())),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(item) = &self.item {
            finish_spawning(item.as_ref());
        }
    }
}

impl JavaEvent for PlayerAttemptPickupItemEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerAttemptPickupItem(
                events::PlayerAttemptPickupItemEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    item: Some(state(self.item.as_ref())),
                    remaining: self.remaining.into(),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for EntityPickupItemEvent {
    fn to_java(&self) -> Option<Event> {
        let item = self.item.as_ref()?;
        let world = item.get_entity().world.load();
        let entity = world.get_entity_by_id(self.entity_id)?;
        if let Some(player) = entity.get_player()
            && !players::has_joined(&world.get_player_by_uuid(player.gameprofile.id)?)
        {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityPickupItem(events::EntityPickupItemEvent {
                entity: Some(state(entity.as_ref())),
                item: Some(state(item.as_ref())),
                remaining: self.remaining.into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerPickupArrowEvent {
    fn to_java(&self) -> Option<Event> {
        let arrow = self.player.world().get_entity_by_id(self.arrow_id)?;
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerPickupArrow(events::PlayerPickupArrowEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                arrow: Some(state(arrow.as_ref())),
                item: Some(itemstack::to_java(&self.item)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerPickupArrow(data) = data {
            take_item(&mut self.item, data.item.as_ref());
        }
    }
}

impl JavaEvent for PlayerSwapHandItemsEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerSwapHandItems(
                events::PlayerSwapHandItemsEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    main_hand: Some(itemstack::to_java(&self.main_hand_item)),
                    off_hand: Some(itemstack::to_java(&self.off_hand_item)),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerSwapHandItems(data) = data {
            take_item(&mut self.main_hand_item, data.main_hand.as_ref());
            take_item(&mut self.off_hand_item, data.off_hand.as_ref());
        }
    }
}

impl JavaEvent for InventoryCreativeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryCreative(events::InventoryCreativeEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                slot: self.slot.into(),
                item: Some(itemstack::to_java(&self.item)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::InventoryCreative(data) = data {
            take_item(&mut self.item, data.item.as_ref());
        }
    }
}

impl JavaEvent for MenuResultEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::MenuResult(events::MenuResultEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(current_window(&self.player)),
                result: Some(itemstack::to_java(&self.result)),
                repair_cost: self.repair_cost,
                item_name: self.item_name.clone(),
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, data: Data) {
        if let Data::MenuResult(data) = data {
            take_item(&mut self.result, data.result.as_ref());
            self.repair_cost = data.repair_cost;
        }
    }
}

impl JavaEvent for TradeSelectEvent {
    fn to_java(&self) -> Option<Event> {
        let window = current_window(&self.player);
        (window.r#type == Some(WindowType::Merchant as u32)).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::TradeSelect(events::TradeSelectEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(window),
                index: self.slot_index.into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerTakeLecternBookEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerTakeLecternBook(
                events::PlayerTakeLecternBookEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    window: Some(current_window(&self.player)),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerRecipeBookClickEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerRecipeBookClick(
                events::PlayerRecipeBookClickEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    recipe: self.recipe_id.contains(':').then(|| self.recipe_id.clone()),
                    grid: self.grid.iter().map(itemstack::to_java).collect(),
                    make_all: self.make_all,
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerRecipeBookClick(data) = data {
            self.make_all = data.make_all;
        }
    }
}

impl JavaEvent for CrafterCraftEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::CrafterCraft(events::CrafterCraftEvent {
                block: Some(place(&self.world, self.block_pos)),
                result: Some(itemstack::to_java(&self.result)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::CrafterCraft(data) = data {
            take_item(&mut self.result, data.result.as_ref());
        }
    }
}

fn level(enchantment: &Enchantment, level: i32) -> events::EnchantmentLevel {
    events::EnchantmentLevel {
        enchantment: enchantment.name.to_owned(),
        level,
    }
}

/// Fails for enchantments of data packs, which the server does not know.
fn enchantment(name: &str) -> Option<&'static Enchantment> {
    let enchantment = Enchantment::from_name(name);
    if enchantment.is_none() {
        warn!("A Java plugin wants an enchantment that is not there: {name}");
    }
    enchantment
}

/// The window of an enchanting table. Bukkit's events name its block, so there has to be one.
fn enchanting_table(player: &Player) -> Option<events::Window> {
    let window = current_window(player);
    (window.r#type == Some(WindowType::Enchantment as u32) && window.place.is_some())
        .then_some(window)
}

impl JavaEvent for PrepareItemEnchantEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PrepareItemEnchant(events::PrepareItemEnchantEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(enchanting_table(&self.player)?),
                item: Some(itemstack::to_java(&self.item)),
                offers: (0..3)
                    .map(|button| events::EnchantmentOffer {
                        cost: self.level_requirements[button],
                        enchantment: u8::try_from(self.enchantment_id[button])
                            .ok()
                            .and_then(Enchantment::from_id)
                            .map(|shown| level(shown, self.enchantment_level[button])),
                    })
                    .collect(),
                bookshelf_count: self.bookshelf_count,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::PrepareItemEnchant(data) = data else {
            return;
        };
        for (button, offer) in data.offers.iter().take(3).enumerate() {
            let shown = offer
                .enchantment
                .as_ref()
                .and_then(|shown| Some((enchantment(&shown.enchantment)?, shown.level)));
            self.level_requirements[button] = offer.cost;
            self.enchantment_id[button] = shown.map_or(-1, |(shown, _)| shown.id.into());
            self.enchantment_level[button] = shown.map_or(-1, |(_, level)| level);
        }
    }
}

impl JavaEvent for EnchantItemEvent {
    fn to_java(&self) -> Option<Event> {
        let (hint, hint_level) = self.hint?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EnchantItem(events::EnchantItemEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                window: Some(enchanting_table(&self.player)?),
                item: Some(itemstack::to_java(&self.item)),
                option: self.option,
                exp_level_cost: self.exp_level_cost,
                enchantments: self
                    .enchantments_to_add
                    .iter()
                    .map(|(added, of)| level(added, *of))
                    .collect(),
                hint: Some(level(hint, hint_level)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EnchantItem(data) = data {
            take_item(&mut self.item, data.item.as_ref());
            self.exp_level_cost = data.exp_level_cost;
            self.enchantments_to_add = data
                .enchantments
                .iter()
                .filter_map(|added| Some((enchantment(&added.enchantment)?, added.level)))
                .collect();
        }
    }
}

impl JavaEvent for FurnaceBurnEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::FurnaceBurn(events::FurnaceBurnEvent {
                block: Some(place(&self.world, self.block_pos)),
                fuel: Some(itemstack::to_java(&self.fuel)),
                burn_time: self.burn_time,
                is_burning: self.is_burning,
                consumes_fuel: self.consumes_fuel,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::FurnaceBurn(data) = data {
            self.burn_time = data.burn_time;
            self.is_burning = data.is_burning;
            self.consumes_fuel = data.consumes_fuel;
        }
    }
}

impl JavaEvent for FurnaceStartSmeltEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::FurnaceStartSmelt(events::FurnaceStartSmeltEvent {
                block: Some(place(&self.world, self.block_pos)),
                source: Some(itemstack::to_java(&self.source)),
                recipe: self.recipe_id.to_owned(),
                cooking_time: self.cooking_time,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, data: Data) {
        if let Data::FurnaceStartSmelt(data) = data {
            self.cooking_time = data.cooking_time;
        }
    }
}

impl JavaEvent for FurnaceSmeltEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::FurnaceSmelt(events::FurnaceSmeltEvent {
                block: Some(place(&self.world, self.block_pos)),
                source: Some(itemstack::to_java(&self.source)),
                result: Some(itemstack::to_java(&self.result)),
                recipe: self.recipe_id.to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::FurnaceSmelt(data) = data {
            take_item(&mut self.result, data.result.as_ref());
        }
    }
}

impl JavaEvent for FurnaceExtractEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::FurnaceExtract(events::FurnaceExtractEvent {
                block: Some(place(&self.player.world(), self.block_pos)),
                player_uuid: Some(self.player.gameprofile.id.into()),
                item: Some(itemstack::to_java(&self.item)),
                experience: self.exp_gained as i32,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, data: Data) {
        if let Data::FurnaceExtract(data) = data {
            self.exp_gained = data.experience as f32;
        }
    }
}

impl JavaEvent for BrewEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::Brew(events::BrewEvent {
                block: Some(place(&self.world, self.block_pos)),
                fuel_level: self.fuel_level.into(),
                results: self.results.iter().map(itemstack::to_java).collect(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::Brew(data) = data {
            for (slot, result) in self.results.iter_mut().enumerate() {
                take_item(result, data.results.get(slot));
            }
        }
    }
}

impl JavaEvent for BrewingStandFuelEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BrewingStandFuel(events::BrewingStandFuelEvent {
                block: Some(place(&self.world, self.block_pos)),
                fuel: Some(itemstack::to_java(&self.fuel)),
                fuel_power: self.fuel_power.into(),
                consumes_fuel: self.consumes_fuel,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BrewingStandFuel(data) = data {
            self.fuel_power = u16::try_from(data.fuel_power).unwrap_or(u16::MAX);
            self.consumes_fuel = data.consumes_fuel;
        }
    }
}

fn container(
    world: &World,
    position: BlockPos,
    entity: Option<&Arc<dyn EntityBase>>,
) -> events::Container {
    events::Container {
        block: Some(place(world, position)),
        entity: entity.map(|entity| state(entity.as_ref())),
    }
}

impl JavaEvent for InventoryMoveItemEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryMoveItem(events::InventoryMoveItemEvent {
                source: Some(container(
                    &self.world,
                    self.source_pos,
                    self.source_entity.as_ref(),
                )),
                destination: Some(container(
                    &self.world,
                    self.target_pos,
                    self.target_entity.as_ref(),
                )),
                item: Some(itemstack::to_java(&self.item)),
                is_pushed: self.is_pushed,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        self.hopper_waits = cancelled;
        if let Data::InventoryMoveItem(data) = data {
            take_item(&mut self.item, data.item.as_ref());
        }
    }
}

impl JavaEvent for InventoryPickupItemEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::InventoryPickupItem(
                events::InventoryPickupItemEvent {
                    container: Some(container(
                        &self.world,
                        self.block_pos,
                        self.container_entity.as_ref(),
                    )),
                    item: Some(state(self.item.as_ref())),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}
