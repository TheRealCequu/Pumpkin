//! Events of inventories. `InventoryEvents.java` is the other half.

use std::sync::PoisonError;

use pumpkin_core::{
    entity::player::Player,
    plugin::{
        inventory::{
            inventory_creative::InventoryCreativeEvent, inventory_drag::InventoryDragEvent,
            inventory_open::InventoryOpenEvent,
        },
        player::{
            inventory_close::{InventoryCloseEvent, InventoryCloseReason},
            inventory_interact::InventoryClickEvent,
        },
    },
};
use pumpkin_data::{item_stack::ItemStack, packet::CURRENT_MC_VERSION, screen::WindowType};
use pumpkin_protocol::java::server::play::SlotActionType;
use pumpkin_util::math::position::BlockPos;
use tracing::warn;

use super::{Connection, JavaEvent, listen};
use crate::{
    calls::itemstack,
    host::lock,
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
        place: position.map(|position| BlockPlace {
            world: Some(player.world().uuid.into()),
            x: position.0.x,
            y: position.0.y,
            z: position.0.z,
        }),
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
