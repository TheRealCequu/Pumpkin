//! Every click in every menu ends. A lock that a menu takes twice stops its region for good.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use pumpkin_data::{
    Block, BlockDirection,
    block_properties::{ChestLikeProperties, ChestType, LecternLikeProperties},
    entity::EntityType,
    item::Item,
    item_stack::ItemStack,
};
use pumpkin_inventory::{
    Inventory, player::player_screen_handler::PlayerScreenHandler, screen_handler::ScreenHandler,
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::{
    codec::{item_stack_seralizer::OptionalItemStackHash, var_int::VarInt},
    java::server::play::{
        SClickSlot, SContainerButtonClick, SPlaceRecipe, SRenameItem, SSelectTrade, SlotActionType,
    },
};
use pumpkin_util::{
    GameMode,
    math::{position::BlockPos, vector3::Vector3},
    random::{RandomImpl, xoroshiro128::Xoroshiro},
};
use pumpkin_world::world::BlockFlags;
use uuid::Uuid;

use super::client_input_tests::{Fixture, TestResult, fixture};
use crate::{
    block::entities::lectern::LecternBlockEntity,
    entity::{EntityBase, ai::test_support, passive::villager::VillagerEntity, r#type::from_type},
    net::ClientPlatform,
};

pub(super) const POS: BlockPos = BlockPos::new(8, 100, 9);

pub(super) type Open = Box<dyn Fn(&Fixture) + Send + Sync>;

pub(super) fn block(block: &'static Block) -> (&'static str, Open) {
    (
        block.name,
        Box::new(move |fixture| {
            let state = if block == &Block::LECTERN {
                let mut lectern = LecternLikeProperties::default(block);
                lectern.has_book = true;
                lectern.to_state_id(block)
            } else {
                block.default_state.id
            };
            place(fixture, &POS, state);
            if block == &Block::LECTERN {
                let lectern = LecternBlockEntity::new(POS);
                *lectern.book.lock().unwrap() = ItemStack::new(1, &Item::WRITTEN_BOOK);
                fixture.world.add_block_entity(Arc::new(lectern));
            }
            use_block(fixture, block);
        }),
    )
}

pub(super) fn place(fixture: &Fixture, pos: &BlockPos, state: pumpkin_data::BlockStateId) {
    fixture
        .world
        .set_block_state(pos, state, BlockFlags::empty());
}

pub(super) fn use_block(fixture: &Fixture, block: &Block) {
    fixture.server.block_registry.on_use(
        block,
        &fixture.player,
        &POS,
        &crate::block::BlockHitResult {
            face: &BlockDirection::Up,
            cursor_pos: &Vector3::new(0.5, 1.0, 0.5),
        },
        &fixture.server,
        &fixture.world,
    );
}

pub(super) fn double_chest(fixture: &Fixture) {
    let mut chest = ChestLikeProperties::default(&Block::CHEST);
    chest.r#type = ChestType::Left;
    let other = POS.east();
    place(fixture, &POS, chest.to_state_id(&Block::CHEST));
    chest.r#type = ChestType::Right;
    place(fixture, &other, chest.to_state_id(&Block::CHEST));
    use_block(fixture, &Block::CHEST);
}

/// Two wheat for an emerald, and an emerald for two dirt.
fn offers() -> NbtCompound {
    let item = |item, count| {
        ItemStack::new(count, item)
            .to_nbt()
            .expect("these items can be saved")
    };
    let recipes = [
        (item(&Item::WHEAT, 2), item(&Item::EMERALD, 1)),
        (item(&Item::EMERALD, 1), item(&Item::DIRT, 2)),
    ]
    .map(|(buy, sell)| {
        let mut recipe = NbtCompound::new();
        recipe.put_compound("buy", buy);
        recipe.put_compound("sell", sell);
        recipe.put_int("maxUses", 1000);
        NbtTag::Compound(recipe)
    });
    let mut offers = NbtCompound::new();
    offers.put("Recipes", NbtTag::List(recipes.into()));
    offers
}

pub(super) fn entity(entity_type: &'static EntityType) -> (&'static str, Open) {
    (
        entity_type.resource_name,
        Box::new(move |fixture| {
            let player = &fixture.player;
            let entity = from_type(
                entity_type,
                player.get_entity().pos.load(),
                &fixture.world,
                Uuid::new_v4(),
            );
            let mut nbt = NbtCompound::new();
            nbt.put_bool("Tame", true);
            nbt.put_bool("ChestedHorse", true);
            nbt.put_uuid("Owner", player.gameprofile.id);
            let mut data = NbtCompound::new();
            data.put_string("profession", "minecraft:farmer".to_string());
            data.put_int("level", 1);
            nbt.put("VillagerData", NbtTag::Compound(data));
            nbt.put_compound("Offers", offers());
            entity.read_nbt_non_mut(&nbt);
            assert!(fixture.world.add_entity_silent(entity.clone()));
            if let Some(villager) = entity.cast_any().downcast_ref::<VillagerEntity>() {
                villager.open_trading_screen(player);
            } else if let Some(mob) = entity.get_mob() {
                assert!(mob.mob_open_custom_inventory_screen(player));
            } else {
                player.get_entity().set_sneaking(true);
                entity.interact(player, &mut ItemStack::EMPTY.clone());
                player.get_entity().set_sneaking(false);
            }
        }),
    )
}

pub(super) fn screen(fixture: &Fixture) -> Arc<Mutex<dyn ScreenHandler>> {
    fixture
        .player
        .current_screen_handler
        .lock()
        .unwrap()
        .clone()
}

fn click(fixture: &Fixture, slot: usize, button: i8, mode: SlotActionType) {
    let sync_id = {
        let screen = screen(fixture);
        let screen = screen.lock().unwrap();
        assert!(screen.can_use(fixture.player.as_ref()), "out of reach");
        screen.sync_id()
    };
    fixture.player.on_slot_click(
        SClickSlot {
            sync_id: VarInt(i32::from(sync_id)),
            revision: VarInt(0),
            slot: slot as i16,
            button,
            mode,
            length_of_array: VarInt(0),
            array_of_changed_slots: Vec::new(),
            carried_item: OptionalItemStackHash(None),
        },
        &fixture.server,
    );
}

#[tokio::test]
async fn a_shulker_box_takes_no_shulker_box() -> TestResult {
    let fixture = fixture().await?;
    let inventory = fixture.player.inventory();
    inventory.set_stack(0, ItemStack::new(1, &Item::SHULKER_BOX));
    inventory.set_stack(1, ItemStack::new(1, &Item::DIRT));
    block(&Block::SHULKER_BOX).1(&fixture);
    for slot in [54, 55] {
        click(&fixture, slot, 0, SlotActionType::QuickMove);
    }
    let left = [0, 1].map(|slot| inventory.get_stack(slot).item_count);
    assert_eq!(left, [1, 0]);
    Ok(())
}

/// What fits somewhere in one of the menus, and what fits nowhere.
const ITEMS: [&Item; 36] = [
    &Item::DIRT,
    &Item::COAL,
    &Item::RAW_IRON,
    &Item::BUCKET,
    &Item::LAVA_BUCKET,
    &Item::POTION,
    &Item::BLAZE_POWDER,
    &Item::NETHER_WART,
    &Item::DIAMOND_SWORD,
    &Item::LAPIS_LAZULI,
    &Item::BOOK,
    &Item::ENCHANTED_BOOK,
    &Item::WRITTEN_BOOK,
    &Item::FILLED_MAP,
    &Item::PAPER,
    &Item::GLASS_PANE,
    &Item::WHITE_BANNER,
    &Item::RED_DYE,
    &Item::CREEPER_BANNER_PATTERN,
    &Item::STONE,
    &Item::NETHERITE_INGOT,
    &Item::NETHERITE_UPGRADE_SMITHING_TEMPLATE,
    &Item::DIAMOND_CHESTPLATE,
    &Item::EMERALD,
    &Item::WHEAT,
    &Item::SADDLE,
    &Item::DIAMOND_HORSE_ARMOR,
    &Item::DIAMOND_NAUTILUS_ARMOR,
    &Item::SHULKER_BOX,
    &Item::BUNDLE,
    &Item::CARVED_PUMPKIN,
    &Item::SHIELD,
    &Item::OAK_LOG,
    &Item::STICK,
    &Item::ARROW,
    &Item::ELYTRA,
];

fn fill(fixture: &Fixture, amount: u8) {
    for (slot, item) in ITEMS.iter().enumerate() {
        let stack = match amount {
            0 => ItemStack::EMPTY.clone(),
            amount => {
                let mut stack = ItemStack::new(1, item);
                stack.item_count = amount.min(stack.get_max_stack_size());
                stack
            }
        };
        fixture.player.inventory().set_stack(slot, stack);
    }
}

fn click_everything(fixture: &Fixture, open: &Open, at: &Mutex<String>) {
    let player = &fixture.player;
    let ClientPlatform::Java(client) = &*player.client else {
        panic!("the player of the test uses Java");
    };
    for amount in [0, 1, 64] {
        for button in 0..12 {
            // Each kind of click starts with a new menu and closes it with whatever is held.
            fill(fixture, amount);
            open(fixture);
            let screen = screen(fixture);
            let (window, slots) = {
                let screen = screen.lock().unwrap();
                (
                    VarInt(i32::from(screen.sync_id())),
                    screen.get_behaviour().slots.len(),
                )
            };
            for slot in 0..slots {
                *at.lock().unwrap() = format!("amount {amount}, click {button}, slot {slot}");
                match button {
                    0 | 1 => click(fixture, slot, button, SlotActionType::Pickup),
                    2 => click(fixture, slot, 0, SlotActionType::QuickMove),
                    3 => click(fixture, slot, 0, SlotActionType::Swap),
                    4 => click(
                        fixture,
                        slot,
                        SClickSlot::BUTTON_OFFHAND_SWAP,
                        SlotActionType::Swap,
                    ),
                    5 | 6 => click(fixture, slot, button - 5, SlotActionType::Throw),
                    7 => {
                        click(fixture, slot, 1, SlotActionType::Pickup);
                        click(fixture, slot, 0, SlotActionType::PickupAll);
                    }
                    8 | 9 => {
                        let kind = (button - 8) * 4;
                        click(fixture, slot, 0, SlotActionType::Pickup);
                        click(fixture, usize::MAX, kind, SlotActionType::QuickCraft);
                        for slot in (slot..slots).take(3) {
                            click(fixture, slot, kind + 1, SlotActionType::QuickCraft);
                        }
                        click(fixture, usize::MAX, kind + 2, SlotActionType::QuickCraft);
                    }
                    10 => {
                        player.gamemode.store(GameMode::Creative);
                        click(fixture, slot, 2, SlotActionType::Clone);
                        player.gamemode.store(GameMode::Survival);
                    }
                    _ => {
                        // Once the menu holds something: its buttons, trades and recipes.
                        click(fixture, slot, 0, SlotActionType::QuickMove);
                        let id = VarInt(slot as i32);
                        player.on_container_button_click(&SContainerButtonClick {
                            window_id: window,
                            button_id: id,
                        });
                        client.handle_select_trade(player, &SSelectTrade { selected_slot: id });
                        player.on_rename_item(&SRenameItem { item_name: "Name" });
                        client.handle_place_recipe(
                            &fixture.server,
                            player,
                            &SPlaceRecipe {
                                container_id: window.0 as i8,
                                recipe_display_id: id,
                                use_max_items: true,
                            },
                        );
                    }
                }
            }
            player.tick(&fixture.server);
            player.on_handled_screen_closed();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_click_in_a_menu_waits_forever() -> TestResult {
    let mut menus: Vec<(&str, Open)> = [
        &Block::CHEST,
        &Block::ENDER_CHEST,
        &Block::BARREL,
        &Block::SHULKER_BOX,
        &Block::HOPPER,
        &Block::DISPENSER,
        &Block::DROPPER,
        &Block::CRAFTER,
        &Block::CRAFTING_TABLE,
        &Block::FURNACE,
        &Block::BLAST_FURNACE,
        &Block::SMOKER,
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
            &EntityType::OAK_CHEST_BOAT,
            &EntityType::CHEST_MINECART,
            &EntityType::HOPPER_MINECART,
        ]
        .map(entity),
    );
    menus.push(("double chest", Box::new(double_chest)));
    menus.push(("inventory", Box::new(|_| ())));

    for (name, open) in menus {
        let fixture = fixture().await?;
        let at = Arc::new(Mutex::new(String::new()));
        let (sender, receiver) = mpsc::channel();
        let runtime = tokio::runtime::Handle::current();
        let shown = at.clone();
        std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || {
                let _runtime = runtime.enter();
                open(&fixture);
                let opened = !screen(&fixture)
                    .lock()
                    .unwrap()
                    .as_any()
                    .is::<PlayerScreenHandler>();
                click_everything(&fixture, &open, &shown);
                let _ = sender.send(opened);
            })?;
        let opened = receiver
            .recv_timeout(Duration::from_secs(60))
            .map_err(|error| format!("{name}, {}: {error}", at.lock().unwrap()))?;
        assert_eq!(opened, name != "inventory", "{name}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_players_in_one_container_neither_lose_nor_double_items() -> TestResult {
    for container in [
        &Block::CHEST,
        &Block::BARREL,
        &Block::SHULKER_BOX,
        &Block::ENDER_CHEST,
    ] {
        let first = fixture().await?;
        let (player, peer) = test_support::java_sound_recipient(&first.server, &first.world, "B")?;
        player.set_client_loaded(true);
        player.get_entity().set_pos(first.player.position());
        let second = Fixture {
            _folder: tempfile::tempdir()?,
            server: first.server.clone(),
            world: first.world.clone(),
            player,
            _peer: peer,
        };
        let both = [&first, &second];
        place(&first, &POS, container.default_state.id);
        for fixture in both {
            for slot in 0..36 {
                let stack = ItemStack::new(16, [&Item::DIRT, &Item::STONE][slot % 2]);
                fixture.player.inventory().set_stack(slot, stack);
            }
            use_block(fixture, container);
        }

        let mut random = Xoroshiro::from_seed(26);
        for _ in 0..5000 {
            let fixture = both[random.next_bounded_i32(2) as usize];
            let slot = random.next_bounded_i32(27 + 36) as usize;
            let (button, mode) = match random.next_bounded_i32(5) {
                0 => (0, SlotActionType::Pickup),
                1 => (1, SlotActionType::Pickup),
                2 => (random.next_bounded_i32(9) as i8, SlotActionType::Swap),
                3 => (0, SlotActionType::PickupAll),
                _ => (0, SlotActionType::QuickMove),
            };
            click(fixture, slot, button, mode);
        }

        let mut count = 0;
        let mut add = |stack: &ItemStack| count += i32::from(stack.item_count);
        for (index, fixture) in both.into_iter().enumerate() {
            let screen = screen(fixture);
            let screen = screen.lock().unwrap();
            let menu = screen.get_behaviour();
            add(&menu.cursor_stack.lock().unwrap());
            // Only an ender chest is not the same one for both.
            let shared = if index == 1 && container != &Block::ENDER_CHEST {
                27
            } else {
                0
            };
            for slot in &menu.slots[shared..] {
                add(&slot.get_cloned_stack());
            }
        }
        assert_eq!(count, 2 * 36 * 16, "{}", container.name);
    }
    Ok(())
}
