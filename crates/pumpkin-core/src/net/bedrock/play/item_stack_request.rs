#[allow(clippy::wildcard_imports)]
use super::*;
use crate::block::entities::banner::banner_pattern_to_bedrock_code;
use crate::entity::player::held_calls::HeldCalls;
use pumpkin_data::screen::WindowType;
use pumpkin_inventory::mount_screen_handler::MountScreenHandler;
use pumpkin_inventory::screen_handler::SharedScreenHandler;
use pumpkin_inventory::{
    anvil::anvil_screen_handler::AnvilScreenHandler,
    beacon_screen_handler::BeaconScreenHandler,
    cartography_table_screen_handler::CartographyTableScreenHandler,
    crafting::crafting_screen_handler::CraftingTableScreenHandler,
    enchanting::enchanting_screen_handler::EnchantingTableScreenHandler,
    grindstone_screen_handler::GrindstoneScreenHandler,
    loom_screen_handler::{LoomScreenHandler, get_selectable_patterns},
    player::player_screen_handler::PlayerScreenHandler,
    smithing_table_screen_handler::SmithingTableScreenHandler,
    stonecutter_screen_handler::StonecutterScreenHandler,
};
use pumpkin_protocol::bedrock::server::item_stack_request::{
    ItemStackRequestAction, ItemStackRequestSlotInfo,
};
use pumpkin_protocol::{
    codec::item_stack_seralizer::ItemStackSerializer, java::client::play::CSetCursorItem,
};
use std::sync::MutexGuard;

fn can_insert_stack(handler: &dyn ScreenHandler, index: usize, stack: &ItemStack) -> bool {
    let slot = &handler.get_behaviour().slots[index];
    handler.get_behaviour().can_put_in_slot(index)
        && slot.can_insert(stack)
        && stack.item_count <= slot.get_max_item_count_for_stack(stack)
}

/// Whether the player may take from `slot`. The cursor and what the request itself created are
/// in no slot of the screen.
fn can_take_from(
    player: &Player,
    handler: &dyn ScreenHandler,
    slot: &ItemStackRequestSlotInfo,
    created_item: Option<&Created>,
) -> bool {
    if is_created(slot, created_item) {
        return true;
    }
    map_bedrock_container_slot(handler, slot.container_name.container_name, slot.slot_id)
        .is_none_or(|index| {
            let behaviour = handler.get_behaviour();
            behaviour.can_grab_from_slot(index) && behaviour.slots[index].can_take_items(player)
        })
}

/// Whether `slot` may give up its stack and accept `incoming`, like a vanilla slot click.
fn can_swap_into(
    player: &Arc<Player>,
    screen_handler: &dyn ScreenHandler,
    slot: &ItemStackRequestSlotInfo,
    incoming: &ItemStack,
) -> bool {
    let Some(screen_slot) = map_bedrock_container_slot(
        screen_handler,
        slot.container_name.container_name,
        slot.slot_id,
    ) else {
        return true;
    };
    can_take_from(player, screen_handler, slot, None)
        && (incoming.is_empty() || can_insert_stack(screen_handler, screen_slot, incoming))
}

/// Items that a request has made or paid for and that lie in no slot yet.
#[derive(Clone)]
struct Created {
    stack: ItemStack,
    /// Can be more than a stack holds.
    count: u32,
    /// Taken from the creative inventory, so nobody misses what is left of it.
    is_creative: bool,
}

impl Created {
    fn new(stack: ItemStack) -> Self {
        Self {
            count: u32::from(stack.item_count),
            stack,
            is_creative: false,
        }
    }

    /// The next of the stacks it makes up. Larger ones could not be saved.
    fn as_stack(&self) -> ItemStack {
        let most = self.stack.get_max_stack_size();
        self.stack
            .copy_with_count(u8::try_from(self.count).map_or(most, |count| count.min(most)))
    }
}

/// Sends what [`ScreenHandler::update_to_client`] leaves out for a Bedrock client.
fn send_cursor_and_grid(
    client: &BedrockClient,
    player: &Player,
    screen_handler: &dyn ScreenHandler,
) {
    /// The container of the cursor and the crafting grid, and the grid's first slot in it.
    const WINDOW_ID_UI: u32 = 124;
    const PLAYER_GRID_START: u32 = 28;

    let behaviour = screen_handler.get_behaviour();
    let cursor = behaviour
        .cursor_stack
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    player.enqueue_cursor_packet(&CSetCursorItem::new(&ItemStackSerializer::from(cursor)));
    if screen_handler.as_any().is::<PlayerScreenHandler>() {
        for (slot, target) in behaviour.slots[1..5].iter().zip(PLAYER_GRID_START..) {
            let target = (WINDOW_ID_UI, ContainerName::CraftingInput, target);
            send_bedrock_inventory_slot(client, target, &slot.get_cloned_stack());
        }
    }
}

/// Gives the player what its request made and did not put anywhere.
fn give_created(player: &Player, created_item: &mut Option<Created>) {
    let Some(mut created) = created_item.take() else {
        return;
    };
    if created.is_creative {
        return;
    }
    while created.count > 0 {
        let stack = created.as_stack();
        created.count -= u32::from(stack.item_count);
        player.inventory().offer_or_drop_stack(stack, player);
    }
}

/// Takes the output once more. Returns `false` when the ingredients no longer produce it.
fn take_crafted_output(
    player: &Player,
    output_slot: &Arc<dyn pumpkin_inventory::slot::Slot>,
    crafted: &mut Option<Created>,
) -> bool {
    let current = output_slot.get_cloned_stack();
    if current.is_empty()
        || crafted
            .as_ref()
            .is_some_and(|crafted| !current.are_items_and_components_equal(&crafted.stack))
    {
        return false;
    }
    output_slot.on_take_item(player, &current);
    match crafted {
        Some(crafted) => crafted.count += u32::from(current.item_count),
        None => *crafted = Some(Created::new(current)),
    }
    true
}

/// Locks the menu again after listeners were called, and tells whether the player still uses it.
fn reopen<'a>(
    player: &'a Player,
    menu: &'a SharedScreenHandler,
) -> (
    HeldCalls<'a>,
    MutexGuard<'a, dyn ScreenHandler + 'static>,
    bool,
) {
    let held = HeldCalls::start(player);
    let is_still_open = player.is_current_screen(menu);
    let handler = menu
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let can_use = is_still_open && handler.can_use(player);
    (held, handler, can_use)
}

/// Pays for the result of a menu when `source` is one, before anything moves out of it. The items
/// are created ones from then on, so the returned slot replaces `source`. `None` when there is no
/// result or the player may not take it.
fn pay_for_output(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    source: &ItemStackRequestSlotInfo,
    created_item: &mut Option<Created>,
    updates: &mut Vec<SlotUpdate>,
) -> Option<ItemStackRequestSlotInfo> {
    let Some(output) = get_output_screen_slot(screen_handler, source).filter(|slot| {
        !is_created(source, created_item.as_ref()) && computed_output(screen_handler) == Some(*slot)
    }) else {
        return Some(source.clone());
    };
    // An earlier action of the request can have changed the ingredients.
    refresh_output(player, screen_handler);
    let slot = screen_handler.get_behaviour().slots[output].clone();
    let stack = slot.get_cloned_stack();
    if stack.is_empty() || !can_take_from(player, screen_handler, source, None) {
        return None;
    }
    if !has_crafting_grid(screen_handler) {
        // A plugin can have put it there without any ingredients.
        slot.set_stack(ItemStack::EMPTY.clone());
    }
    slot.on_take_item(player, &stack);
    refresh_output(player, screen_handler);
    record_specialized_container_input_updates(screen_handler, updates);
    give_created(player, created_item);
    *created_item = Some(Created::new(stack));
    Some(ItemStackRequestSlotInfo {
        container_name: FullContainerName {
            container_name: ContainerName::CreatedOutput,
            dynamic_id: None,
        },
        slot_id: source.slot_id,
        stack_id: source.stack_id,
    })
}

/// Whether `source` holds an ingredient of the open menu. The menu itself uses them up when its
/// result is taken, so a client that reports it must not pay again.
fn is_menu_ingredient(
    screen_handler: &dyn ScreenHandler,
    source: &ItemStackRequestSlotInfo,
) -> bool {
    let own_slots = match screen_handler.window_type() {
        _ if screen_handler.as_any().is::<PlayerScreenHandler>() => 5,
        Some(
            WindowType::Crafting
            | WindowType::Anvil
            | WindowType::Grindstone
            | WindowType::Stonecutter
            | WindowType::Loom
            | WindowType::Smithing
            | WindowType::CartographyTable
            | WindowType::Enchantment
            | WindowType::Merchant,
        ) => screen_handler
            .get_behaviour()
            .slots
            .len()
            .saturating_sub(PlayerInventory::MAIN_SIZE),
        _ => 0,
    };
    map_bedrock_container_slot(
        screen_handler,
        source.container_name.container_name,
        source.slot_id,
    )
    .is_some_and(|slot| slot < own_slots)
}

impl BedrockClient {
    #[allow(clippy::too_many_lines)]
    pub fn handle_item_stack_request(
        &self,
        player: &Arc<Player>,
        packet: pumpkin_protocol::bedrock::server::item_stack_request::SItemStackRequest,
    ) {
        use pumpkin_protocol::bedrock::client::item_stack_response::{
            CItemStackResponse, ItemStackResponseContainerInfo, ItemStackResponseInfo,
            ItemStackResponseSlotInfo,
        };
        let (responses, inventory_updated) = {
            let current_screen_handler = player
                .current_screen_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let mut held = HeldCalls::start(player);
            let mut screen_handler = current_screen_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);

            let mut can_use = screen_handler.can_use(player.as_ref());
            let mut responses = Vec::with_capacity(packet.requests.len());
            let mut has_failed = false;

            for mut request in packet.requests {
                let mut created_item: Option<Created> = None;
                let mut beacon_paid = false;
                let mut updates = Vec::new();
                let mut result = 0u8; // 0 = Success, 1 = Error

                if !can_use
                    || player.gamemode.load() == GameMode::Spectator
                    || player.living_entity.is_dead_or_dying()
                    || request
                        .actions
                        .iter()
                        .any(|action| touches_unroutable_slot(&*screen_handler, action))
                    || crafts_from_outside_the_grid(&*screen_handler, &request.actions)
                {
                    tracing::debug!(
                        "Item stack request of a dead player, a spectator or for a slot outside the open screen"
                    );
                    result = 1;
                    request.actions.clear();
                }

                for action in request.actions {
                    if screen_handler.result_slot().is_some() && player.has_result_listeners() {
                        // The action before can have changed what is in the menu.
                        refresh_output(player, &mut *screen_handler);
                        drop(screen_handler);
                        drop(held);
                        (held, screen_handler, can_use) = reopen(player, &current_screen_handler);
                        if !can_use {
                            result = 1;
                            break;
                        }
                    }
                    match action {
                        ItemStackRequestAction::CraftCreative {
                            creative_item_id,
                            repetitions,
                        } => {
                            if player.gamemode.load() != GameMode::Creative {
                                tracing::debug!(
                                    "Non-creative player attempted CraftCreative item stack request"
                                );
                                result = 1;
                                break;
                            }
                            let index = (creative_item_id.0.saturating_sub(1)) as usize;
                            if index < pumpkin_data::bedrock_creative::CREATIVE_ENTRIES.len() {
                                let entry = pumpkin_data::bedrock_creative::CREATIVE_ENTRIES[index];
                                if let Some(mapping) =
                                    pumpkin_data::item::JavaToBedrockItemMapping::from_bedrock(
                                        entry.item_id,
                                        entry.item_aux_value,
                                    )
                                {
                                    // Bedrock `repetitions` represents how many stacks to create; use the item's max stack size
                                    let max_stack =
                                        ItemStack::static_new_java(1, mapping.java_item)
                                            .get_max_stack_size();
                                    let count = ((max_stack as u16) * (repetitions as u16))
                                        .min(u8::MAX as u16)
                                        as u8;
                                    created_item = Some(Created {
                                        is_creative: true,
                                        ..Created::new(ItemStack::new(count, mapping.java_item))
                                    });
                                } else {
                                    tracing::warn!(
                                        "Failed to map bedrock item id {} and data {} to Java item",
                                        entry.item_id,
                                        entry.item_aux_value
                                    );
                                    result = 1;
                                    break;
                                }
                            } else {
                                tracing::warn!(
                                    "Creative item index {} out of bounds (len: {})",
                                    index,
                                    pumpkin_data::bedrock_creative::CREATIVE_ENTRIES.len()
                                );
                                result = 1;
                                break;
                            }
                        }
                        ItemStackRequestAction::Take {
                            count,
                            source,
                            destination,
                        }
                        | ItemStackRequestAction::Place {
                            count,
                            source,
                            destination,
                        } => {
                            if source.container_name.container_name
                                == destination.container_name.container_name
                                && source.slot_id == destination.slot_id
                            {
                                tracing::debug!("Take/Place with identical source and destination");
                                result = 1;
                                break;
                            }
                            let Some(source_slot) = pay_for_output(
                                player,
                                &mut *screen_handler,
                                &source,
                                &mut created_item,
                                &mut updates,
                            ) else {
                                result = 1;
                                break;
                            };
                            let mut source_stack = get_slot_stack(
                                &*screen_handler,
                                &source_slot,
                                created_item.as_ref(),
                            );
                            if source_stack.is_empty() && created_item.is_none() {
                                tracing::debug!("Source stack is empty in Take/Place");
                                result = 1;
                                break;
                            }
                            if !can_take_from(
                                player,
                                &*screen_handler,
                                &source_slot,
                                created_item.as_ref(),
                            ) {
                                result = 1;
                                break;
                            }
                            let count = count.min(source_stack.item_count);
                            if count > 0 {
                                let old_dest_stack = get_slot_stack(
                                    &*screen_handler,
                                    &destination,
                                    created_item.as_ref(),
                                );
                                let mut dest_stack = old_dest_stack.clone();
                                if dest_stack.is_empty() {
                                    if count > source_stack.get_max_stack_size() {
                                        result = 1;
                                        break;
                                    }
                                    dest_stack = source_stack.copy_with_count(count);
                                } else if dest_stack.are_items_and_components_equal(&source_stack) {
                                    let merged = dest_stack.item_count.saturating_add(count);
                                    if merged > dest_stack.get_max_stack_size() {
                                        result = 1;
                                        break;
                                    }
                                    dest_stack.item_count = merged;
                                } else {
                                    tracing::debug!(
                                        "Destination stack is not compatible with source stack"
                                    );
                                    result = 1;
                                    break;
                                }

                                if let Some(dest_screen_slot) = map_bedrock_container_slot(
                                    &*screen_handler,
                                    destination.container_name.container_name,
                                    destination.slot_id,
                                ) && !can_insert_stack(
                                    &*screen_handler,
                                    dest_screen_slot,
                                    &dest_stack,
                                ) {
                                    result = 1;
                                    break;
                                }

                                let merchant_result = screen_handler.window_type()
                                    == Some(pumpkin_data::screen::WindowType::Merchant)
                                    && !is_created(&source_slot, created_item.as_ref())
                                    && get_output_screen_slot(&*screen_handler, &source).is_some();
                                if merchant_result {
                                    if count != source_stack.item_count {
                                        result = 1;
                                        break;
                                    }
                                    let Some(handler) = screen_handler
                                    .as_any_mut()
                                    .downcast_mut::<pumpkin_inventory::merchant::merchant_screen_handler::MerchantScreenHandler>()
                                else {
                                    result = 1;
                                    break;
                                };
                                    if !handler.complete_bedrock_trade(player.as_ref()) {
                                        result = 1;
                                        break;
                                    }

                                    if !put_into_slot(
                                        player,
                                        handler,
                                        &destination,
                                        &old_dest_stack,
                                        &dest_stack,
                                        count,
                                    ) {
                                        result = 1;
                                        break;
                                    }
                                    for (container_name, slot_id, screen_slot) in [
                                        (ContainerName::Trade2Ingredient1, 4, 0),
                                        (ContainerName::Trade2Ingredient2, 5, 1),
                                        (ContainerName::Trade2ResultPreview, 50, 2),
                                    ] {
                                        let stack = handler.get_behaviour().slots[screen_slot]
                                            .get_cloned_stack();
                                        record_update(
                                            &mut updates,
                                            FullContainerName {
                                                container_name,
                                                dynamic_id: None,
                                            },
                                            slot_id,
                                            &stack,
                                        );
                                    }
                                    record_update(
                                        &mut updates,
                                        source.container_name.clone(),
                                        source.slot_id,
                                        ItemStack::EMPTY,
                                    );
                                    record_update(
                                        &mut updates,
                                        destination.container_name.clone(),
                                        destination.slot_id,
                                        &dest_stack,
                                    );
                                    continue;
                                }

                                let output = get_output_screen_slot(&*screen_handler, &source)
                                    .filter(|_| !is_created(&source_slot, created_item.as_ref()))
                                    .map(|slot| screen_handler.get_behaviour().slots[slot].clone());

                                let old_source_stack = source_stack.clone();
                                source_stack.decrement(count);
                                let source_stack = if source_stack.is_empty() {
                                    ItemStack::EMPTY.clone()
                                } else {
                                    source_stack
                                };

                                if !update_source_stack(
                                    player,
                                    &mut *screen_handler,
                                    &source_slot,
                                    &mut created_item,
                                    &old_source_stack,
                                    &source_stack,
                                ) {
                                    result = 1;
                                    break;
                                }
                                if let Some(output) = output {
                                    let taken = old_source_stack.copy_with_count(count);
                                    output.on_take_item(player.as_ref(), &taken);
                                }
                                if !put_into_slot(
                                    player,
                                    &mut *screen_handler,
                                    &destination,
                                    &old_dest_stack,
                                    &dest_stack,
                                    count,
                                ) {
                                    result = 1;
                                    break;
                                }

                                record_update(
                                    &mut updates,
                                    source.container_name.clone(),
                                    source.slot_id,
                                    &source_stack,
                                );
                                record_update(
                                    &mut updates,
                                    destination.container_name.clone(),
                                    destination.slot_id,
                                    &dest_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::Swap { slot1, slot2 } => {
                            if get_output_screen_slot(&*screen_handler, &slot1).is_some()
                                || get_output_screen_slot(&*screen_handler, &slot2).is_some()
                            {
                                result = 1;
                                break;
                            }

                            let stack1 =
                                get_slot_stack(&*screen_handler, &slot1, created_item.as_ref());
                            let stack2 =
                                get_slot_stack(&*screen_handler, &slot2, created_item.as_ref());

                            if !can_swap_into(player, &*screen_handler, &slot1, &stack2)
                                || !can_swap_into(player, &*screen_handler, &slot2, &stack1)
                            {
                                result = 1;
                                break;
                            }

                            if !swap_slot_stacks(
                                player,
                                &mut *screen_handler,
                                (&slot1, &stack1),
                                (&slot2, &stack2),
                            ) {
                                result = 1;
                                break;
                            }

                            record_update(
                                &mut updates,
                                slot1.container_name.clone(),
                                slot1.slot_id,
                                &stack2,
                            );
                            record_update(
                                &mut updates,
                                slot2.container_name.clone(),
                                slot2.slot_id,
                                &stack1,
                            );
                        }
                        ItemStackRequestAction::Drop {
                            count,
                            source,
                            randomly: _,
                        } => {
                            let Some(source_slot) = pay_for_output(
                                player,
                                &mut *screen_handler,
                                &source,
                                &mut created_item,
                                &mut updates,
                            ) else {
                                result = 1;
                                break;
                            };
                            let mut source_stack = get_slot_stack(
                                &*screen_handler,
                                &source_slot,
                                created_item.as_ref(),
                            );
                            // A trade is paid when its result is taken, which a drop is not.
                            let unpaid = screen_handler.window_type() == Some(WindowType::Merchant)
                                && get_output_screen_slot(&*screen_handler, &source).is_some();
                            if source_stack.is_empty()
                                || unpaid
                                || !can_take_from(
                                    player,
                                    &*screen_handler,
                                    &source_slot,
                                    created_item.as_ref(),
                                )
                            {
                                result = 1;
                                break;
                            }
                            let output = get_output_screen_slot(&*screen_handler, &source)
                                .filter(|_| !is_created(&source_slot, created_item.as_ref()))
                                .map(|slot| screen_handler.get_behaviour().slots[slot].clone());
                            let count = count.min(source_stack.item_count);
                            if count > 0 {
                                let old_source_stack = source_stack.clone();
                                source_stack.decrement(count);
                                let source_stack = if source_stack.is_empty() {
                                    ItemStack::EMPTY.clone()
                                } else {
                                    source_stack
                                };

                                if !update_source_stack(
                                    player,
                                    &mut *screen_handler,
                                    &source_slot,
                                    &mut created_item,
                                    &old_source_stack,
                                    &source_stack,
                                ) {
                                    result = 1;
                                    break;
                                }
                                let taken = old_source_stack.copy_with_count(count);
                                if let Some(output) = output {
                                    output.on_take_item(player.as_ref(), &taken);
                                }
                                InventoryPlayer::drop_item(player.as_ref(), taken, false);

                                record_update(
                                    &mut updates,
                                    source.container_name.clone(),
                                    source.slot_id,
                                    &source_stack,
                                );
                            }
                        }
                        // The payment is gone already.
                        ItemStackRequestAction::Destroy { count: _, source }
                        | ItemStackRequestAction::Consume { count: _, source }
                            if beacon_paid
                                && source.container_name.container_name
                                    == ContainerName::BeaconPayment => {}
                        ItemStackRequestAction::Consume { count: _, source }
                            if is_menu_ingredient(&*screen_handler, &source) =>
                        {
                            let stack =
                                get_slot_stack(&*screen_handler, &source, created_item.as_ref());
                            record_update(
                                &mut updates,
                                source.container_name.clone(),
                                source.slot_id,
                                &stack,
                            );
                        }
                        ItemStackRequestAction::Destroy { count, source }
                        | ItemStackRequestAction::Consume { count, source } => {
                            let mut source_stack =
                                get_slot_stack(&*screen_handler, &source, created_item.as_ref());
                            if source_stack.is_empty()
                                || !can_take_from(
                                    player,
                                    &*screen_handler,
                                    &source,
                                    created_item.as_ref(),
                                )
                            {
                                result = 1;
                                break;
                            }
                            let count = count.min(source_stack.item_count);
                            if count > 0 {
                                let old_source_stack = source_stack.clone();
                                source_stack.decrement(count);
                                let source_stack = if source_stack.is_empty() {
                                    ItemStack::EMPTY.clone()
                                } else {
                                    source_stack
                                };

                                if !update_source_stack(
                                    player,
                                    &mut *screen_handler,
                                    &source,
                                    &mut created_item,
                                    &old_source_stack,
                                    &source_stack,
                                ) {
                                    result = 1;
                                    break;
                                }

                                record_update(
                                    &mut updates,
                                    source.container_name.clone(),
                                    source.slot_id,
                                    &source_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::CraftRecipe {
                            recipe_id,
                            repetitions,
                        }
                        | ItemStackRequestAction::CraftRecipeAuto {
                            recipe_id,
                            repetitions,
                        } => {
                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Merchant)
                            {
                                let Some(handler) = screen_handler
                                .as_any_mut()
                                .downcast_mut::<pumpkin_inventory::merchant::merchant_screen_handler::MerchantScreenHandler>()
                            else {
                                result = 1;
                                break;
                            };
                                let trade = recipe_id.0.saturating_sub(1) as usize;
                                if trade >= handler.offers.len() {
                                    result = 1;
                                    break;
                                }
                                handler.set_selected_offer(trade);
                                for (container_name, slot_id, screen_slot) in [
                                    (ContainerName::Trade2Ingredient1, 4, 0),
                                    (ContainerName::Trade2Ingredient2, 5, 1),
                                    (ContainerName::Trade2ResultPreview, 50, 2),
                                ] {
                                    let stack = handler.get_behaviour().slots[screen_slot]
                                        .get_cloned_stack();
                                    record_update(
                                        &mut updates,
                                        FullContainerName {
                                            container_name,
                                            dynamic_id: None,
                                        },
                                        slot_id,
                                        &stack,
                                    );
                                }
                                continue;
                            }

                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Stonecutter)
                            {
                                let Some(handler) = screen_handler
                                    .as_any_mut()
                                    .downcast_mut::<StonecutterScreenHandler>()
                                else {
                                    result = 1;
                                    break;
                                };
                                let input_stack = handler.input_inventory.get_stack(0);
                                if input_stack.is_empty() {
                                    result = 1;
                                    break;
                                }
                                let available = handler.get_available_recipes(&input_stack);
                                let server = player.world().server.upgrade();
                                let recipe_idx =
                                    crate::net::bedrock::recipe::stonecutter_output_for_recipe_id(
                                        server.as_deref().map(|s| s.recipe_manager.as_ref()),
                                        recipe_id.0,
                                    )
                                    .and_then(|(out_id, out_aux)| {
                                        available.iter().position(|r| {
                                            let item_id = r
                                                .result_id
                                                .strip_prefix("minecraft:")
                                                .unwrap_or(&r.result_id);
                                            pumpkin_data::item::Item::from_registry_key(item_id)
                                                .and_then(|item| {
                                                    pumpkin_data::item::JavaToBedrockItemMapping::from_java_item_id(
                                                        item.id,
                                                    )
                                                })
                                                .is_some_and(|m| {
                                                    m.bedrock_item.id == out_id
                                                        && m.bedrock_data == out_aux
                                                })
                                        })
                                    })
                                    .or_else(|| {
                                        ((recipe_id.0 as usize) < available.len())
                                            .then_some(recipe_id.0 as usize)
                                    });

                                let Some(idx) = recipe_idx else {
                                    result = 1;
                                    break;
                                };

                                handler.set_selected_recipe(idx as u8);
                                handler.update_output();

                                let output_slot = handler.get_behaviour().slots[1].clone();
                                let mut crafted = None;
                                for _ in 0..repetitions.max(1) {
                                    if !take_crafted_output(player, &output_slot, &mut crafted) {
                                        break;
                                    }
                                }
                                let Some(crafted) = crafted else {
                                    result = 1;
                                    break;
                                };
                                give_created(player, &mut created_item);
                                created_item = Some(crafted);
                                record_specialized_container_input_updates(
                                    &*screen_handler,
                                    &mut updates,
                                );
                                continue;
                            }

                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Enchantment)
                            {
                                let button_id = if recipe_id.0 < 3 {
                                    recipe_id.0 as i32
                                } else {
                                    recipe_id.0.saturating_sub(1) as i32
                                };
                                drop(screen_handler);
                                drop(held);
                                let enchanted =
                                    player.enchant_item(&current_screen_handler, button_id);
                                (held, screen_handler, can_use) =
                                    reopen(player, &current_screen_handler);
                                if enchanted && can_use {
                                    let enchanted_item =
                                        screen_handler.get_behaviour().slots[0].get_cloned_stack();
                                    let lapis_item =
                                        screen_handler.get_behaviour().slots[1].get_cloned_stack();
                                    record_update(
                                        &mut updates,
                                        FullContainerName {
                                            container_name: ContainerName::EnchantingInput,
                                            dynamic_id: None,
                                        },
                                        0,
                                        &enchanted_item,
                                    );
                                    record_update(
                                        &mut updates,
                                        FullContainerName {
                                            container_name: ContainerName::EnchantingMaterial,
                                            dynamic_id: None,
                                        },
                                        1,
                                        &lapis_item,
                                    );
                                } else {
                                    result = 1;
                                    break;
                                }
                                continue;
                            }

                            if !has_crafting_grid(&*screen_handler)
                                && computed_output(&*screen_handler).is_some()
                            {
                                // The result shows already and is paid when it is taken.
                                continue;
                            }

                            if repetitions > 0 {
                                if !has_crafting_grid(&*screen_handler) {
                                    result = 1;
                                    break;
                                }
                                refresh_output(player, &mut *screen_handler);
                                let output_slot = screen_handler.get_behaviour().slots[0].clone();
                                if repetitions > output_slot.get_max_item_count() {
                                    result = 1;
                                    break;
                                }
                                let mut crafted = None;
                                for _ in 0..repetitions {
                                    if !take_crafted_output(player, &output_slot, &mut crafted) {
                                        break;
                                    }
                                    if player.has_result_listeners() {
                                        drop(screen_handler);
                                        drop(held);
                                        (held, screen_handler, can_use) =
                                            reopen(player, &current_screen_handler);
                                        if !can_use {
                                            break;
                                        }
                                    }
                                }
                                let Some(crafted) = crafted else {
                                    result = 1;
                                    break;
                                };
                                give_created(player, &mut created_item);
                                created_item = Some(crafted);
                                record_specialized_container_input_updates(
                                    &*screen_handler,
                                    &mut updates,
                                );
                            }
                        }
                        ItemStackRequestAction::BeaconPayment {
                            primary_effect_id,
                            secondary_effect_id,
                        } => {
                            let Some(beacon_handler) = screen_handler
                                .as_any_mut()
                                .downcast_mut::<BeaconScreenHandler>()
                            else {
                                result = 1;
                                break;
                            };
                            if beacon_handler.can_use(player.as_ref())
                                && beacon_handler.update_effects(
                                    player.as_ref(),
                                    (primary_effect_id.0 > 0).then(|| primary_effect_id.0 - 1),
                                    (secondary_effect_id.0 > 0).then(|| secondary_effect_id.0 - 1),
                                )
                            {
                                beacon_paid = true;
                                let payment_stack =
                                    beacon_handler.get_behaviour().slots[0].get_stack();
                                record_update(
                                    &mut updates,
                                    FullContainerName {
                                        container_name: ContainerName::BeaconPayment,
                                        dynamic_id: None,
                                    },
                                    0,
                                    &payment_stack,
                                );
                            } else {
                                result = 1;
                                break;
                            }
                        }
                        ItemStackRequestAction::MineBlock {
                            hotbar_slot,
                            predicted_durability: _,
                            stack_id: _,
                        } => {
                            if (0..9).contains(&hotbar_slot.0)
                                && let Some(screen_slot) = map_bedrock_container_slot(
                                    &*screen_handler,
                                    ContainerName::HotBar,
                                    hotbar_slot.0 as u8,
                                )
                            {
                                let current_stack = screen_handler.get_behaviour().slots
                                    [screen_slot]
                                    .get_cloned_stack();
                                record_update(
                                    &mut updates,
                                    FullContainerName {
                                        container_name: ContainerName::HotBar,
                                        dynamic_id: None,
                                    },
                                    hotbar_slot.0 as u8,
                                    &current_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::Optional {
                            recipe_id: _,
                            filter_string_index,
                        } => {
                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Anvil)
                                && let Some(anvil) = screen_handler
                                    .as_any_mut()
                                    .downcast_mut::<AnvilScreenHandler>()
                            {
                                let name = if filter_string_index >= 0
                                    && (filter_string_index as usize) < request.filter_strings.len()
                                {
                                    &request.filter_strings[filter_string_index as usize]
                                } else if let Some(first) = request.filter_strings.first() {
                                    first
                                } else {
                                    ""
                                };
                                anvil.set_item_name(name, player.has_infinite_materials());
                                let result_stack = anvil.inventory.get_stack(2);
                                record_preview_update(
                                    &mut updates,
                                    ContainerName::AnvilResultPreview,
                                    2,
                                    &result_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::Grindstone {
                            recipe_id: _,
                            repair_cost: _,
                            repetitions: _,
                        } => {
                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Grindstone)
                                && let Some(grindstone) = screen_handler
                                    .as_any_mut()
                                    .downcast_mut::<GrindstoneScreenHandler>()
                            {
                                grindstone.create_result();
                                let result_stack = grindstone.inventory.get_stack(2);
                                record_preview_update(
                                    &mut updates,
                                    ContainerName::GrindstoneResultPreview,
                                    2,
                                    &result_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::Loom {
                            pattern_id,
                            repetitions: _,
                        } => {
                            if screen_handler.window_type()
                                == Some(pumpkin_data::screen::WindowType::Loom)
                                && let Some(loom) = screen_handler
                                    .as_any_mut()
                                    .downcast_mut::<LoomScreenHandler>()
                            {
                                let code = banner_pattern_to_bedrock_code(&pattern_id);
                                let offered =
                                    get_selectable_patterns(&loom.input_inventory.get_stack(2));
                                let pattern = offered
                                    .iter()
                                    .find(|name| banner_pattern_to_bedrock_code(name) == code);
                                loom.select_pattern(pattern.map_or("", String::as_str));
                                let result_stack = loom.output_inventory.get_stack(0);
                                record_preview_update(
                                    &mut updates,
                                    ContainerName::LoomResultPreview,
                                    3,
                                    &result_stack,
                                );
                            }
                        }
                        ItemStackRequestAction::CraftResultsDeprecated { .. }
                        | ItemStackRequestAction::CraftDiscPress { .. }
                        | ItemStackRequestAction::Create { .. }
                        | ItemStackRequestAction::LabTableCombine
                        | ItemStackRequestAction::CraftNonImplemented => {
                            // Successful no-ops to prevent client-side transaction rollbacks
                        }
                    }
                }

                give_created(player, &mut created_item);
                if result == 0 {
                    refresh_specialized_screen_results(
                        player.as_ref(),
                        &mut *screen_handler,
                        &request.filter_strings,
                        &mut updates,
                    );
                } else {
                    has_failed |= can_use;
                }

                let mut container_infos = Vec::new();
                if result == 0 {
                    for update in updates {
                        let container_info = container_infos.iter_mut().find(
                            |info: &&mut ItemStackResponseContainerInfo| {
                                info.full_container_name == update.container_name
                            },
                        );

                        let slot_info = ItemStackResponseSlotInfo {
                            requested_slot: update.slot_id,
                            slot: update.slot_id,
                            amount: update.count,
                            item_stack_net_id: update.stack_id,
                            custom_name: String::new(),
                            filtered_custom_name: String::new(),
                            durability_correction: VarInt(0),
                        };

                        if let Some(info) = container_info {
                            info.slots.push(slot_info);
                        } else {
                            container_infos.push(ItemStackResponseContainerInfo {
                                full_container_name: update.container_name,
                                slots: vec![slot_info],
                            });
                        }
                    }
                }

                responses.push(ItemStackResponseInfo {
                    result,
                    client_request_id: request.request_id,
                    containers: container_infos,
                });
            }

            refresh_output(player, &mut *screen_handler);
            if has_failed {
                // The client goes back to how it was, but actions before the failed one count.
                screen_handler.update_to_client();
                send_cursor_and_grid(self, player, &*screen_handler);
            } else {
                screen_handler.send_content_updates();
            }

            // Collect inventory updates if we modified player inventory
            let mut inventory_updated = has_failed;
            for response in &responses {
                if response.result == 0 {
                    for info in &response.containers {
                        if info.full_container_name.container_name == ContainerName::Inventory
                            || info.full_container_name.container_name
                                == ContainerName::CombinedHotBarAndInventory
                            || info.full_container_name.container_name == ContainerName::HotBar
                        {
                            inventory_updated = true;
                        }
                    }
                }
            }

            (responses, inventory_updated)
        };

        // Send Bedrock specific responses and updates
        self.try_enqueue_client_packet(&CItemStackResponse { responses });

        if inventory_updated {
            player.update_bedrock_shield_sneaking();
            let slots = player
                .inventory()
                .main_inventory
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .map(NetworkItemStackDescriptor::from)
                .collect();
            self.try_enqueue_client_packet(&CInventoryContent {
                container_id: VarUInt(0),
                slots,
                full_container_name: FullContainerName {
                    container_name: ContainerName::Inventory,
                    dynamic_id: None,
                },
                storage_item: NetworkItemStackDescriptor::default(),
            });
        }
    }
}

/// Whether the client pays for a recipe of the recipe book out of the inventory. The server crafts
/// only what lies in the grid, so it would take those items for nothing.
fn crafts_from_outside_the_grid(
    screen_handler: &dyn ScreenHandler,
    actions: &[ItemStackRequestAction],
) -> bool {
    has_crafting_grid(screen_handler)
        && actions
            .iter()
            .any(|action| matches!(action, ItemStackRequestAction::CraftRecipeAuto { .. }))
        && actions.iter().any(|action| {
            matches!(action, ItemStackRequestAction::Consume { source, .. }
                if !is_menu_ingredient(screen_handler, source))
        })
}

/// Whether an equipment or beacon payment slot is unavailable on the open screen.
/// Such requests are rejected whole, before any stack changes.
fn touches_unroutable_slot(
    screen_handler: &dyn ScreenHandler,
    action: &pumpkin_protocol::bedrock::server::item_stack_request::ItemStackRequestAction,
) -> bool {
    use pumpkin_protocol::bedrock::server::item_stack_request::ItemStackRequestAction as A;
    let slots = match action {
        A::Take {
            source,
            destination,
            ..
        }
        | A::Place {
            source,
            destination,
            ..
        } => [Some(source), Some(destination)],
        A::Swap { slot1, slot2 } => [Some(slot1), Some(slot2)],
        A::Drop { source, .. } | A::Destroy { source, .. } | A::Consume { source, .. } => {
            [Some(source), None]
        }
        _ => [None, None],
    };
    slots.into_iter().flatten().any(|slot| {
        let name = slot.container_name.container_name;
        matches!(
            name,
            ContainerName::Armor | ContainerName::Offhand | ContainerName::BeaconPayment
        ) && map_bedrock_container_slot(screen_handler, name, slot.slot_id).is_none()
    })
}

#[allow(clippy::too_many_lines)]
pub(crate) fn map_bedrock_container_slot(
    screen_handler: &dyn ScreenHandler,
    container_name: ContainerName,
    slot_id: u8,
) -> Option<usize> {
    let mount_equip_slot = screen_handler
        .as_any()
        .downcast_ref::<MountScreenHandler>()
        .and_then(|mount| mount.bedrock_equip_slot);
    // A lectern has no slots of the player, and its book is taken in another way.
    if screen_handler.get_behaviour().slots.len() < PlayerInventory::MAIN_SIZE {
        return None;
    }
    let is_player_screen = screen_handler.window_type().is_none() && mount_equip_slot.is_none();
    let container_slots = screen_handler
        .get_behaviour()
        .slots
        .len()
        .saturating_sub(PlayerInventory::MAIN_SIZE)
        // The preview of a crafter comes after the slots of the player.
        .saturating_sub(usize::from(
            screen_handler.window_type() == Some(WindowType::Crafter3x3),
        ));

    if let Some(equip_slot) = mount_equip_slot {
        match container_name {
            ContainerName::HorseEquip => return Some(equip_slot),
            ContainerName::LevelEntity => {
                let slot = slot_id as usize + 1;
                return (slot >= MountScreenHandler::SLOT_INVENTORY_START
                    && slot < container_slots)
                    .then_some(slot);
            }
            _ => {}
        }
    }

    let screen_slot = match container_name {
        ContainerName::HotBar if slot_id >= 9 => None,
        ContainerName::HotBar => {
            if is_player_screen {
                Some(36 + slot_id as usize)
            } else {
                Some(container_slots + 27 + slot_id as usize)
            }
        }
        ContainerName::Inventory | ContainerName::CombinedHotBarAndInventory => {
            if slot_id < 9 {
                if is_player_screen {
                    Some(36 + slot_id as usize)
                } else {
                    Some(container_slots + 27 + slot_id as usize)
                }
            } else if slot_id < 36 {
                if is_player_screen {
                    Some(slot_id as usize)
                } else {
                    Some(container_slots + (slot_id - 9) as usize)
                }
            } else {
                None
            }
        }
        // Armor and offhand live only on the player's own screen.
        ContainerName::Armor => (is_player_screen && slot_id < 4).then(|| 5 + slot_id as usize),
        ContainerName::Offhand => {
            (is_player_screen && u32::from(slot_id) <= super::OFF_HAND_BEDROCK_SLOT).then_some(45)
        }
        ContainerName::Cursor => None,
        ContainerName::CraftingInput => {
            if is_player_screen {
                if slot_id < 4 {
                    Some(1 + slot_id as usize)
                } else if (28..32).contains(&slot_id) {
                    Some(1 + (slot_id - 28) as usize)
                } else {
                    None
                }
            } else if screen_handler.window_type()
                == Some(pumpkin_data::screen::WindowType::Crafting)
            {
                if slot_id < 9 {
                    Some(1 + slot_id as usize)
                } else if (32..41).contains(&slot_id) {
                    Some(1 + (slot_id - 32) as usize)
                } else {
                    None
                }
            } else {
                None
            }
        }
        ContainerName::CraftingOutputPreview | ContainerName::CreatedOutput => {
            if is_player_screen {
                Some(0)
            } else if let Some(window_type) = screen_handler.window_type() {
                match window_type {
                    pumpkin_data::screen::WindowType::Crafting => Some(0),
                    pumpkin_data::screen::WindowType::Stonecutter => Some(1),
                    pumpkin_data::screen::WindowType::Anvil
                    | pumpkin_data::screen::WindowType::Furnace
                    | pumpkin_data::screen::WindowType::BlastFurnace
                    | pumpkin_data::screen::WindowType::Smoker
                    | pumpkin_data::screen::WindowType::Grindstone
                    | pumpkin_data::screen::WindowType::Merchant
                    | pumpkin_data::screen::WindowType::CartographyTable => Some(2),
                    pumpkin_data::screen::WindowType::Loom
                    | pumpkin_data::screen::WindowType::Smithing => Some(3),
                    _ => None,
                }
            } else {
                None
            }
        }
        ContainerName::AnvilInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Anvil)
        )
        .then_some(0),
        ContainerName::AnvilMaterial => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Anvil)
        )
        .then_some(1),
        ContainerName::AnvilResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Anvil)
        )
        .then_some(2),
        ContainerName::BeaconPayment => (slot_id == 0
            && matches!(
                screen_handler.window_type(),
                Some(pumpkin_data::screen::WindowType::Beacon)
            ))
        .then_some(0),
        ContainerName::BrewingStandResult => (matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::BrewingStand)
        ) && slot_id < 3)
            .then_some(slot_id as usize),
        ContainerName::BrewingStandInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::BrewingStand)
        )
        .then_some(3),
        ContainerName::BrewingStandFuel => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::BrewingStand)
        )
        .then_some(4),
        ContainerName::FurnaceIngredient
        | ContainerName::BlastFurnaceIngredient
        | ContainerName::SmokerIngredient => matches!(
            screen_handler.window_type(),
            Some(
                pumpkin_data::screen::WindowType::Furnace
                    | pumpkin_data::screen::WindowType::BlastFurnace
                    | pumpkin_data::screen::WindowType::Smoker
            )
        )
        .then_some(0),
        ContainerName::FurnaceFuel => matches!(
            screen_handler.window_type(),
            Some(
                pumpkin_data::screen::WindowType::Furnace
                    | pumpkin_data::screen::WindowType::BlastFurnace
                    | pumpkin_data::screen::WindowType::Smoker
            )
        )
        .then_some(1),
        ContainerName::FurnaceResult => matches!(
            screen_handler.window_type(),
            Some(
                pumpkin_data::screen::WindowType::Furnace
                    | pumpkin_data::screen::WindowType::BlastFurnace
                    | pumpkin_data::screen::WindowType::Smoker
            )
        )
        .then_some(2),
        ContainerName::EnchantingInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Enchantment)
        )
        .then_some(0),
        ContainerName::EnchantingMaterial => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Enchantment)
        )
        .then_some(1),
        ContainerName::GrindstoneInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Grindstone)
        )
        .then_some(0),
        ContainerName::GrindstoneAdditional => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Grindstone)
        )
        .then_some(1),
        ContainerName::GrindstoneResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Grindstone)
        )
        .then_some(2),
        ContainerName::LoomInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Loom)
        )
        .then_some(0),
        ContainerName::LoomDye => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Loom)
        )
        .then_some(1),
        ContainerName::LoomMaterial => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Loom)
        )
        .then_some(2),
        ContainerName::LoomResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Loom)
        )
        .then_some(3),
        ContainerName::StonecutterInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Stonecutter)
        )
        .then_some(0),
        ContainerName::StonecutterResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Stonecutter)
        )
        .then_some(1),
        ContainerName::CartographyInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::CartographyTable)
        )
        .then_some(0),
        ContainerName::CartographyAdditional => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::CartographyTable)
        )
        .then_some(1),
        ContainerName::CartographyResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::CartographyTable)
        )
        .then_some(2),
        ContainerName::SmithingTableTemplate => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Smithing)
        )
        .then_some(0),
        ContainerName::SmithingTableInput => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Smithing)
        )
        .then_some(1),
        ContainerName::SmithingTableMaterial => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Smithing)
        )
        .then_some(2),
        ContainerName::SmithingTableResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Smithing)
        )
        .then_some(3),
        ContainerName::TradeIngredient1 | ContainerName::Trade2Ingredient1 => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Merchant)
        )
        .then_some(0),
        ContainerName::TradeIngredient2 | ContainerName::Trade2Ingredient2 => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Merchant)
        )
        .then_some(1),
        ContainerName::TradeResultPreview | ContainerName::Trade2ResultPreview => matches!(
            screen_handler.window_type(),
            Some(pumpkin_data::screen::WindowType::Merchant)
        )
        .then_some(2),
        _ => ((slot_id as usize) < container_slots).then_some(slot_id as usize),
    };
    screen_slot.filter(|slot| *slot < screen_handler.get_behaviour().slots.len())
}

pub(crate) struct SlotUpdate {
    pub(crate) container_name: FullContainerName,
    pub(crate) slot_id: u8,
    pub(crate) count: u8,
    pub(crate) stack_id: VarInt,
}

pub(crate) fn record_update(
    updates: &mut Vec<SlotUpdate>,
    container_name: FullContainerName,
    slot_id: u8,
    stack: &ItemStack,
) {
    let count = stack.item_count;
    let stack_id = if stack.is_empty() {
        VarInt(0)
    } else {
        VarInt(stack.uid.get())
    };
    if let Some(existing) = updates
        .iter_mut()
        .find(|u| u.container_name == container_name && u.slot_id == slot_id)
    {
        existing.count = count;
        existing.stack_id = stack_id;
    } else {
        updates.push(SlotUpdate {
            container_name,
            slot_id,
            count,
            stack_id,
        });
    }
}

fn get_slot_stack(
    screen_handler: &dyn ScreenHandler,
    slot_info: &pumpkin_protocol::bedrock::server::item_stack_request::ItemStackRequestSlotInfo,
    created_item: Option<&Created>,
) -> ItemStack {
    if let (ContainerName::CreatedOutput, Some(stack)) =
        (slot_info.container_name.container_name, created_item)
    {
        return stack.as_stack();
    }
    if slot_info.container_name.container_name == ContainerName::Cursor {
        return screen_handler
            .get_behaviour()
            .cursor_stack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
    }
    map_bedrock_container_slot(
        screen_handler,
        slot_info.container_name.container_name,
        slot_info.slot_id,
    )
    .map_or_else(
        || ItemStack::EMPTY.clone(),
        |screen_slot| screen_handler.get_behaviour().slots[screen_slot].get_cloned_stack(),
    )
}

/// Changes a slot that held `old_stack`. Returns `false` and changes nothing when somebody else
/// changed it since.
fn update_slot_stack(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    slot_info: &ItemStackRequestSlotInfo,
    old_stack: &ItemStack,
    new_stack: &ItemStack,
) -> bool {
    let container_name = slot_info.container_name.container_name;
    if container_name == ContainerName::Cursor {
        let mut cursor_lock = screen_handler
            .get_behaviour()
            .cursor_stack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The same request can name the cursor as source and destination
        let unchanged = cursor_lock.are_equal(old_stack);
        if unchanged {
            *cursor_lock = new_stack.clone();
        }
        return unchanged;
    }
    let Some(screen_slot) =
        map_bedrock_container_slot(screen_handler, container_name, slot_info.slot_id)
    else {
        return false;
    };
    let slot = screen_handler.get_behaviour().slots[screen_slot].clone();
    // The other outputs belong to this menu alone, and `on_take_item` refilled them already.
    let is_private_output = computed_output(screen_handler) == Some(screen_slot);
    if screen_handler.as_any().is::<PlayerScreenHandler>()
        && !slot
            .get_cloned_stack()
            .are_items_and_components_equal(new_stack)
    {
        player.sync_screen_slot_equipment(screen_slot, new_stack);
    }
    if is_private_output {
        slot.set_stack(new_stack.clone());
    } else if !slot.replace_stack(old_stack, new_stack) {
        return false;
    }
    screen_handler.set_received_stack(screen_slot, new_stack.clone());
    if screen_slot < 2
        && let Some(table) = screen_handler
            .as_any_mut()
            .downcast_mut::<EnchantingTableScreenHandler>()
    {
        table.update_enchantments(player);
    }
    true
}

/// The slot of a result that the menu works out from its other slots. A menu of a plugin can look
/// the same, but its slots hold real items.
fn computed_output(screen_handler: &dyn ScreenHandler) -> Option<usize> {
    let menu = screen_handler.as_any();
    if has_crafting_grid(screen_handler) {
        Some(0)
    } else if menu.is::<StonecutterScreenHandler>() {
        Some(1)
    } else if menu.is::<AnvilScreenHandler>()
        || menu.is::<GrindstoneScreenHandler>()
        || menu.is::<CartographyTableScreenHandler>()
    {
        Some(2)
    } else if menu.is::<LoomScreenHandler>() || menu.is::<SmithingTableScreenHandler>() {
        Some(3)
    } else {
        None
    }
}

/// Whether slot 0 is a crafting result. In other menus it holds an item that exists already.
fn has_crafting_grid(screen_handler: &dyn ScreenHandler) -> bool {
    screen_handler.as_any().is::<CraftingTableScreenHandler>()
        || screen_handler.as_any().is::<PlayerScreenHandler>()
}

/// Whether `source` is what the request itself created. The ingredients of that are gone already.
fn is_created(source: &ItemStackRequestSlotInfo, created_item: Option<&Created>) -> bool {
    created_item.is_some() && source.container_name.container_name == ContainerName::CreatedOutput
}

/// [`update_slot_stack`] for a slot that gives items away. What a request created lies in no slot
/// yet, it leaves `created_item`.
fn update_source_stack(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    source: &ItemStackRequestSlotInfo,
    created_item: &mut Option<Created>,
    old_stack: &ItemStack,
    new_stack: &ItemStack,
) -> bool {
    if let Some(created) = created_item
        && is_created(source, Some(created))
    {
        created.count -= u32::from(old_stack.item_count - new_stack.item_count);
        if created.count == 0 {
            *created_item = None;
        }
        return true;
    }
    update_slot_stack(player, screen_handler, source, old_stack, new_stack)
}

/// [`update_slot_stack`] for `count` items that already left their slot. The player gets them if
/// they can't go into this one.
fn put_into_slot(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    slot_info: &ItemStackRequestSlotInfo,
    old_stack: &ItemStack,
    new_stack: &ItemStack,
    count: u8,
) -> bool {
    let placed = update_slot_stack(player, screen_handler, slot_info, old_stack, new_stack);
    if !placed {
        player
            .inventory()
            .offer_or_drop_stack(new_stack.copy_with_count(count), player);
    }
    placed
}

fn swap_slot_stacks<'a>(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    first: (&'a ItemStackRequestSlotInfo, &'a ItemStack),
    second: (&'a ItemStackRequestSlotInfo, &'a ItemStack),
) -> bool {
    // The first slot is empty for a moment, which would restart a furnace.
    let ((slot1, stack1), (slot2, stack2)) =
        if second.0.container_name.container_name == ContainerName::Cursor {
            (second, first)
        } else {
            (first, second)
        };
    if !update_slot_stack(player, screen_handler, slot1, stack1, ItemStack::EMPTY) {
        return false;
    }
    let swapped = update_slot_stack(player, screen_handler, slot2, stack2, stack1);
    let back = if swapped { stack2 } else { stack1 };
    put_into_slot(
        player,
        screen_handler,
        slot1,
        ItemStack::EMPTY,
        back,
        back.item_count,
    ) && swapped
}

/// The slot of an output, which makes the player pay when it is taken. Other container names may
/// lead to the same slot, so only the slot counts.
fn get_output_screen_slot(
    screen_handler: &dyn ScreenHandler,
    source: &ItemStackRequestSlotInfo,
) -> Option<usize> {
    let slot = map_bedrock_container_slot(
        screen_handler,
        source.container_name.container_name,
        source.slot_id,
    )?;
    let created = map_bedrock_container_slot(screen_handler, ContainerName::CreatedOutput, 0);
    let is_bottle = screen_handler.window_type() == Some(WindowType::BrewingStand) && slot < 3;
    (created == Some(slot) || is_bottle).then_some(slot)
}

fn record_preview_update(
    updates: &mut Vec<SlotUpdate>,
    container_name: ContainerName,
    screen_slot: u8,
    stack: &ItemStack,
) {
    for slot_id in [0, screen_slot, 50] {
        record_update(
            updates,
            FullContainerName {
                container_name,
                dynamic_id: None,
            },
            slot_id,
            stack,
        );
    }
}

#[allow(clippy::too_many_lines)]
fn record_specialized_container_input_updates(
    screen_handler: &dyn ScreenHandler,
    updates: &mut Vec<SlotUpdate>,
) {
    if has_crafting_grid(screen_handler) {
        let (grid_size, bedrock_grid_start) = if screen_handler.window_type().is_none() {
            (4, 28)
        } else {
            (9, 32)
        };
        for i in 0..grid_size {
            record_update(
                updates,
                FullContainerName {
                    container_name: ContainerName::CraftingInput,
                    dynamic_id: None,
                },
                bedrock_grid_start + i,
                &screen_handler.get_behaviour().slots[1 + usize::from(i)].get_cloned_stack(),
            );
        }
        return;
    }
    let Some(window_type) = screen_handler.window_type() else {
        return;
    };
    match window_type {
        WindowType::Anvil => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            for slot_id in [0, 1] {
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::AnvilInput,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot0,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::AnvilMaterial,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot1,
                );
            }
        }
        WindowType::Grindstone => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            for slot_id in [0, 1] {
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::GrindstoneInput,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot0,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::GrindstoneAdditional,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot1,
                );
            }
        }
        WindowType::Stonecutter => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            record_update(
                updates,
                FullContainerName {
                    container_name: ContainerName::StonecutterInput,
                    dynamic_id: None,
                },
                0,
                &slot0,
            );
        }
        WindowType::Loom => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            let slot2 = screen_handler.get_behaviour().slots[2].get_cloned_stack();
            for slot_id in [0, 1, 2] {
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::LoomInput,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot0,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::LoomDye,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot1,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::LoomMaterial,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot2,
                );
            }
        }
        WindowType::Smithing => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            let slot2 = screen_handler.get_behaviour().slots[2].get_cloned_stack();
            for slot_id in [0, 1, 2] {
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::SmithingTableTemplate,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot0,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::SmithingTableInput,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot1,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::SmithingTableMaterial,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot2,
                );
            }
        }
        WindowType::CartographyTable => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            for slot_id in [0, 1] {
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::CartographyInput,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot0,
                );
                record_update(
                    updates,
                    FullContainerName {
                        container_name: ContainerName::CartographyAdditional,
                        dynamic_id: None,
                    },
                    slot_id,
                    &slot1,
                );
            }
        }
        WindowType::Merchant => {
            let slot0 = screen_handler.get_behaviour().slots[0].get_cloned_stack();
            let slot1 = screen_handler.get_behaviour().slots[1].get_cloned_stack();
            record_update(
                updates,
                FullContainerName {
                    container_name: ContainerName::Trade2Ingredient1,
                    dynamic_id: None,
                },
                4,
                &slot0,
            );
            record_update(
                updates,
                FullContainerName {
                    container_name: ContainerName::Trade2Ingredient2,
                    dynamic_id: None,
                },
                5,
                &slot1,
            );
        }
        _ => {}
    }
}

/// Works out the result of the open menu from what lies in it now.
fn refresh_output(player: &Player, screen_handler: &mut dyn ScreenHandler) {
    if has_crafting_grid(screen_handler) {
        // This slot can't be set, it looks at the grid instead.
        screen_handler.get_behaviour().slots[0].set_stack(ItemStack::EMPTY.clone());
        return;
    }
    let menu = screen_handler.as_any_mut();
    if let Some(anvil) = menu.downcast_mut::<AnvilScreenHandler>() {
        anvil.create_result(player.has_infinite_materials());
    } else if let Some(grindstone) = menu.downcast_mut::<GrindstoneScreenHandler>() {
        grindstone.create_result();
    } else if let Some(stonecutter) = menu.downcast_mut::<StonecutterScreenHandler>() {
        stonecutter.update_output();
    } else if let Some(loom) = menu.downcast_mut::<LoomScreenHandler>() {
        loom.slots_changed();
    } else if let Some(smithing) = menu.downcast_mut::<SmithingTableScreenHandler>() {
        smithing.update_output();
    } else if let Some(cartography) = menu.downcast_mut::<CartographyTableScreenHandler>() {
        cartography.slots_changed_with_player(Some(player));
    }
}

fn refresh_specialized_screen_results(
    player: &Player,
    screen_handler: &mut dyn ScreenHandler,
    filter_strings: &[String],
    updates: &mut Vec<SlotUpdate>,
) {
    let Some(output) = computed_output(screen_handler).filter(|slot| *slot > 0) else {
        return;
    };
    if let Some(name) = filter_strings.first()
        && let Some(anvil) = screen_handler
            .as_any_mut()
            .downcast_mut::<AnvilScreenHandler>()
    {
        anvil.set_item_name(name, player.has_infinite_materials());
    }
    refresh_output(player, screen_handler);
    let container_name = match screen_handler.window_type() {
        Some(WindowType::Anvil) => ContainerName::AnvilResultPreview,
        Some(WindowType::Grindstone) => ContainerName::GrindstoneResultPreview,
        Some(WindowType::Stonecutter) => ContainerName::StonecutterResultPreview,
        Some(WindowType::Loom) => ContainerName::LoomResultPreview,
        Some(WindowType::Smithing) => ContainerName::SmithingTableResultPreview,
        Some(WindowType::CartographyTable) => ContainerName::CartographyResultPreview,
        _ => return,
    };
    let result = screen_handler.get_behaviour().slots[output].get_cloned_stack();
    record_preview_update(updates, container_name, output as u8, &result);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_data::item::Item;
    use pumpkin_inventory::{
        SimpleInventory, build_equipment_slots,
        crafting::crafting_screen_handler::CraftingTableScreenHandler,
        entity_equipment::EntityEquipment,
    };
    use std::sync::Mutex;

    #[tokio::test]
    async fn crafting_table_maps_bedrock_player_inventory_after_its_ten_slots() {
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(build_equipment_slots()),
        ));
        let handler = CraftingTableScreenHandler::new(1, &inventory, None);

        assert_eq!(
            map_bedrock_container_slot(&handler, ContainerName::Inventory, 26),
            Some(27)
        );
        assert_eq!(
            map_bedrock_container_slot(&handler, ContainerName::HotBar, 0),
            Some(37)
        );
        assert_eq!(
            map_bedrock_container_slot(&handler, ContainerName::CraftingInput, 32),
            Some(1)
        );
        assert_eq!(
            map_bedrock_container_slot(&handler, ContainerName::CraftingInput, 40),
            Some(9)
        );
    }

    #[test]
    fn beacon_payment_slot_rejects_stacked_transfers() {
        use crate::block::entities::beacon::BeaconBlockEntity;
        use pumpkin_inventory::beacon_screen_handler::create_beacon_handler;
        use pumpkin_util::math::position::BlockPos;

        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(build_equipment_slots()),
        ));
        let beacon = Arc::new(BeaconBlockEntity::new(BlockPos::ZERO));
        let menu = create_beacon_handler(1, &inventory, beacon);
        let payment = map_bedrock_container_slot(&menu, ContainerName::BeaconPayment, 0).unwrap();
        assert!(can_insert_stack(
            &menu,
            payment,
            &ItemStack::new(1, &Item::EMERALD)
        ));
        let stack = ItemStack::new(2, &Item::EMERALD);
        assert!(!can_insert_stack(&menu, payment, &stack));
        let hotbar = map_bedrock_container_slot(&menu, ContainerName::HotBar, 0).unwrap();
        assert!(can_insert_stack(&menu, hotbar, &stack));
    }

    #[test]
    fn item_stack_response_uses_the_authoritative_stack_id() {
        let stack = ItemStack::new(3, &Item::SPRUCE_DOOR);
        let container = FullContainerName {
            container_name: ContainerName::Cursor,
            dynamic_id: None,
        };
        let mut updates = Vec::new();

        record_update(&mut updates, container.clone(), 0, &stack);
        assert_eq!(updates[0].count, 3);
        assert_eq!(updates[0].stack_id, VarInt(stack.uid.get()));

        record_update(&mut updates, container, 0, ItemStack::EMPTY);
        assert_eq!(updates[0].count, 0);
        assert_eq!(updates[0].stack_id, VarInt(0));
    }

    const fn slot(container_name: ContainerName, slot_id: u8) -> ItemStackRequestSlotInfo {
        ItemStackRequestSlotInfo {
            container_name: FullContainerName {
                container_name,
                dynamic_id: None,
            },
            slot_id,
            stack_id: 0,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slot_that_somebody_else_changed_stays_as_it_is()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support;
        use pumpkin_data::dimension::Dimension;
        use pumpkin_inventory::generic_container_screen_handler::create_generic_9x3;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Bedrock")?;
        let inventory = player.inventory();
        let container = Arc::new(SimpleInventory::new(27));
        let mut menu = create_generic_9x3(1, inventory, container.clone(), player.as_ref());
        let (chest, hotbar) = (
            slot(ContainerName::LevelEntity, 0),
            slot(ContainerName::HotBar, 0),
        );

        let diamonds = ItemStack::new(3, &Item::DIAMOND);
        let emerald = ItemStack::new(1, &Item::EMERALD);
        container.set_stack(0, diamonds.clone());
        inventory.set_stack(0, emerald.clone());
        let read = get_slot_stack(&menu, &chest, None);
        assert!(read.are_equal(&diamonds));
        // Another player takes the diamonds
        container.set_stack(0, ItemStack::EMPTY.clone());

        assert!(!update_slot_stack(
            &player,
            &mut menu,
            &chest,
            &read,
            ItemStack::EMPTY
        ));
        let (first, second) = ((&chest, &read), (&hotbar, &emerald));
        assert!(!swap_slot_stacks(&player, &mut menu, first, second));
        assert!(!swap_slot_stacks(&player, &mut menu, second, first));
        assert!(container.is_empty());
        assert!(inventory.get_stack(0).are_equal(&emerald));
        assert_eq!(inventory.count_item(&Item::DIAMOND), 0);

        // An item on its way there is not lost
        let one_more = diamonds.copy_with_count(4);
        assert!(!put_into_slot(
            &player, &mut menu, &chest, &read, &one_more, 1
        ));
        assert!(container.is_empty());
        assert_eq!(inventory.count_item(&Item::DIAMOND), 1);

        container.set_stack(0, diamonds.clone());
        assert!(swap_slot_stacks(&player, &mut menu, first, second));
        assert!(container.get_stack(0).are_equal(&emerald));
        assert!(inventory.get_stack(0).are_equal(&diamonds));

        let mut shulker = ItemStack::new(1, &Item::SHULKER_BOX);
        shulker.set_data_component(pumpkin_data::data_component_impl::ContainerImpl {
            items: vec![(0, diamonds.clone())].into(),
        });
        container.set_stack(0, shulker.clone());
        let (first, second) = ((&chest, &shulker), (&hotbar, &diamonds));
        assert!(swap_slot_stacks(&player, &mut menu, first, second));
        assert!(container.get_stack(0).are_equal(&diamonds));
        assert!(inventory.get_stack(0).are_equal(&shulker));
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_output_is_handed_out_once() -> Result<(), Box<dyn std::error::Error>> {
        use crate::block::entities::{BlockEntity, furnace::FurnaceBlockEntity};
        use crate::entity::ai::test_support;
        use pumpkin_data::dimension::Dimension;
        use pumpkin_inventory::furnace_like::furnace_like_screen_handler::FurnaceLikeScreenHandler;
        use pumpkin_inventory::generic_container_screen_handler::create_generic_9x3;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Output")?;
        let inventory = player.inventory();
        let output = slot(ContainerName::CreatedOutput, 50);
        let iron = ItemStack::new(8, &Item::IRON_INGOT);

        // The output of a furnace is there for everybody
        let furnace = Arc::new(FurnaceBlockEntity::new(BlockPos::ZERO));
        let mut menu = FurnaceLikeScreenHandler::new(
            1,
            inventory,
            furnace.clone(),
            &furnace.clone().to_property_delegate().unwrap(),
            furnace.clone().to_experience_container().unwrap(),
            WindowType::Furnace,
        );
        furnace.set_stack(2, iron.clone());
        let read = get_slot_stack(&menu, &output, None);
        assert!(read.are_equal(&iron));
        furnace.set_stack(2, ItemStack::EMPTY.clone());
        let mut created = None;
        let taken = |menu: &mut FurnaceLikeScreenHandler,
                     created: &mut Option<Created>,
                     old: &ItemStack| {
            update_source_stack(&player, menu, &output, created, old, ItemStack::EMPTY)
        };
        assert!(!taken(&mut menu, &mut created, &read));

        // It isn't what the creative inventory made
        furnace.set_stack(2, iron.clone());
        let planks = ItemStack::new(4, &Item::OAK_PLANKS);
        created = Some(Created::new(planks.clone()));
        assert!(taken(&mut menu, &mut created, &planks));
        assert!(created.is_none());
        assert!(furnace.get_stack(2).are_equal(&iron));

        // Only a crafting grid makes something out of nothing
        let chest = create_generic_9x3(
            1,
            inventory,
            Arc::new(SimpleInventory::new(27)),
            player.as_ref(),
        );
        assert!(!has_crafting_grid(&chest));
        assert!(!has_crafting_grid(&menu));
        let mut table = CraftingTableScreenHandler::new(1, inventory, None);
        assert!(has_crafting_grid(&table));
        assert!(has_crafting_grid(
            &*player.player_screen_handler.lock().unwrap()
        ));

        // A drop uses up the crafted stack like a take
        created = Some(Created::new(planks.clone()));
        let rest = planks.copy_with_count(1);
        assert!(update_source_stack(
            &player,
            &mut table,
            &output,
            &mut created,
            &planks,
            &rest
        ));
        assert_eq!(created.as_ref().map(|created| created.count), Some(1));

        // Any other output still costs its ingredients
        let preview = slot(ContainerName::CraftingOutputPreview, 0);
        assert!(is_created(&output, created.as_ref()));
        assert!(!is_created(&output, None));
        assert!(!is_created(&preview, created.as_ref()));

        // The cursor under two slot ids is still one cursor
        let cursor = [0, 1].map(|id| slot(ContainerName::Cursor, id));
        *table.get_behaviour().cursor_stack.lock().unwrap() = iron.clone();
        let doubled = iron.copy_with_count(16);
        assert!(update_slot_stack(
            &player,
            &mut table,
            &cursor[0],
            &iron,
            ItemStack::EMPTY
        ));
        assert!(!put_into_slot(
            &player, &mut table, &cursor[1], &iron, &doubled, 8
        ));
        assert!(get_slot_stack(&table, &cursor[0], None).is_empty());
        assert_eq!(inventory.count_item(&Item::IRON_INGOT), 8);
        Ok(())
    }

    #[test]
    fn slots_outside_the_screen_are_not_mapped() {
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(build_equipment_slots()),
        ));
        let menu = CraftingTableScreenHandler::new(1, &inventory, None);
        let last = menu.get_behaviour().slots.len() - 1;
        let map = |id| map_bedrock_container_slot(&menu, ContainerName::HotBar, id);
        assert_eq!(map(8), Some(last));
        assert_eq!(map(9), None);
        assert_eq!(map(u8::MAX), None);
    }

    #[tokio::test]
    async fn specialized_containers_map_output_slots_correctly() {
        let inventory = Arc::new(PlayerInventory::new(
            Arc::new(Mutex::new(EntityEquipment::new())),
            Arc::new(build_equipment_slots()),
        ));

        let make_slot = |container_name: ContainerName, slot_id: u8| ItemStackRequestSlotInfo {
            container_name: FullContainerName {
                container_name,
                dynamic_id: None,
            },
            slot_id,
            stack_id: 0,
        };

        // Stonecutter
        let stonecutter = StonecutterScreenHandler::new(1, &inventory, None);
        assert_eq!(
            get_output_screen_slot(
                &stonecutter,
                &make_slot(ContainerName::StonecutterResultPreview, 0)
            ),
            Some(1)
        );
        assert_eq!(
            get_output_screen_slot(&stonecutter, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(1)
        );
        assert_eq!(
            get_output_screen_slot(&stonecutter, &make_slot(ContainerName::StonecutterInput, 0)),
            None
        );

        // Anvil
        let anvil_inv = Arc::new(SimpleInventory::new(3));
        let anvil = AnvilScreenHandler::new(1, &inventory, anvil_inv);
        assert_eq!(
            get_output_screen_slot(&anvil, &make_slot(ContainerName::AnvilResultPreview, 0)),
            Some(2)
        );
        assert_eq!(
            get_output_screen_slot(&anvil, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(2)
        );
        assert_eq!(
            get_output_screen_slot(&anvil, &make_slot(ContainerName::AnvilInput, 0)),
            None
        );

        // Grindstone
        let grindstone_inv = Arc::new(SimpleInventory::new(3));
        let grindstone = GrindstoneScreenHandler::new(1, &inventory, grindstone_inv);
        assert_eq!(
            get_output_screen_slot(
                &grindstone,
                &make_slot(ContainerName::GrindstoneResultPreview, 0)
            ),
            Some(2)
        );
        assert_eq!(
            get_output_screen_slot(&grindstone, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(2)
        );

        // Loom
        let loom = LoomScreenHandler::new(1, &inventory);
        assert_eq!(
            get_output_screen_slot(&loom, &make_slot(ContainerName::LoomResultPreview, 0)),
            Some(3)
        );
        assert_eq!(
            get_output_screen_slot(&loom, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(3)
        );

        // Smithing Table
        let smithing = SmithingTableScreenHandler::new(1, &inventory, None);
        assert_eq!(
            get_output_screen_slot(
                &smithing,
                &make_slot(ContainerName::SmithingTableResultPreview, 0)
            ),
            Some(3)
        );
        assert_eq!(
            get_output_screen_slot(&smithing, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(3)
        );

        // Cartography Table
        let cartography = CartographyTableScreenHandler::new(1, &inventory);
        assert_eq!(
            get_output_screen_slot(
                &cartography,
                &make_slot(ContainerName::CartographyResultPreview, 0)
            ),
            Some(2)
        );
        assert_eq!(
            get_output_screen_slot(&cartography, &make_slot(ContainerName::CreatedOutput, 0)),
            Some(2)
        );
    }
}
