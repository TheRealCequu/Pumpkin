//! Inventories. The server has all of them, and Java works on mirrors: `Mirrors.java` is the
//! other half.
//!
//! A mirror remembers what Java last saw. Java only sends the slots that plugins changed, and
//! each is written only if the server still has the item that Java saw there. Otherwise the
//! server keeps its item and Java gets it. So an item that moved on its own is never doubled.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
};

use pumpkin_core::{
    block::blocks::chests::unpack_loot_table,
    entity::{
        EntityBase,
        living::LivingEntity,
        player::{Player, held_calls::HeldCalls},
    },
};
use pumpkin_data::{data_component_impl::EquipmentSlot, item_stack::ItemStack};
use pumpkin_inventory::{
    SimpleInventory,
    inventory::Inventory,
    screen_handler::{ScreenHandler, SharedScreenHandler, ValidityCheck},
};
use pumpkin_util::math::position::BlockPos;
use tracing::warn;
use uuid::Uuid;

pub use super::screen::{close_screen, open_screen};
use crate::{
    calls::{self, itemstack},
    host::{
        access::{Access, claim_block, claim_entity, claim_player},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::{
        common,
        inventory::{ExchangeRequest, ExchangeResponse, ForgetRequest, Place, Slot, place::Kind},
    },
};

/// Minecraft's `EquipmentSlot` in its order.
const EQUIPMENT: [EquipmentSlot; 8] = [
    EquipmentSlot::MAIN_HAND,
    EquipmentSlot::OFF_HAND,
    EquipmentSlot::FEET,
    EquipmentSlot::LEGS,
    EquipmentSlot::CHEST,
    EquipmentSlot::HEAD,
    EquipmentSlot::BODY,
    EquipmentSlot::SADDLE,
];

/// Feet, legs, chest, head and off hand come after the 36 slots of a player.
const PLAYER_SIZE: usize = 41;

static MIRRORS: LazyLock<Mutex<HashMap<u64, Arc<Mutex<Mirror>>>>> = LazyLock::new(Mutex::default);

struct Mirror {
    source: Source,
    /// What Java has in each slot.
    seen: Vec<ItemStack>,
}

enum Source {
    // The player itself and not its id: one that joins again is another player, and one that
    // leaves is in no world any more when the plugins hear of it.
    Player(Weak<Player>),
    EnderChest(Weak<Player>),
    Equipment(Uuid),
    Entity(Uuid),
    // A chunk can be unloaded and come back with a new block entity.
    Block {
        world: Uuid,
        position: BlockPos,
        kind: &'static str,
    },
    Screen {
        player: Weak<Player>,
        screen: Weak<Mutex<dyn ScreenHandler>>,
        slots: Vec<i32>,
    },
    /// Made by a plugin. It is here as long as Java or a screen has it.
    Plugin(Arc<SimpleInventory>),
}

/// The cursor of a screen as a slot.
const CURSOR: i32 = -1;

/// An inventory for the time of one call.
enum Slots {
    Player(Arc<Player>),
    Inventory(Arc<dyn Inventory>),
    Equipment(Arc<dyn EntityBase>),
    Screen(Arc<Player>, SharedScreenHandler, Vec<i32>),
}

impl Slots {
    fn size(&self) -> usize {
        match self {
            Self::Player(_) => PLAYER_SIZE,
            Self::Inventory(inventory) => inventory.size(),
            Self::Equipment(_) => EQUIPMENT.len(),
            Self::Screen(_, _, slots) => slots.len(),
        }
    }

    fn get(&self, slot: usize) -> ItemStack {
        match self {
            Self::Player(player) => player.inventory().get_stack(slot),
            Self::Inventory(inventory) => inventory.get_stack(slot),
            Self::Equipment(entity) => entity
                .get_living_entity()
                .zip(EQUIPMENT.get(slot))
                .map_or_else(
                    || ItemStack::EMPTY.clone(),
                    |(living, slot)| lock(&living.entity_equipment).get(slot),
                ),
            Self::Screen(_, screen, slots) => {
                let screen = screen.lock().unwrap_or_else(PoisonError::into_inner);
                let behaviour = screen.get_behaviour();
                match slots.get(slot) {
                    Some(&CURSOR) => lock(&behaviour.cursor_stack).clone(),
                    Some(slot) => usize::try_from(*slot)
                        .ok()
                        .and_then(|slot| behaviour.slots.get(slot))
                        .map_or_else(|| ItemStack::EMPTY.clone(), |slot| slot.get_cloned_stack()),
                    None => ItemStack::EMPTY.clone(),
                }
            }
        }
    }

    /// Puts `new` in place of `old`. Returns whether `old` was still there.
    fn replace(&self, slot: usize, old: &ItemStack, new: &ItemStack) -> bool {
        let mut swap = |stack: &mut ItemStack| {
            let is_old = same(stack, old);
            if is_old {
                *stack = new.clone();
            }
            is_old
        };
        match self {
            // The next tick tells the client, also about armor and its attributes.
            Self::Player(player) => player.inventory().update_locked(slot, &mut swap),
            Self::Inventory(inventory) => {
                let written = inventory.update_stack(slot, &mut swap);
                if written {
                    inventory.mark_dirty();
                }
                written
            }
            Self::Equipment(entity) => {
                let Some((living, slot)) = entity.get_living_entity().zip(EQUIPMENT.get(slot))
                else {
                    return false;
                };
                let written = {
                    let mut equipment = lock(&living.entity_equipment);
                    let mut stack = equipment.get(slot);
                    let written = swap(&mut stack);
                    if written {
                        equipment.put(slot, stack);
                    }
                    written
                };
                if written {
                    living.send_equipment_changes(&[(slot.clone(), new.clone())]);
                }
                written
            }
            Self::Screen(player, screen, slots) => {
                // The mirror is locked, and the listeners would need it.
                let _held = HeldCalls::start_quietly(player);
                let mut screen = screen.lock().unwrap_or_else(PoisonError::into_inner);
                let behaviour = screen.get_behaviour();
                let written = match slots.get(slot) {
                    Some(&CURSOR) => swap(&mut lock(&behaviour.cursor_stack)),
                    Some(slot) => usize::try_from(*slot)
                        .ok()
                        .and_then(|slot| behaviour.slots.get(slot))
                        .is_some_and(|slot| slot.update_stack(&mut swap)),
                    None => false,
                };
                if written {
                    screen.send_content_updates();
                }
                written
            }
        }
    }

    /// The slot with what the screen makes out of the others, like the one of an anvil.
    fn result(&self) -> Option<usize> {
        let Self::Screen(_, screen, slots) = self else {
            return None;
        };
        let result = screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .result_slot()?;
        slots
            .iter()
            .position(|slot| usize::try_from(*slot) == Ok(result))
    }

    /// Lets an anvil or a crafting grid work out its result.
    fn work_out_result(&self) {
        if let Self::Screen(player, screen, _) = self {
            // The mirror is locked, and the listeners would need it.
            let _held = HeldCalls::start_quietly(player);
            let mut screen = screen.lock().unwrap_or_else(PoisonError::into_inner);
            screen.inputs_changed(player.as_ref());
            screen.send_content_updates();
        }
    }
}

/// Whether nothing would be lost or doubled if one took the place of the other.
fn same(a: &ItemStack, b: &ItemStack) -> bool {
    (a.is_empty() && b.is_empty()) || a.are_equal(b)
}

impl Source {
    fn new(place: &Place) -> CallResult<Self> {
        let player = |id: &common::Uuid| {
            claim_player(calls::id(Some(id))?, Access::Write).map(|player| Arc::downgrade(&player))
        };
        let kind = place.kind.as_ref().ok_or("a place is missing")?;
        Ok(match kind {
            Kind::Player(id) => Self::Player(player(id)?),
            Kind::EnderChest(id) => Self::EnderChest(player(id)?),
            Kind::Equipment(id) => Self::Equipment(calls::id(Some(id))?),
            Kind::Entity(id) => Self::Entity(calls::id(Some(id))?),
            Kind::Block(block) => {
                let world = calls::id(block.world.as_ref())?;
                let position = BlockPos::new(block.x, block.y, block.z);
                let kind = claim_block(world, &position, Access::Write)?
                    .get_block_entity(&position)
                    .ok_or("there is no block entity")?
                    .resource_location();
                Self::Block {
                    world,
                    position,
                    kind,
                }
            }
            Kind::Screen(place) => {
                let player = claim_player(calls::id(place.player.as_ref())?, Access::Write)?;
                let screen = find_screen(&player, place.window).ok_or("this screen is not open")?;
                Self::Screen {
                    player: Arc::downgrade(&player),
                    screen: Arc::downgrade(&screen),
                    slots: place.slots.clone(),
                }
            }
            Kind::Plugin(place) => {
                if place.size > MAX_PLUGIN_SIZE {
                    return Err("this inventory is too big".into());
                }
                Self::Plugin(Arc::new(SimpleInventory::new(place.size as usize)))
            }
        })
    }

    /// `None` if the inventory is not there any more.
    fn slots(&self) -> CallResult<Option<Slots>> {
        Ok(match self {
            Self::Player(player) => match player.upgrade() {
                Some(player) => {
                    claim_if_online(&player)?;
                    Some(Slots::Player(player))
                }
                None => None,
            },
            Self::EnderChest(player) => match player.upgrade() {
                Some(player) => {
                    claim_if_online(&player)?;
                    Some(Slots::Inventory(player.ender_chest_inventory.clone()))
                }
                None => None,
            },
            Self::Equipment(id) => claim_entity(*id, Access::Write)
                .ok()
                .map(|entity| Slots::Equipment(Arc::clone(&entity))),
            Self::Entity(id) => claim_entity(*id, Access::Write)
                .ok()
                .and_then(|entity| carried(entity.as_ref()))
                .map(Slots::Inventory),
            Self::Block {
                world,
                position,
                kind,
            } => {
                let world = claim_block(*world, position, Access::Write)?;
                world
                    .get_block_entity(position)
                    .filter(|block| block.resource_location() == *kind)
                    .and_then(|block| {
                        unpack_loot_table(&world, block.as_ref(), None);
                        block.get_inventory()
                    })
                    .map(Slots::Inventory)
            }
            Self::Screen {
                player,
                screen,
                slots,
            } => match player.upgrade().zip(screen.upgrade()) {
                Some((player, screen)) => {
                    claim_if_online(&player)?;
                    // The items of one that is closed went back to the player already.
                    is_usable(&player, &screen)
                        .then(|| Slots::Screen(player.clone(), screen, slots.clone()))
                }
                None => None,
            },
            Self::Plugin(inventory) => Some(Slots::Inventory(inventory.clone())),
        })
    }

    /// Whether the inventory is still there, for a screen that shows it.
    fn check(&self) -> ValidityCheck {
        match self {
            Self::Player(player) | Self::EnderChest(player) => {
                let player = player.clone();
                Box::new(move |_| {
                    player.upgrade().is_some_and(|player| {
                        crate::server().is_ok_and(|server| {
                            server
                                .get_player_by_uuid(player.gameprofile.id)
                                .is_some_and(|online| Arc::ptr_eq(&online, &player))
                        })
                    })
                })
            }
            Self::Entity(id) => {
                let id = *id;
                let find = move || {
                    let worlds = crate::server().ok()?.worlds.load();
                    let entity = worlds
                        .iter()
                        .find_map(|world| world.get_entity_by_uuid(id))?;
                    entity
                        .get_living_entity()
                        .is_none_or(LivingEntity::is_alive)
                        .then(|| carried(entity.as_ref()))?
                };
                let opened = find().map(|inventory| Arc::downgrade(&inventory));
                Box::new(move |_| {
                    let opened = opened.as_ref().and_then(Weak::upgrade);
                    opened
                        .zip(find())
                        .is_some_and(|(opened, live)| Arc::ptr_eq(&opened, &live))
                })
            }
            Self::Block {
                world, position, ..
            } => {
                let (world, position) = (*world, *position);
                let find = move || {
                    let worlds = crate::server().ok()?.worlds.load();
                    let world = worlds.iter().find(|known| known.uuid == world)?;
                    world.get_live_block_entity(&position)
                };
                let opened = find().map(|entity| Arc::downgrade(&entity));
                Box::new(move |_| {
                    let opened = opened.as_ref().and_then(Weak::upgrade);
                    opened
                        .zip(find())
                        .is_some_and(|(opened, live)| Arc::ptr_eq(&opened, &live))
                })
            }
            Self::Equipment(_) | Self::Screen { .. } | Self::Plugin(_) => Box::new(|_| true),
        }
    }
}

/// What a minecart, a boat or a donkey carries.
fn carried(entity: &dyn EntityBase) -> Option<Arc<dyn Inventory>> {
    entity.get_container_inventory().or_else(|| {
        let inventory = entity.get_mob()?.as_abstract_horse()?.inventory();
        Some(inventory as Arc<dyn Inventory>)
    })
}

/// More than any screen can show.
const MAX_PLUGIN_SIZE: u32 = 256;

fn find_screen(player: &Player, window: u32) -> Option<SharedScreenHandler> {
    if window == 0 {
        return Some(player.player_screen_handler.clone());
    }
    let current = lock(&player.current_screen_handler).clone();
    let id = current
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .sync_id();
    (u32::from(id) == window).then_some(current)
}

fn is_usable(player: &Player, screen: &SharedScreenHandler) -> bool {
    let own: SharedScreenHandler = player.player_screen_handler.clone();
    Arc::ptr_eq(&own, screen) || Arc::ptr_eq(&lock(&player.current_screen_handler), screen)
}

/// The inventory of a mirror for the slots of a screen, and whether it is still there later on.
pub fn shared(mirror: u64) -> CallResult<(Arc<dyn Inventory>, ValidityCheck)> {
    let mirror = lock(&MIRRORS)
        .get(&mirror)
        .cloned()
        .ok_or("the server does not know this mirror")?;
    let mirror = lock(&mirror);
    let slots = mirror.source.slots()?;
    let inventory: Arc<dyn Inventory> = match slots {
        Some(Slots::Player(player)) => player.inventory().clone(),
        Some(Slots::Inventory(inventory)) => inventory,
        Some(Slots::Equipment(_) | Slots::Screen(..)) => {
            return Err("no screen can show this".into());
        }
        None => return Err("the inventory is gone".into()),
    };
    Ok((inventory, mirror.source.check()))
}

/// Keeps other regions away from the inventory. A player that is just leaving belongs to none.
fn claim_if_online(player: &Player) -> CallResult<()> {
    let id = player.gameprofile.id;
    if crate::server()?.get_player_by_uuid(id).is_some() {
        let _claim = claim_player(id, Access::Write)?;
    }
    Ok(())
}

impl Mirror {
    /// Returns the slots where the server did not take the item of Java.
    fn write(&mut self, slots: &Slots, changed: &[Slot]) -> Vec<usize> {
        let mut refused = Vec::new();
        let result = slots.result();
        // The result comes last, so that the one of the plugin stays.
        let (results, inputs): (Vec<_>, Vec<_>) = changed
            .iter()
            .partition(|change| Some(change.slot as usize) == result);
        for change in inputs {
            self.write_slot(slots, change, &mut refused);
        }
        if let Some(result) = result.filter(|_| results.len() < changed.len()) {
            slots.work_out_result();
            if let (false, Some(seen)) = (results.is_empty(), self.seen.get_mut(result)) {
                *seen = slots.get(result);
            }
        }
        for change in results {
            self.write_slot(slots, change, &mut refused);
        }
        refused
    }

    fn write_slot(&mut self, slots: &Slots, change: &Slot, refused: &mut Vec<usize>) {
        let slot = change.slot as usize;
        let Some(seen) = self.seen.get_mut(slot) else {
            warn!("A Java plugin changed slot {slot}, which its inventory does not have");
            return;
        };
        let new = change
            .item
            .as_ref()
            .map_or_else(|| Ok(ItemStack::EMPTY.clone()), itemstack::from_java);
        match new {
            Ok(new) if slots.replace(slot, seen, &new) => {
                *seen = new;
                return;
            }
            Ok(new) => warn!(
                "A Java plugin changed {}x {} in slot {slot} to {}x {}, but there is {}x {} now. It stays",
                seen.item_count,
                seen.item.registry_key,
                new.item_count,
                new.item.registry_key,
                slots.get(slot).item_count,
                slots.get(slot).item.registry_key,
            ),
            Err(error) => {
                warn!("An item of a Java plugin was not put into slot {slot}: {error}");
            }
        }
        refused.push(slot);
    }

    /// The slots that are different in Java.
    fn news(&mut self, slots: &Slots, refused: &[usize]) -> Vec<Slot> {
        let mut news = Vec::new();
        for (slot, seen) in self.seen.iter_mut().enumerate() {
            let now = slots.get(slot);
            if same(seen, &now) && !refused.contains(&slot) {
                continue;
            }
            news.push(Slot {
                slot: slot as u32,
                item: Some(itemstack::to_java(&now)),
            });
            *seen = now;
        }
        news
    }
}

pub fn exchange(request: ExchangeRequest) -> CallResult<ExchangeResponse> {
    let known = lock(&MIRRORS).get(&request.mirror).cloned();
    let (mirror, is_new) = match (&request.open, known) {
        (Some(place), _) => {
            let source = Source::new(place)?;
            let mirror = Mirror {
                source,
                seen: Vec::new(),
            };
            (Arc::new(Mutex::new(mirror)), true)
        }
        (None, Some(mirror)) => (mirror, false),
        (None, None) => return Err("the server does not know this mirror".into()),
    };
    let mut open = lock(&mirror);
    let Some(slots) = open.source.slots()? else {
        lock(&MIRRORS).remove(&request.mirror);
        return Ok(ExchangeResponse {
            gone: true,
            ..Default::default()
        });
    };
    if is_new {
        open.seen = vec![ItemStack::EMPTY.clone(); slots.size()];
    }
    let refused = open.write(&slots, &request.changed);
    if let (Slots::Player(player), Some(selected)) = (&slots, request.selected) {
        select(player, selected)?;
    }
    let response = ExchangeResponse {
        gone: false,
        size: open.seen.len() as u32,
        changed: open.news(&slots, &refused),
        selected: match &slots {
            Slots::Player(player) => u32::from(player.inventory().get_selected_slot()),
            _ => 0,
        },
    };
    drop(open);
    if is_new {
        lock(&MIRRORS).insert(request.mirror, mirror);
    }
    Ok(response)
}

fn select(player: &Player, slot: u32) -> CallResult<()> {
    let slot = u8::try_from(slot)
        .ok()
        .filter(|slot| *slot < 9)
        .ok_or("this is no slot of the hotbar")?;
    player.inventory().set_selected_slot(slot);
    Ok(())
}

pub fn forget(request: ForgetRequest) -> CallResult<()> {
    let mut mirrors = lock(&MIRRORS);
    for mirror in &request.mirrors {
        mirrors.remove(mirror);
    }
    Ok(())
}

pub fn update_inventory(player: common::Uuid) -> CallResult<()> {
    let player = claim_player(calls::id(Some(&player))?, Access::Write)?;
    let screen = lock(&player.current_screen_handler).clone();
    screen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .sync_state();
    Ok(())
}

pub fn ask_about_result(player: common::Uuid) -> CallResult<()> {
    let player = claim_player(calls::id(Some(&player))?, Access::Write)?;
    let screen = lock(&player.current_screen_handler).clone();
    // It asks when it is dropped.
    let _held = HeldCalls::start(&player);
    screen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .inputs_changed(player.as_ref());
    Ok(())
}

#[cfg(test)]
mod tests {
    use pumpkin_data::item::Item;

    use super::*;

    const BREAD: &Item = &Item::BREAD;
    const DIAMOND: &Item = &Item::DIAMOND;

    fn sent(slot: u32, item: &ItemStack) -> Slot {
        Slot {
            slot,
            item: Some(itemstack::to_java(item)),
        }
    }

    #[test]
    fn an_item_that_moved_meanwhile_is_not_doubled() {
        let chest = Arc::new(SimpleInventory::new(2));
        chest.set_stack(0, ItemStack::new(5, DIAMOND));
        let slots = Slots::Inventory(chest.clone());
        let mut mirror = Mirror {
            source: Source::Entity(Uuid::nil()),
            seen: vec![ItemStack::EMPTY.clone(); 2],
        };
        mirror.news(&slots, &[]);

        // Somebody takes the diamonds out while a plugin puts one more on top of them.
        chest.set_stack(0, ItemStack::EMPTY.clone());
        let changes = [
            sent(0, &ItemStack::new(6, DIAMOND)),
            sent(1, &ItemStack::new(3, BREAD)),
        ];
        let refused = mirror.write(&slots, &changes);
        let news = mirror.news(&slots, &refused);

        assert!(chest.get_stack(0).is_empty());
        assert!(chest.get_stack(1).are_equal(&ItemStack::new(3, BREAD)));
        assert_eq!(news, [sent(0, ItemStack::EMPTY)]);
    }

    #[test]
    fn a_refused_item_is_corrected_even_if_the_server_changed_nothing() {
        let chest = Arc::new(SimpleInventory::new(1));
        let slots = Slots::Inventory(chest);
        let mut mirror = Mirror {
            source: Source::Entity(Uuid::nil()),
            seen: vec![ItemStack::EMPTY.clone()],
        };
        let mut broken = sent(0, &ItemStack::new(1, BREAD));
        broken.item.as_mut().expect("bread").item_nbt.truncate(3);

        let refused = mirror.write(&slots, &[broken]);

        assert_eq!(mirror.news(&slots, &refused), [sent(0, ItemStack::EMPTY)]);
    }
}
