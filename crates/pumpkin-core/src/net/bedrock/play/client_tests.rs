//! What a joined client can ask of the server and must not get.

use std::{
    borrow::Cow,
    sync::{Arc, Mutex, atomic::Ordering},
};

use pumpkin_config::{AdvancedConfiguration, resource_pack::BedrockPack};
use pumpkin_data::{
    Block, Enchantment, data_component_impl::EquipmentSlot, item::Item, item_stack::ItemStack,
    screen::WindowType,
};
use pumpkin_inventory::{
    Inventory, SimpleInventory,
    crafter_screen_handler::CrafterScreenHandler,
    crafting::crafting_screen_handler::CraftingTableScreenHandler,
    enchanting::enchanting_screen_handler::EnchantingTableScreenHandler,
    generic_container_screen_handler::create_generic_9x3,
    grindstone_screen_handler::GrindstoneScreenHandler,
    loom_screen_handler::LoomScreenHandler,
    merchant::merchant_screen_handler::MerchantScreenHandler,
    screen_handler::{InventoryPlayer, ScreenHandler},
    stonecutter_screen_handler::StonecutterScreenHandler,
};
use pumpkin_protocol::{
    bedrock::{
        network_item::{ContainerName, FullContainerName, NetworkItemDescriptor},
        server::{
            client_cache_blob_status::SClientCacheBlobStatus,
            inventory_transaction::{
                HandSlot, SInventoryTransaction, TransactionData, UseItemTransactionData,
            },
            item_stack_request::{
                ItemStackRequest, ItemStackRequestAction, ItemStackRequestSlotInfo,
                SItemStackRequest,
            },
            resource_pack_chunk_request::SResourcePackChunkRequest,
            resource_pack_client_response::SResourcePackClientResponse,
            text::SText,
        },
    },
    codec::{item_stack_seralizer::ItemStackSerializer, var_int::VarInt, var_uint::VarUInt},
    java::client::play::{CSetCursorItem, MerchantOffer},
};
use pumpkin_util::{
    GameMode, Hand,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::world::BlockFlags;

use crate::{
    block::entities::crafter::CrafterBlockEntity,
    entity::player::Player,
    net::bedrock::{
        BedrockClient, BedrockStreamingPack,
        nethernet::{test_packets, test_player, test_server},
        play::item_stack_request::map_bedrock_container_slot,
    },
    plugin::api::gui::{PluginInventory, PluginScreenHandler},
    server::Server,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Joined {
    client: Arc<BedrockClient>,
    player: Arc<Player>,
    server: Arc<Server>,
    _folder: tempfile::TempDir,
}

async fn joined() -> Result<Joined, Box<dyn std::error::Error>> {
    joined_with(AdvancedConfiguration::default()).await
}

async fn joined_with(config: AdvancedConfiguration) -> Result<Joined, Box<dyn std::error::Error>> {
    let folder = tempfile::tempdir()?;
    let server = test_server(folder.path(), config).await?;
    let (client, player) = test_player(&server).await?;
    Ok(Joined {
        client,
        player,
        server,
        _folder: folder,
    })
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

const fn take(
    count: u8,
    source: ItemStackRequestSlotInfo,
    destination: ItemStackRequestSlotInfo,
) -> ItemStackRequestAction {
    ItemStackRequestAction::Take {
        count,
        source,
        destination,
    }
}

impl Joined {
    fn request(&self, actions: Vec<ItemStackRequestAction>) {
        let request = ItemStackRequest {
            request_id: VarInt(-1),
            actions,
            filter_strings: Vec::new(),
            filter_cause: 0,
        };
        self.client.handle_item_stack_request(
            &self.player,
            SItemStackRequest {
                requests: vec![request],
            },
        );
    }

    fn open(&self, menu: impl ScreenHandler + 'static) {
        *self.player.current_screen_handler.lock().unwrap() = Arc::new(Mutex::new(menu));
    }

    fn count(&self, item: &'static Item) -> u32 {
        self.player.inventory().count_item(item)
    }

    fn use_item(&self, action_type: i32, claimed: i32) {
        self.use_item_at(action_type, claimed, BlockPos::ZERO);
    }

    fn use_item_at(&self, action_type: i32, claimed: i32, block_position: BlockPos) {
        let data = UseItemTransactionData {
            action_type: VarInt(action_type),
            trigger_type: 0,
            block_position,
            block_face: 1,
            hot_bar_slot: VarInt(0),
            hand: HandSlot::Mainhand,
            item_in_hand: NetworkItemDescriptor {
                id: VarInt(claimed),
                stack_size: 1,
                ..Default::default()
            },
            player_position: Vector3::default(),
            click_position: Vector3::default(),
            block_runtime_id: VarUInt(0),
            client_prediction: 0,
            client_cooldown_state: 0,
        };
        self.client.handle_inventory_action(
            &self.player,
            SInventoryTransaction {
                legacy_request_id: VarInt(0),
                legacy_set_item_slots: Vec::new(),
                has_value: false,
                actions: Vec::new(),
                transaction_type: VarUInt(2),
                transaction_data: TransactionData::UseItem(data),
            },
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crafted_item_costs_its_ingredients_under_any_container_name() -> TestResult {
    let game = joined().await?;
    let menu = game.player.player_screen_handler.clone();
    menu.lock().unwrap().get_behaviour().slots[1]
        .set_stack(ItemStack::new(1, &Item::DIAMOND_BLOCK));
    menu.lock().unwrap().send_content_updates();
    assert!(
        !menu.lock().unwrap().get_behaviour().slots[0]
            .get_cloned_stack()
            .is_empty()
    );

    for target in [9, 10] {
        let source = slot(ContainerName::LevelEntity, 0);
        game.request(vec![take(
            9,
            source,
            slot(ContainerName::Inventory, target),
        )]);
    }

    let blocks = menu.lock().unwrap().get_behaviour().slots[1].get_cloned_stack();
    assert!(game.count(&Item::DIAMOND) + 9 * u32::from(blocks.item_count) <= 9);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_a_trade_result_is_not_free() -> TestResult {
    let game = joined().await?;
    let payment: Arc<dyn Inventory> = Arc::new(SimpleInventory::new(3));
    payment.set_stack(0, ItemStack::new(9, &Item::EMERALD));
    let stack = |count, item| ItemStackSerializer(Cow::Owned(ItemStack::new(count, item)));
    let offer = MerchantOffer {
        base_cost_a: stack(9, &Item::EMERALD),
        output: stack(1, &Item::BOOKSHELF),
        cost_b: None,
        reward_exp: true,
        uses: 0,
        max_uses: 12,
        xp: 2,
        special_price: 0,
        price_multiplier: 0.05,
        demand: 0,
    };
    let mut menu =
        MerchantScreenHandler::new(1, game.player.inventory(), payment.clone(), vec![offer]);
    menu.update_result_slot();
    game.open(menu);
    assert!(!payment.get_stack(2).is_empty());

    game.request(vec![ItemStackRequestAction::Drop {
        count: 1,
        source: slot(ContainerName::Trade2ResultPreview, 50),
        randomly: false,
    }]);

    assert!(!payment.get_stack(2).is_empty() || payment.get_stack(0).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_locked_menu_keeps_its_items() -> TestResult {
    let game = joined().await?;
    let shop = Arc::new(SimpleInventory::new(27));
    shop.set_stack(0, ItemStack::new(1, &Item::DIAMOND));
    let mut menu = create_generic_9x3(1, game.player.inventory(), shop.clone(), &*game.player);
    menu.get_behaviour_mut().container_slots = 27;
    menu.get_behaviour_mut().allow_grab_items = false;
    menu.get_behaviour_mut().allow_put_items = false;
    game.open(menu);
    game.player
        .inventory()
        .set_stack(1, ItemStack::new(1, &Item::DIRT));
    let chest = |id| slot(ContainerName::LevelEntity, id);
    let hotbar = |id| slot(ContainerName::HotBar, id);

    game.request(vec![take(1, chest(0), hotbar(0))]);
    game.request(vec![take(1, hotbar(1), chest(1))]);
    game.request(vec![ItemStackRequestAction::Swap {
        slot1: chest(0),
        slot2: hotbar(1),
    }]);
    game.request(vec![ItemStackRequestAction::Destroy {
        count: 1,
        source: chest(0),
    }]);

    assert_eq!(shop.get_stack(0).item.id, Item::DIAMOND.id);
    assert!(shop.get_stack(1).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slot_takes_no_more_than_a_full_stack() -> TestResult {
    let game = joined().await?;
    game.player.gamemode.store(GameMode::Creative);
    let inventory = game.player.inventory();

    game.request(vec![
        ItemStackRequestAction::CraftCreative {
            creative_item_id: VarUInt(1),
            repetitions: 4,
        },
        take(
            200,
            slot(ContainerName::CreatedOutput, 50),
            slot(ContainerName::HotBar, 0),
        ),
    ]);

    let stack = inventory.get_stack(0);
    assert!(
        stack.item_count <= stack.get_max_stack_size(),
        "{}",
        stack.item_count
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn putting_on_one_of_a_stack_does_not_multiply_it() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    inventory.set_stack(0, ItemStack::new(64, &Item::PLAYER_HEAD));

    game.use_item(1, 0);

    let head = inventory
        .entity_equipment
        .lock()
        .unwrap()
        .get(&EquipmentSlot::HEAD);
    assert!(head.item_count + inventory.get_stack(0).item_count <= 64);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn putting_on_armor_takes_one_of_the_stack() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    inventory.set_stack(0, ItemStack::new(5, &Item::DIAMOND_HELMET));

    game.use_item(1, 0);

    let worn = inventory
        .entity_equipment
        .lock()
        .unwrap()
        .get(&EquipmentSlot::HEAD);
    assert_eq!((worn.item_count, inventory.get_stack(0).item_count), (1, 4));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_is_gone_with_its_ingredients() -> TestResult {
    let game = joined().await?;
    let hotbar = |id| slot(ContainerName::HotBar, id);
    let output = || slot(ContainerName::CreatedOutput, 50);

    let inputs = Arc::new(SimpleInventory::new(3));
    let grindstone = GrindstoneScreenHandler::new(1, game.player.inventory(), inputs);
    let mut sword = ItemStack::new(1, &Item::DIAMOND_SWORD);
    sword.add_enchantment(&Enchantment::SHARPNESS, 1);
    grindstone.inventory.set_stack(0, sword);
    game.open(grindstone);
    game.request(vec![ItemStackRequestAction::Grindstone {
        recipe_id: VarUInt(0),
        repair_cost: VarInt(0),
        repetitions: 1,
    }]);
    game.request(vec![
        take(1, slot(ContainerName::GrindstoneInput, 16), hotbar(0)),
        take(1, output(), hotbar(1)),
    ]);
    assert_eq!(game.count(&Item::DIAMOND_SWORD), 1);

    let table = CraftingTableScreenHandler::new(1, game.player.inventory(), None);
    table.get_behaviour().slots[1].set_stack(ItemStack::new(1, &Item::DIAMOND_BLOCK));
    table.get_behaviour().slots[0].set_stack(ItemStack::EMPTY.clone());
    game.open(table);
    game.request(vec![
        take(1, slot(ContainerName::CraftingInput, 32), hotbar(2)),
        take(9, output(), hotbar(3)),
    ]);
    assert_eq!(game.count(&Item::DIAMOND_BLOCK), 1);
    assert_eq!(game.count(&Item::DIAMOND), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_items_of_a_plugin_menu_are_real() -> TestResult {
    let game = joined().await?;
    for (window_type, output) in [(WindowType::Anvil, 2), (WindowType::Crafting, 0)] {
        let items = Arc::new(PluginInventory::new(10));
        items.set_stack(output, ItemStack::new(1, &Item::DIAMOND));
        let menu =
            PluginScreenHandler::new(1, window_type, game.player.inventory(), &items, true, true);
        game.open(menu);

        game.request(Vec::new());
        assert!(!items.get_stack(output).is_empty());
        for target in [0, 1] {
            let source = slot(ContainerName::CreatedOutput, 50);
            game.request(vec![take(1, source, slot(ContainerName::HotBar, target))]);
        }
        assert!(items.get_stack(output).is_empty());
    }
    assert_eq!(game.count(&Item::DIAMOND), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_book_of_a_lectern_is_no_slot_of_the_player() -> TestResult {
    let game = joined().await?;
    let lectern = Arc::new(PluginInventory::new(1));
    lectern.set_stack(0, ItemStack::new(1, &Item::WRITTEN_BOOK));
    let inventory = game.player.inventory();
    let menu = PluginScreenHandler::new(1, WindowType::Lectern, inventory, &lectern, true, true);
    game.open(menu);

    let source = slot(ContainerName::Inventory, 9);
    game.request(vec![take(1, source, slot(ContainerName::Cursor, 0))]);

    assert!(!lectern.get_stack(0).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_request_sends_the_cursor_and_the_inventory() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    inventory.set_stack(0, ItemStack::new(1, &Item::DIAMOND));
    inventory.set_stack(1, ItemStack::new(1, &Item::STONE));
    let chest = Arc::new(SimpleInventory::new(27));
    game.open(create_generic_9x3(1, inventory, chest, &*game.player));
    test_packets(&game.client).await;

    let cursor_slot = || slot(ContainerName::Cursor, 0);
    game.request(vec![
        take(1, slot(ContainerName::HotBar, 0), cursor_slot()),
        take(1, cursor_slot(), slot(ContainerName::HotBar, 1)),
    ]);

    assert!(inventory.get_stack(0).is_empty());
    let sent = test_packets(&game.client).await;
    let menu = game.player.current_screen_handler.lock().unwrap().clone();
    let cursor = menu
        .lock()
        .unwrap()
        .get_behaviour()
        .cursor_stack
        .lock()
        .unwrap()
        .clone();
    assert_eq!(cursor.item.id, Item::DIAMOND.id);
    let packet = ItemStackSerializer::from(cursor);
    game.player
        .enqueue_cursor_packet(&CSetCursorItem::new(&packet));
    assert!(sent.contains(&test_packets(&game.client).await[0]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_request_leaves_over_comes_in_normal_stacks() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    for index in 0..36 {
        inventory.set_stack(index, ItemStack::new(64, &Item::STONE));
    }
    let menu = game.player.player_screen_handler.clone();
    menu.lock().unwrap().get_behaviour().slots[1].set_stack(ItemStack::new(64, &Item::OAK_LOG));
    menu.lock().unwrap().send_content_updates();

    game.request(vec![ItemStackRequestAction::CraftRecipe {
        recipe_id: VarUInt(0),
        repetitions: 64,
    }]);

    let entities = game.player.world().entities.load();
    let counts: Vec<u8> = entities
        .iter()
        .filter_map(|entity| entity.get_item_entity())
        .map(|item| item.get_item_stack().lock().unwrap().item_count)
        .collect();
    assert_eq!(counts, [64; 4]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_recipe_book_takes_nothing_for_nothing() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    inventory.set_stack(0, ItemStack::new(1, &Item::DIAMOND));
    let menu = game.player.player_screen_handler.clone();
    menu.lock().unwrap().get_behaviour().slots[1].set_stack(ItemStack::new(1, &Item::OAK_LOG));
    menu.lock().unwrap().send_content_updates();

    game.request(vec![
        ItemStackRequestAction::CraftRecipeAuto {
            recipe_id: VarUInt(0),
            repetitions: 1,
        },
        ItemStackRequestAction::Consume {
            count: 1,
            source: slot(ContainerName::HotBar, 0),
        },
    ]);

    assert_eq!(game.count(&Item::DIAMOND), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_menu_takes_no_items() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    inventory.set_stack(0, ItemStack::new(1, &Item::DIAMOND));
    game.open(CraftingTableScreenHandler::new(1, inventory, None));
    // While plugins hear of the closing, the menu is still the player's current one.
    let menu = game.player.current_screen_handler.lock().unwrap().clone();
    game.player.close_handled_screen();
    *game.player.current_screen_handler.lock().unwrap() = menu;

    let source = slot(ContainerName::HotBar, 0);
    game.request(vec![take(
        1,
        source,
        slot(ContainerName::CraftingInput, 32),
    )]);

    assert_eq!(game.count(&Item::DIAMOND), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spectator_moves_no_items() -> TestResult {
    let game = joined().await?;
    let chest = Arc::new(SimpleInventory::new(27));
    chest.set_stack(0, ItemStack::new(1, &Item::DIAMOND));
    let menu = create_generic_9x3(1, game.player.inventory(), chest.clone(), &*game.player);
    game.open(menu);
    game.player.gamemode.store(GameMode::Spectator);

    let source = slot(ContainerName::LevelEntity, 0);
    game.request(vec![take(1, source, slot(ContainerName::HotBar, 0))]);

    assert!(!chest.get_stack(0).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn crafting_gives_what_the_grid_holds() -> TestResult {
    let game = joined().await?;
    let inventory = game.player.inventory();
    let hotbar = |id| slot(ContainerName::HotBar, id);
    let grid = |id: u8| slot(ContainerName::CraftingInput, 32 + id);
    let craft = |repetitions| ItemStackRequestAction::CraftRecipe {
        recipe_id: VarUInt(1),
        repetitions,
    };
    let table = CraftingTableScreenHandler::new(1, inventory, None);
    let slots = table.get_behaviour().slots.clone();
    slots[1].set_stack(ItemStack::new(1, &Item::IRON_BLOCK));
    slots[0].set_stack(ItemStack::EMPTY.clone());
    game.open(table);

    // The old result has nine ingots, the new grid makes one.
    inventory.set_stack(0, ItemStack::new(9, &Item::IRON_NUGGET));
    let mut actions = vec![take(1, grid(0), hotbar(1))];
    actions.extend((0..9).map(|id| take(1, hotbar(0), grid(id))));
    actions.push(craft(1));
    actions.push(take(9, slot(ContainerName::CreatedOutput, 50), hotbar(2)));
    game.request(actions);
    assert_eq!(game.count(&Item::IRON_NUGGET), 0);
    assert_eq!(game.count(&Item::IRON_INGOT), 1);

    // Whatever the client does not take is not lost.
    slots[1].set_stack(ItemStack::new(64, &Item::IRON_BLOCK));
    slots[0].set_stack(ItemStack::EMPTY.clone());
    game.request(vec![craft(64)]);
    assert!(slots[1].get_cloned_stack().is_empty());
    assert_eq!(game.count(&Item::IRON_INGOT), 1 + 64 * 9);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_is_paid_for_once() -> TestResult {
    let game = joined().await?;
    let hotbar = |id| slot(ContainerName::HotBar, id);
    let output = || slot(ContainerName::CreatedOutput, 50);
    let consume = |name| ItemStackRequestAction::Consume {
        count: 1,
        source: slot(name, 0),
    };

    let recipes = game.server.recipe_manager.clone();
    let cutter = StonecutterScreenHandler::new(1, game.player.inventory(), Some(recipes));
    let stones = cutter.input_inventory.clone();
    stones.set_stack(0, ItemStack::new(2, &Item::STONE));
    game.open(cutter);
    game.request(vec![
        ItemStackRequestAction::CraftRecipe {
            recipe_id: VarUInt(0),
            repetitions: 1,
        },
        consume(ContainerName::StonecutterInput),
        take(1, output(), hotbar(0)),
    ]);
    assert!(!game.player.inventory().get_stack(0).is_empty());
    assert_eq!(stones.get_stack(0).item_count, 1);

    let loom = LoomScreenHandler::new(1, game.player.inventory());
    let inputs = loom.input_inventory.clone();
    inputs.set_stack(0, ItemStack::new(3, &Item::WHITE_BANNER));
    inputs.set_stack(1, ItemStack::new(3, &Item::RED_DYE));
    game.open(loom);
    // The creeper needs a pattern item. These are the names of the client.
    for (pattern, target) in [("cre", 1), ("cr", 2)] {
        game.request(vec![
            ItemStackRequestAction::Loom {
                pattern_id: pattern.into(),
                repetitions: 1,
            },
            consume(ContainerName::LoomInput),
            consume(ContainerName::LoomDye),
            take(1, output(), hotbar(target)),
        ]);
    }
    assert!(game.player.inventory().get_stack(1).is_empty());
    assert!(!game.player.inventory().get_stack(2).is_empty());
    assert_eq!(inputs.get_stack(0).item_count, 2);
    assert_eq!(inputs.get_stack(1).item_count, 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn enchanting_costs_levels() -> TestResult {
    let game = joined().await?;
    let inputs: Arc<dyn Inventory> = Arc::new(SimpleInventory::new(2));
    inputs.set_stack(1, ItemStack::new(6, &Item::LAPIS_LAZULI));
    let table = EnchantingTableScreenHandler::new(1, game.player.inventory(), &inputs, 1, 15);
    game.open(table);
    let sword = ItemStack::new(1, &Item::DIAMOND_SWORD);
    game.player.inventory().set_stack(0, sword);
    let enchant = || {
        vec![
            ItemStackRequestAction::CraftRecipe {
                recipe_id: VarUInt(2),
                repetitions: 1,
            },
            ItemStackRequestAction::Consume {
                count: 3,
                source: slot(ContainerName::EnchantingMaterial, 15),
            },
        ]
    };
    let table = slot(ContainerName::EnchantingInput, 14);
    game.request(vec![take(1, slot(ContainerName::HotBar, 0), table)]);

    game.request(enchant());
    assert!(!inputs.get_stack(0).has_enchantments());

    game.player.add_experience_levels(30);
    game.request(enchant());
    assert!(inputs.get_stack(0).has_enchantments());
    assert_eq!(inputs.get_stack(1).item_count, 3);
    assert_eq!(game.player.experience_level.load(Ordering::Relaxed), 27);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_uses_only_what_it_holds() -> TestResult {
    let game = joined().await?;
    let claimed =
        pumpkin_data::item::JavaToBedrockItemMapping::from_java_item_id(Item::ZOMBIE_SPAWN_EGG.id)
            .ok_or("a spawn egg")?;

    let held = BedrockClient::item_for_click(&game.player, &ItemStack::new(1, claimed.java_item));

    assert!(held.is_empty());
    assert!(
        game.player
            .inventory()
            .get_stack_in_hand(Hand::Right)
            .is_empty()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_that_is_too_long_reaches_nobody() -> TestResult {
    let game = joined().await?;
    test_packets(&game.client).await;

    for message in ["a".repeat(30_000), "two\nlines".into()] {
        let packet = SText::chat_with_xuid(message, "Player".into(), String::new(), None);
        game.client
            .handle_chat_message(&game.server, &game.player, packet)
            .await;
    }

    let sent: usize = test_packets(&game.client)
        .await
        .iter()
        .map(bytes::Bytes::len)
        .sum();
    assert!(sent < 1000, "{sent} bytes");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_blob_is_sent_once() -> TestResult {
    let game = joined().await?;
    test_packets(&game.client).await;
    game.client
        .blob_cache
        .lock()
        .unwrap()
        .insert(1, vec![0; 1000].into());

    for _ in 0..2 {
        game.client
            .handle_client_cache_blob_status(SClientCacheBlobStatus {
                miss_hashes: vec![1; 100],
                hit_hashes: Vec::new(),
            });
    }

    let sent: usize = test_packets(&game.client)
        .await
        .iter()
        .map(bytes::Bytes::len)
        .sum();
    assert!((1000..2000).contains(&sent), "{sent} bytes");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_of_an_empty_resource_pack_is_not_sent() -> TestResult {
    let game = joined().await?;
    let pack = BedrockStreamingPack {
        pack_id: "empty".into(),
        chunk_size: 1024,
        chunk_count: 0,
        total_size: 0,
        data: Arc::default(),
    };
    game.client
        .streaming_packs
        .lock()
        .unwrap()
        .insert("empty".into(), pack);

    let request = SResourcePackChunkRequest {
        pack_id: "empty".into(),
        chunk_index: 1,
    };
    game.client
        .handle_resource_pack_chunk_request(request, &game.server)
        .await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_enters_the_world_once() -> TestResult {
    let game = joined().await?;
    let mut queue = game
        .client
        .outgoing_packet_queue_recv
        .lock()
        .await
        .take()
        .ok_or("the queue")?;
    tokio::spawn(async move {
        while let Some(packet) = queue.recv().await {
            if let Some(written) = packet.completion {
                let _ = written.send(());
            }
        }
    });
    let listeners = || {
        let menu = game.player.player_screen_handler.lock().unwrap();
        menu.get_behaviour().listeners.len()
    };
    let completed = || {
        let packet = SResourcePackClientResponse {
            response: SResourcePackClientResponse::STATUS_COMPLETED,
            download_size: 0,
            pack_ids: Vec::new(),
        };
        game.client
            .handle_resource_pack_response(packet, &game.server)
    };
    completed().await;
    let after_the_first = listeners();

    completed().await;

    assert_eq!(listeners(), after_the_first);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resource_pack_is_read_once() -> TestResult {
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), vec![0; 4 << 20])?;
    let uuid = uuid::Uuid::new_v4();
    let mut config = AdvancedConfiguration::default();
    config.resource_pack.bedrock.enabled = true;
    config.resource_pack.bedrock.packs = vec![BedrockPack {
        uuid,
        version: "1.0.0".into(),
        size: 0,
        download_url: String::new(),
        path: Some(file.path().into()),
        content_key: String::new(),
        sub_pack_name: String::new(),
        content_id: String::new(),
        has_scripts: false,
        addon_pack: false,
        rtx_enabled: false,
    }];
    let game = joined_with(config).await?;
    test_packets(&game.client).await;

    let send_packs = || {
        let packet = SResourcePackClientResponse {
            response: SResourcePackClientResponse::STATUS_SEND_PACKS,
            download_size: 0,
            pack_ids: vec![uuid.to_string()],
        };
        game.client
            .handle_resource_pack_response(packet, &game.server)
    };
    tokio::join!(send_packs(), send_packs(), send_packs());

    assert_eq!(test_packets(&game.client).await.len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stonecutter_cuts_a_stone_once() -> TestResult {
    let game = joined().await?;
    let recipes = game.server.recipe_manager.clone();
    let menu = StonecutterScreenHandler::new(1, game.player.inventory(), Some(recipes));
    let input = menu.input_inventory.clone();
    let stone = ItemStack::new(1, &Item::STONE);
    let recipes = menu.get_available_recipes(&stone);
    let two_slabs = recipes
        .iter()
        .position(|recipe| recipe.count == 2)
        .ok_or("slabs")?;
    input.set_stack(0, stone);
    game.open(menu);

    let hotbar = |id| slot(ContainerName::HotBar, id);
    let output = |name| slot(name, 50);
    game.request(vec![
        ItemStackRequestAction::CraftRecipe {
            recipe_id: VarUInt(u32::try_from(two_slabs)?),
            repetitions: 1,
        },
        take(1, output(ContainerName::CreatedOutput), hotbar(0)),
        take(
            1,
            output(ContainerName::StonecutterResultPreview),
            hotbar(1),
        ),
        take(1, output(ContainerName::CreatedOutput), hotbar(2)),
    ]);

    assert!(input.get_stack(0).is_empty());
    let inventory = game.player.inventory();
    let made = inventory.get_stack(0);
    assert!(!made.is_empty());
    assert_eq!(game.count(made.item), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_is_clicked_only_within_reach() -> TestResult {
    let game = joined().await?;
    let world = game.player.world();
    world
        .level
        .get_or_fetch_chunk(Vector2::new(10, 10), |_| ())
        .await;
    // Outside of the spawn protection
    let ground = BlockPos::new(168, 200, 168);
    world.set_block_state(
        &ground,
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    let click = |player_y: f64| {
        let inventory = game.player.inventory();
        inventory.set_stack(0, ItemStack::new(1, &Item::DIRT));
        let position = Vector3::new(168.5, player_y, 171.5);
        game.player.living_entity.entity.set_pos(position);
        game.use_item_at(0, 0, ground);
        inventory.get_stack(0).is_empty()
    };

    assert!(!click(300.0));
    assert!(click(201.0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slots_of_a_crafter_are_named_right() -> TestResult {
    let game = joined().await?;
    let crafter = Arc::new(CrafterBlockEntity::new(BlockPos::ZERO));
    let menu = CrafterScreenHandler::new(
        1,
        game.player.inventory(),
        crafter.clone(),
        crafter,
        None,
        false,
    );
    let hotbar = map_bedrock_container_slot(&menu, ContainerName::HotBar, 0);
    assert_eq!(hotbar, Some(CrafterScreenHandler::USE_ROW_SLOT_START));
    let past_the_grid = map_bedrock_container_slot(&menu, ContainerName::LevelEntity, 9);
    assert_eq!(past_the_grid, None);
    let past_the_hotbar = map_bedrock_container_slot(&menu, ContainerName::HotBar, 9);
    assert_eq!(past_the_hotbar, None);
    Ok(())
}
