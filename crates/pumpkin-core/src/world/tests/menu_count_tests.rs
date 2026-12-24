//! No packets, in whatever order, double or lose an item in a menu.

use std::sync::Arc;

use pumpkin_data::{
    Block, Enchantment,
    damage::DamageType,
    data_component_impl::{BundleContentsImpl, ContainerImpl, EnchantmentsImpl},
    entity::EntityType,
    item::Item,
    item_stack::ItemStack,
    recipes::{CraftingRecipeTypes, RECIPES_CRAFTING},
    screen::WindowType,
};
use pumpkin_inventory::Inventory;
use pumpkin_protocol::{
    codec::{item_stack_seralizer::OptionalItemStackHash, var_int::VarInt},
    java::server::play::{
        SBundleItemSelected, SClickSlot, SContainerButtonClick, SContainerSlotStateChanged,
        SPlaceRecipe, SPlayerAction, SRenameItem, SSelectTrade, SSetBeacon, SSetHeldItem,
        SlotActionType,
    },
};
use pumpkin_util::{
    math::{boundingbox::BoundingBox, position::BlockPos, vector3::Vector3},
    random::{RandomImpl, legacy_rand::LegacyRand},
};

use pumpkin_world::world::BlockFlags;

use super::{
    client_input_tests::{Fixture, TestResult, finishes_in, fixture, second_player},
    menu_tests::{Open, POS, block, double_chest, entity, place, screen, use_block},
};
use crate::net::ClientPlatform;

const RUNS: u64 = 20;
const PACKETS: usize = 60;
const OUTSIDE: i16 = -999;

/// Every item with what it costs, so that a recipe neither adds nor takes anything.
const WORTH: &[(&Item, u64)] = &[
    (&Item::DIRT, 1),
    (&Item::COAL, 1),
    (&Item::COAL_BLOCK, 9),
    (&Item::REDSTONE, 1),
    (&Item::REDSTONE_BLOCK, 9),
    (&Item::RAW_IRON, 1),
    (&Item::RAW_IRON_BLOCK, 9),
    (&Item::GLASS, 1),
    (&Item::LAVA_BUCKET, 1),
    (&Item::BUCKET, 1),
    (&Item::POTION, 1),
    (&Item::GLASS_BOTTLE, 1),
    (&Item::BLAZE_POWDER, 1),
    (&Item::NETHER_WART, 1),
    (&Item::SHIELD, 1),
    (&Item::DIAMOND_SWORD, 1),
    (&Item::DIAMOND_CHESTPLATE, 1),
    (&Item::CARVED_PUMPKIN, 1),
    (&Item::ELYTRA, 1),
    (&Item::BUNDLE, 1),
    (&Item::SHULKER_BOX, 1),
    (&Item::SADDLE, 1),
    (&Item::DIAMOND_HORSE_ARMOR, 1),
    (&Item::DIAMOND_NAUTILUS_ARMOR, 1),
    (&Item::EMERALD, 2),
    (&Item::WHEAT, 1),
    (&Item::BOOK, 1),
    (&Item::LAPIS_LAZULI, 1),
    (&Item::LAPIS_BLOCK, 9),
    (&Item::BLUE_DYE, 1),
    (&Item::NETHERITE_UPGRADE_SMITHING_TEMPLATE, 1),
    (&Item::NETHERITE_INGOT, 1),
    (&Item::NETHERITE_CHESTPLATE, 3),
    (&Item::NETHERITE_SWORD, 3),
    (&Item::WHITE_BANNER, 1),
    (&Item::RED_DYE, 1),
    (&Item::FILLED_MAP, 1),
    (&Item::MAP, 1),
    (&Item::WRITTEN_BOOK, 1),
];

/// What falls when an animal or a minecart is destroyed.
const LOOT: &[&str] = &["chest", "chest_minecart", "leather", "nautilus_shell"];

const GENERAL: &[&Item] = &[
    &Item::DIRT,
    &Item::REDSTONE,
    &Item::REDSTONE,
    &Item::REDSTONE_BLOCK,
    &Item::COAL,
    &Item::CARVED_PUMPKIN,
    &Item::BUNDLE,
    &Item::SHULKER_BOX,
];

/// The items that a menu can use. Each of the others would only be dirt to it.
fn items(block: &str) -> &'static [&'static Item] {
    match block {
        "furnace" | "blast_furnace" | "smoker" => &[
            &Item::COAL,
            &Item::RAW_IRON,
            &Item::GLASS,
            &Item::LAVA_BUCKET,
            &Item::BUCKET,
            &Item::BUNDLE,
        ],
        "brewing_stand" => &[
            &Item::POTION,
            &Item::GLASS_BOTTLE,
            &Item::BLAZE_POWDER,
            &Item::NETHER_WART,
            &Item::BUNDLE,
        ],
        "anvil" => &[&Item::DIRT, &Item::COAL, &Item::BUNDLE],
        "grindstone" => &[&Item::DIRT, &Item::BUNDLE],
        "smithing_table" => &[
            &Item::NETHERITE_UPGRADE_SMITHING_TEMPLATE,
            &Item::NETHERITE_INGOT,
            &Item::DIAMOND_CHESTPLATE,
        ],
        "stonecutter" => &[&Item::STONE],
        "loom" => &[&Item::WHITE_BANNER, &Item::RED_DYE],
        "cartography_table" => &[&Item::FILLED_MAP, &Item::MAP],
        "enchanting_table" => &[&Item::BOOK, &Item::LAPIS_LAZULI, &Item::DIRT],
        "beacon" => &[&Item::NETHERITE_INGOT, &Item::EMERALD, &Item::DIRT],
        "villager" => &[&Item::EMERALD, &Item::WHEAT, &Item::DIRT],
        "horse" | "donkey" | "nautilus" => &[
            &Item::SADDLE,
            &Item::DIAMOND_HORSE_ARMOR,
            &Item::DIAMOND_NAUTILUS_ARMOR,
            &Item::DIRT,
            &Item::BUNDLE,
        ],
        _ => GENERAL,
    }
}

/// Whether the items stay in there when nobody looks.
fn keeps_items(menu: &str) -> bool {
    !matches!(
        menu,
        "crafting_table"
            | "anvil"
            | "grindstone"
            | "smithing_table"
            | "stonecutter"
            | "loom"
            | "cartography_table"
            | "enchanting_table"
            | "beacon"
            | "villager"
            | "inventory"
    )
}

#[derive(Clone, Debug)]
enum Packet {
    Click(i32, i16, i8, SlotActionType),
    Close,
    Open,
    Button(i32),
    Rename(bool),
    Trade(i32),
    Recipe(i32, bool),
    Beacon,
    SlotState(i32, bool),
    Bundle(i32, i32),
    Held(i16),
    Action(i32),
    Tick,
    /// Somebody else breaks the block or kills the animal.
    Destroy,
}

/// The recipes that the items of [`WORTH`] are for.
fn recipes() -> Vec<i32> {
    RECIPES_CRAFTING
        .iter()
        .filter(|recipe| {
            !matches!(
                recipe,
                CraftingRecipeTypes::CraftingSpecial(_)
                    | CraftingRecipeTypes::CraftingDecoratedPot { .. }
            )
        })
        .enumerate()
        .filter(|(_, recipe)| match recipe {
            CraftingRecipeTypes::CraftingShaped { result, .. }
            | CraftingRecipeTypes::CraftingShapeless { result, .. } => matches!(
                result.id.trim_start_matches("minecraft:"),
                "redstone" | "redstone_block" | "coal" | "coal_block"
            ),
            _ => false,
        })
        .map(|(id, _)| id as i32)
        .collect()
}

fn random_packets(random: &mut LegacyRand, menu: &str, slots: i32) -> Vec<Packet> {
    let recipes = recipes();
    let kinds = if keeps_items(menu) { 41 } else { 50 };
    let mut packets = Vec::new();
    while packets.len() < PACKETS {
        let window = if random.next_bounded_i32(25) == 0 {
            random.next_bounded_i32(3) - 1
        } else {
            0
        };
        let slot = match random.next_bounded_i32(12) {
            0 => OUTSIDE,
            1 => random.next_inbetween_i32(-2, slots + 1) as i16,
            // The slots of the menu itself come first.
            2..=7 => random.next_bounded_i32((slots - 36).clamp(1, 12)) as i16,
            _ => random.next_bounded_i32(slots) as i16,
        };
        let button = random.next_bounded_i32(2) as i8;
        let packet = match random.next_bounded_i32(kinds) {
            0..=9 => Packet::Click(window, slot, button, SlotActionType::Pickup),
            10..=16 => Packet::Click(window, slot, button, SlotActionType::QuickMove),
            17..=19 => {
                let key = [0, 1, 8, SClickSlot::BUTTON_OFFHAND_SWAP, 9, -1]
                    [random.next_bounded_i32(6) as usize];
                Packet::Click(window, slot, key, SlotActionType::Swap)
            }
            20 | 21 => Packet::Click(window, slot, button, SlotActionType::Throw),
            22 | 23 => Packet::Click(window, slot, button, SlotActionType::PickupAll),
            24 => Packet::Click(window, slot, 2, SlotActionType::Clone),
            25 => {
                let part = random.next_bounded_i32(12) as i8;
                Packet::Click(window, slot, part, SlotActionType::QuickCraft)
            }
            26..=28 => {
                let kind = random.next_bounded_i32(3) as i8 * 4;
                let drag =
                    |slot, part| Packet::Click(0, slot, kind + part, SlotActionType::QuickCraft);
                packets.push(drag(OUTSIDE, 0));
                for _ in 0..random.next_bounded_i32(4) {
                    let slot = random.next_bounded_i32(slots) as i16;
                    packets.push(drag(slot, 1));
                }
                drag(OUTSIDE, 2)
            }
            29 => Packet::Close,
            30 => Packet::Open,
            31 => Packet::Button(random.next_inbetween_i32(-1, 8)),
            32 => Packet::Rename(random.next_bool()),
            33 => Packet::Trade(random.next_inbetween_i32(-1, 3)),
            34 | 35 => {
                let recipe = recipes[random.next_bounded_i32(recipes.len() as i32) as usize];
                Packet::Recipe(recipe, random.next_bool())
            }
            36 => match random.next_bounded_i32(3) {
                0 => Packet::Beacon,
                1 => Packet::Held(random.next_bounded_i32(9) as i16),
                _ => Packet::Tick,
            },
            37 => Packet::SlotState(random.next_bounded_i32(9), random.next_bool()),
            38 => Packet::Bundle(i32::from(slot), random.next_inbetween_i32(-1, 3)),
            // Drop one, drop all, swap the hands.
            39 => Packet::Action([3, 4, 6][random.next_bounded_i32(3) as usize]),
            _ => {
                // As the menu is meant: items in, a choice, and the result out.
                for _ in 0..random.next_inbetween_i32(1, 5) {
                    let slot = (slots - 1 - random.next_bounded_i32(36)) as i16;
                    packets.push(Packet::Click(0, slot, 0, SlotActionType::QuickMove));
                }
                packets.push(match random.next_bounded_i32(4) {
                    0 => Packet::Rename(true),
                    1 => Packet::Trade(random.next_bounded_i32(2)),
                    _ => Packet::Button(random.next_bounded_i32(16)),
                });
                // The last slot of most menus, and the first one of a grid.
                let result = if random.next_bool() { slots - 37 } else { 0 }.max(0) as i16;
                let mode = [
                    SlotActionType::Pickup,
                    SlotActionType::QuickMove,
                    SlotActionType::Throw,
                    SlotActionType::Swap,
                ][random.next_bounded_i32(4) as usize]
                    .clone();
                Packet::Click(0, result, button, mode)
            }
        };
        packets.push(packet);
    }
    if random.next_bounded_i32(3) == 0 {
        let at = random.next_bounded_i32(packets.len() as i32) as usize;
        packets.insert(at, Packet::Destroy);
    }
    packets
}

fn send(fixture: &Fixture, menu: &'static str, packet: &Packet) {
    let player = &fixture.player;
    let ClientPlatform::Java(client) = &*player.client else {
        panic!("the player of the test uses Java");
    };
    let window = i32::from(screen(fixture).lock().unwrap().sync_id());
    let window_id = VarInt(window);
    match packet.clone() {
        Packet::Click(wrong_by, slot, button, mode) => player.on_slot_click(
            SClickSlot {
                sync_id: VarInt(window + wrong_by),
                revision: VarInt(0),
                slot,
                button,
                mode,
                length_of_array: VarInt(0),
                array_of_changed_slots: Vec::new(),
                carried_item: OptionalItemStackHash(None),
            },
            &fixture.server,
        ),
        Packet::Close => client.handle_close_container(player),
        Packet::Open => {
            let block = match menu {
                "double chest" => Some(&Block::CHEST),
                _ => Block::from_name(menu),
            };
            if let Some(block) = block {
                use_block(fixture, block);
            }
        }
        Packet::Button(id) => player.on_container_button_click(&SContainerButtonClick {
            window_id,
            button_id: VarInt(id),
        }),
        Packet::Rename(is_named) => player.on_rename_item(&SRenameItem {
            item_name: if is_named { "Name" } else { "" },
        }),
        Packet::Trade(id) => client.handle_select_trade(
            player,
            &SSelectTrade {
                selected_slot: VarInt(id),
            },
        ),
        Packet::Recipe(id, use_max_items) => client.handle_place_recipe(
            &fixture.server,
            player,
            &SPlaceRecipe {
                container_id: window as i8,
                recipe_display_id: VarInt(id),
                use_max_items,
            },
        ),
        Packet::Beacon => client.handle_set_beacon(
            player,
            &SSetBeacon {
                primary_effect: Some(VarInt(0)),
                secondary_effect: None,
            },
        ),
        Packet::SlotState(slot, new_state) => client.handle_container_slot_state_changed(
            player,
            &SContainerSlotStateChanged {
                slot_id: VarInt(slot),
                container_id: window_id,
                new_state,
            },
        ),
        Packet::Bundle(slot, index) => client.handle_bundle_item_selected(
            player,
            &SBundleItemSelected {
                slot_id: VarInt(slot),
                selected_item_index: VarInt(index),
            },
        ),
        Packet::Held(slot) => {
            client.handle_set_held_item(&fixture.server, player, &SSetHeldItem { slot });
        }
        Packet::Action(status) => client.handle_player_action(
            player,
            &SPlayerAction {
                status: VarInt(status),
                position: BlockPos::ZERO,
                face: 0,
                sequence: VarInt(0),
            },
            &fixture.server,
        ),
        Packet::Tick => player.tick(&fixture.server),
        Packet::Destroy => destroy(fixture),
    }
}

fn destroy(fixture: &Fixture) {
    let world = &fixture.world;
    for pos in [POS, POS.east()] {
        if world.get_block(&pos) == &Block::SHULKER_BOX {
            world.break_block(&pos, None, BlockFlags::empty());
        } else {
            place(fixture, &pos, Block::AIR.default_state.id);
        }
    }
    for entity in world.get_entities_at_box(&everything()) {
        if entity.get_player().is_none() && entity.get_item_entity().is_none() {
            entity.damage(entity.as_ref(), 1000.0, DamageType::GENERIC_KILL);
        }
    }
}

fn worth(stack: &ItemStack) -> u64 {
    if stack.is_empty() {
        return 0;
    }
    let inside: u64 = stack
        .get_data_component::<BundleContentsImpl>()
        .map_or(0, |bundle| bundle.items.iter().map(worth).sum::<u64>())
        + stack
            .get_data_component::<ContainerImpl>()
            .map_or(0, |container| {
                container.items.iter().map(|(_, stack)| worth(stack)).sum()
            });
    let layers = stack
        .get_data_component::<pumpkin_data::data_component_impl::BannerPatternsImpl>()
        .map_or(0, |patterns| patterns.layers.len() as u64);
    let name = stack.item.registry_key;
    let own = WORTH
        .iter()
        .find(|(item, _)| *item == stack.item)
        .map_or_else(
            // What a stonecutter makes of a stone.
            || match name.rsplit('_').next() {
                _ if LOOT.contains(&name) => 0,
                _ if !name.contains("stone") => panic!("nobody knows what {name} costs"),
                Some("slab") => 1,
                Some("plate") => 4,
                _ => 2,
            },
            |(_, worth)| *worth,
        );
    (own + inside + layers) * u64::from(stack.item_count)
}

fn worth_of(inventory: &dyn Inventory) -> u64 {
    (0..inventory.size())
        .map(|slot| worth(&inventory.get_stack(slot)))
        .sum()
}

fn random_stack(random: &mut LegacyRand, items: &[&'static Item]) -> ItemStack {
    if random.next_bounded_i32(4) == 0 {
        return ItemStack::EMPTY.clone();
    }
    let item = items[random.next_bounded_i32(items.len() as i32) as usize];
    let mut stack = ItemStack::new(1, item);
    let max = i32::from(stack.get_max_stack_size());
    stack.item_count = match random.next_bounded_i32(3) {
        0 => max,
        1 => 1,
        _ => random.next_inbetween_i32(1, max),
    } as u8;
    // Plugins give out such stacks. Bundles in one share their content, in vanilla too.
    if item != &Item::BUNDLE && random.next_bounded_i32(12) == 0 {
        stack.item_count = random.next_inbetween_i32(max, 127) as u8;
    }
    let content = ItemStack::new(3, &Item::DIRT);
    if item == &Item::BUNDLE && random.next_bool() {
        stack.set_data_component(BundleContentsImpl {
            items: vec![content].into(),
            selected_item: -1,
        });
    } else if item == &Item::SHULKER_BOX && random.next_bool() {
        stack.set_data_component(ContainerImpl {
            items: vec![(5, content)].into(),
        });
    }
    stack
}

/// What the open menu shows without the inventory of the player and without what it works out.
fn containers(fixture: &Fixture) -> Vec<Arc<dyn Inventory>> {
    let screen = screen(fixture);
    let screen = screen.lock().unwrap();
    let own = Arc::as_ptr(fixture.player.inventory()).cast::<()>();
    let mut found: Vec<Arc<dyn Inventory>> = Vec::new();
    for slot in &screen.get_behaviour().slots {
        let inventory = slot.get_inventory();
        let place = Arc::as_ptr(&inventory).cast::<()>();
        if place != own
            && found
                .iter()
                .all(|known| Arc::as_ptr(known).cast::<()>() != place)
        {
            found.push(inventory);
        }
        if screen.window_type() == Some(WindowType::Crafter3x3) {
            break;
        }
    }
    found
}

fn everything() -> BoundingBox {
    BoundingBox::new(
        Vector3::new(-60.0, -60.0, -60.0),
        Vector3::new(60.0, 300.0, 60.0),
    )
}

fn fill_pockets(fixtures: &[Fixture], menu: &str, random: &mut LegacyRand) {
    let items = items(menu);
    for fixture in fixtures {
        let player = &fixture.player;
        for slot in 0..player.inventory().size() {
            let stack = if slot < 36 {
                random_stack(random, items)
            } else {
                ItemStack::EMPTY.clone()
            };
            player.inventory().set_stack(slot, stack);
        }
        // Renaming costs some, and enchanting would use up lapis.
        player.set_experience_level(if menu == "anvil" { 10_000 } else { 0 }, false);
    }
    // Only one of each, because two would become one.
    let mut sword = ItemStack::new(1, &Item::DIAMOND_SWORD);
    sword.set_data_component(EnchantmentsImpl {
        enchantment: vec![(&Enchantment::SHARPNESS, 2)].into(),
    });
    let single = [
        sword,
        ItemStack::new(1, &Item::SHIELD),
        ItemStack::new(1, &Item::ELYTRA),
    ];
    for (slot, stack) in single.into_iter().enumerate() {
        fixtures[0].player.inventory().set_stack(slot, stack);
    }
}

/// The worth of all items before and after.
fn run(
    fixtures: &[Fixture],
    menu: &'static str,
    open: &Open,
    seed: u64,
    packets: Option<&[(usize, Packet)]>,
) -> (u64, u64, Vec<(usize, Packet)>) {
    let fixture = &fixtures[0];
    let world = &fixture.world;
    let mut random = LegacyRand::from_seed(seed);
    for pos in [POS, POS.east()] {
        world.remove_block_entity(&pos);
        place(fixture, &pos, Block::AIR.default_state.id);
    }
    fill_pockets(fixtures, menu, &mut random);
    open(fixture);
    for fixture in &fixtures[1..] {
        send(fixture, menu, &Packet::Open);
    }
    let mut storage = Vec::new();
    if keeps_items(menu) {
        storage = containers(fixture);
        // Everybody has an ender chest of their own.
        if menu == "ender_chest" {
            storage.extend(containers(&fixtures[1]));
        }
    }
    let filled = screen(fixture)
        .lock()
        .unwrap()
        .get_behaviour()
        .slots
        .clone();
    if keeps_items(menu) && menu != "lectern" {
        for slot in &filled[..filled.len() - 36] {
            let stack = random_stack(&mut random, items(menu));
            if slot.can_insert(&stack)
                && slot.get_max_item_count_for_stack(&stack) >= stack.item_count
            {
                slot.set_stack(stack);
            }
        }
    }
    let count = |fixtures: &[Fixture], storage: &[Arc<dyn Inventory>]| -> u64 {
        let own: u64 = fixtures
            .iter()
            .map(|fixture| worth_of(fixture.player.inventory().as_ref()))
            .sum();
        let stored: u64 = storage
            .iter()
            .map(|inventory| worth_of(inventory.as_ref()))
            .sum();
        let dropped: u64 = world
            .get_entities_at_box(&everything())
            .iter()
            .filter_map(|entity| entity.get_item_entity())
            .map(|item| worth(&item.get_item_stack().lock().unwrap()))
            .sum();
        own + stored + dropped
    };
    let before = count(fixtures, &storage);
    let packets = packets.map_or_else(
        || {
            random_packets(&mut random, menu, filled.len() as i32)
                .into_iter()
                .map(|packet| {
                    (
                        random.next_bounded_i32(fixtures.len() as i32) as usize,
                        packet,
                    )
                })
                .collect()
        },
        <[_]>::to_vec,
    );
    for (player, packet) in &packets {
        send(&fixtures[*player], menu, packet);
    }
    for fixture in fixtures {
        fixture.player.on_handled_screen_closed();
        // The grid of the inventory is a menu that is always open.
        fixture.player.on_handled_screen_closed();
    }
    let is_destroyed = packets
        .iter()
        .any(|(_, packet)| matches!(packet, Packet::Destroy));
    let after = if is_destroyed && menu == "shulker_box" {
        // Its items are in the one that fell down.
        count(fixtures, &[]) - 1
    } else {
        count(fixtures, &storage)
    };
    for entity in world.get_entities_at_box(&everything()) {
        if entity.get_player().is_none() {
            world.remove_entity(entity.as_ref());
        }
    }
    (before, after, packets)
}

/// Leaves away what the mistake does not need.
fn shrink(
    fixtures: &[Fixture],
    menu: &'static str,
    open: &Open,
    seed: u64,
    mut packets: Vec<(usize, Packet)>,
) -> String {
    let mut size = packets.len() / 2;
    while size > 0 {
        let mut start = 0;
        while start < packets.len() {
            let mut fewer = packets.clone();
            fewer.drain(start..(start + size).min(packets.len()));
            let (before, after, _) = run(fixtures, menu, open, seed, Some(&fewer));
            if before == after {
                start += size;
            } else {
                packets = fewer;
            }
        }
        size /= 2;
    }
    let (before, after, _) = run(fixtures, menu, open, seed, Some(&packets));
    format!("{menu}, seed {seed}, {before} -> {after}: {packets:?}")
}

#[tokio::test(flavor = "multi_thread")]
async fn no_packets_double_or_lose_an_item() -> TestResult {
    let mut menus: Vec<(&'static str, Open)> = [
        &Block::CHEST,
        &Block::ENDER_CHEST,
        &Block::BARREL,
        &Block::SHULKER_BOX,
        &Block::HOPPER,
        &Block::DISPENSER,
        &Block::CRAFTER,
        &Block::CRAFTING_TABLE,
        &Block::FURNACE,
        &Block::BREWING_STAND,
        &Block::ANVIL,
        &Block::GRINDSTONE,
        &Block::SMITHING_TABLE,
        &Block::STONECUTTER,
        &Block::LOOM,
        &Block::CARTOGRAPHY_TABLE,
        &Block::ENCHANTING_TABLE,
        &Block::BEACON,
        &Block::LECTERN,
    ]
    .into_iter()
    .map(block)
    .collect();
    menus.extend(
        [
            &EntityType::HORSE,
            &EntityType::DONKEY,
            &EntityType::NAUTILUS,
            &EntityType::VILLAGER,
            &EntityType::CHEST_MINECART,
        ]
        .map(entity),
    );
    menus.push(("double chest", Box::new(double_chest)));
    menus.push(("inventory", Box::new(|_| ())));

    let first = fixture().await?;
    let second = second_player(&first)?;
    let fixtures = [first, second];
    let runs = std::env::var("RUNS").map_or(RUNS, |runs| runs.parse().unwrap());
    let wrong = finishes_in(std::time::Duration::from_secs(600), move || {
        let mut wrong = Vec::new();
        for (menu, open) in &menus {
            for seed in 0..runs {
                let (before, after, packets) = run(&fixtures, menu, open, seed, None);
                if before != after {
                    wrong.push(shrink(&fixtures, menu, open, seed, packets));
                    break;
                }
            }
        }
        wrong
    })?;
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}
