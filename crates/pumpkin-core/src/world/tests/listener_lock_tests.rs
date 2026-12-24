//! A plugin's listener may wait for another thread, or stop all other ticks. So the locks that
//! those need must be free while an event fires.

use std::sync::{
    Arc, Mutex, TryLockError,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use pumpkin_data::{
    Block, BlockStateId, Enchantment,
    biome::Biome,
    block_properties::{LecternLikeProperties, TrialSpawnerState},
    data_component::DataComponent,
    data_component_impl::{DataComponentImpl, WritableBookContentImpl},
    dimension::Dimension,
    entity::EntityType,
    item::Item,
    item_stack::ItemStack,
    screen::WindowType,
    trial_spawner::TrialSpawnerKey,
};
use pumpkin_inventory::{
    Inventory, SimpleInventory,
    crafting::crafting_screen_handler::CraftingTableScreenHandler,
    enchanting::enchanting_screen_handler::EnchantingTableScreenHandler,
    generic_container_screen_handler::create_generic_9x6,
    screen_handler::{InventoryPlayer, ScreenHandler, SharedScreenHandler},
};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::{
    codec::{item_stack_seralizer::OptionalItemStackHash, var_int::VarInt},
    java::server::play::{SClickSlot, SContainerButtonClick, SPlaceRecipe, SlotActionType},
};
use pumpkin_util::{
    Difficulty, PermissionLvl,
    math::{position::BlockPos, vector2::Vector2},
    text::TextComponent,
};
use pumpkin_world::{
    chunk::ChunkData,
    world::{BlockFlags, WorldPortalExt},
};
use uuid::Uuid;

use crate::{
    block::entities::{
        BlockEntity,
        lectern::LecternBlockEntity,
        trial_spawner::{
            PlayerDetector, TrialSpawner, TrialSpawnerBlockEntity, TrialSpawnerFullConfig,
        },
    },
    entity::{
        EntityBase,
        ai::test_support,
        player::{Player, held_calls::HeldCalls},
    },
    net::ClientPlatform,
    plugin::{
        BoxFuture, EventPriority, EventRwHandler, Payload,
        api::events::{
            block::note_play::NotePlayEvent,
            enchantment::{EnchantItemEvent, PrepareItemEnchantEvent},
            entity::{entity_spawn::EntitySpawnEvent, trial_spawner_spawn::TrialSpawnerSpawnEvent},
            world::generic_game::GenericGameEvent,
        },
        api::gui::{PluginInventory, PluginScreenHandler},
        player::{
            inventory_close::InventoryCloseEvent, inventory_interact::InventoryClickEvent,
            player_command_send::PlayerCommandSendEvent,
            player_level_change::PlayerLevelChangeEvent,
            player_statistic_increment::PlayerStatisticIncrementEvent,
        },
    },
    server::Server,
    world::{World, WorldPortal, raid::Raid},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Listener<F>(F);

impl<E: Payload, F: Fn(&mut E) + Send + Sync> EventRwHandler<E> for Listener<F> {
    fn handle<'a>(&'a self, _server: &'a Arc<Server>, event: &'a mut E) -> BoxFuture<'a, ()> {
        Box::pin(async move { (self.0)(event) })
    }
}

pub(super) fn listen<E: Payload + 'static>(
    server: &Server,
    listener: impl Fn(&mut E) + Send + Sync + 'static,
) {
    server.plugin_manager.register_blocking(
        Arc::new(Listener(listener)),
        EventPriority::Normal,
        None,
    );
}

/// Whether the lock was free, once per event.
type Seen = Arc<Mutex<Vec<bool>>>;

fn is_free<T>(result: &Result<T, TryLockError<T>>) -> bool {
    !matches!(result, Err(TryLockError::WouldBlock))
}

fn note(seen: &Seen, is_free: bool) {
    seen.lock().unwrap().push(is_free);
}

fn assert_always_free(seen: &Seen) {
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        !seen.is_empty() && seen.iter().all(|free| *free),
        "{seen:?}"
    );
}

fn overworld(server: &Server) -> Arc<World> {
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    world
        .level
        .loaded_chunks
        .insert(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
    world
}

fn is_screen_free(player: &Player) -> bool {
    is_free(&player.current_screen_handler.try_lock())
        && is_free(
            &player
                .current_screen_handler
                .lock()
                .unwrap()
                .clone()
                .try_lock(),
        )
}

fn click(player: &Arc<Player>, server: &Arc<Server>, slot: i16, mode: SlotActionType) {
    let sync_id = player
        .current_screen_handler
        .lock()
        .unwrap()
        .lock()
        .unwrap()
        .sync_id();
    player.on_slot_click(
        SClickSlot {
            sync_id: VarInt(i32::from(sync_id)),
            revision: VarInt(0),
            slot,
            button: 0,
            mode,
            length_of_array: VarInt(0),
            array_of_changed_slots: Vec::new(),
            carried_item: OptionalItemStackHash(None),
        },
        server,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn op_and_deop_do_not_fire_events_with_the_operators_locked() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Op")?;
    let seen = Seen::default();
    listen(&server, {
        let (server, seen) = (Arc::downgrade(&server), seen.clone());
        move |_: &mut PlayerCommandSendEvent| {
            let server = server.upgrade().unwrap();
            note(&seen, is_free(&server.data.operator_config.try_write()));
        }
    });

    let console = crate::command::CommandSender::Console.into_source(&server);
    for (command, level) in [
        ("op Op", server.basic_config.op_permission_level),
        ("deop Op", PermissionLvl::Zero),
    ] {
        server
            .command_dispatcher
            .load()
            .execute_input(command, &console)
            .map_err(|error| error.message.get_text())?;
        assert_eq!(player.permission_lvl.load(), level);
        assert_always_free(&seen);
    }
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listener_may_close_the_screen_whose_click_dropped_an_item() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Click")?;
    let seen = Seen::default();
    listen(&server, {
        let (player, seen) = (player.clone(), seen.clone());
        move |_: &mut EntitySpawnEvent| {
            let is_free = is_screen_free(&player);
            note(&seen, is_free);
            if is_free {
                player.on_handled_screen_closed();
            }
        }
    });
    let hold = |stack: ItemStack| {
        let screen = player.current_screen_handler.lock().unwrap().clone();
        let screen = screen.lock().unwrap();
        *screen.get_behaviour().cursor_stack.lock().unwrap() = stack;
    };
    let dropped = || {
        let mut count = 0;
        for entity in world.entities.load().iter() {
            if let Some(item) = entity.get_item_entity() {
                item.insert_into(|stack| {
                    count += i32::from(stack.item_count);
                    stack
                });
            }
        }
        count
    };

    hold(ItemStack::new(3, &Item::DIAMOND));
    click(&player, &server, -999, SlotActionType::Pickup);
    assert_always_free(&seen);
    assert_eq!(dropped(), 3);

    // A full inventory drops what the closed screen gives back.
    for slot in 0..36 {
        player
            .inventory()
            .set_stack(slot, ItemStack::new(64, &Item::STONE));
    }
    hold(ItemStack::new(4, &Item::DIAMOND));
    player.on_handled_screen_closed();
    assert_always_free(&seen);
    assert_eq!(dropped(), 7);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enchanting_asks_plugins_with_the_table_unlocked() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Enchant")?;
    player.set_experience_level(30, true);
    let table: Arc<dyn Inventory> = Arc::new(SimpleInventory::new(2));
    let screen = Arc::new(Mutex::new(EnchantingTableScreenHandler::new(
        1,
        &player.inventory,
        &table,
        0,
        15,
    )));
    *player.current_screen_handler.lock().unwrap() = screen.clone();
    assert_eq!(
        player
            .current_screen_handler
            .lock()
            .unwrap()
            .lock()
            .unwrap()
            .window_type(),
        Some(WindowType::Enchantment)
    );
    let seen = Seen::default();
    listen(&server, {
        let (player, seen) = (player.clone(), seen.clone());
        move |event: &mut PrepareItemEnchantEvent| {
            note(&seen, is_screen_free(&player));
            event.level_requirements = [7, 0, 0];
        }
    });
    let swap = Arc::new(AtomicBool::new(true));
    listen(&server, {
        let (player, seen, swap, table) =
            (player.clone(), seen.clone(), swap.clone(), table.clone());
        move |_: &mut EnchantItemEvent| {
            note(&seen, is_screen_free(&player));
            if swap.load(Ordering::Relaxed) {
                table.set_stack(0, ItemStack::new(1, &Item::IRON_SWORD));
            }
        }
    });

    table.set_stack(1, ItemStack::new(3, &Item::LAPIS_LAZULI));
    player
        .inventory()
        .set_stack(0, ItemStack::new(1, &Item::DIAMOND_SWORD));
    click(&player, &server, 29, SlotActionType::QuickMove);
    assert_eq!(table.get_stack(0).item.id, Item::DIAMOND_SWORD.id);
    assert_always_free(&seen);
    assert_eq!(screen.lock().unwrap().level_requirements, [7, 0, 0]);

    let press = || {
        player.on_container_button_click(&SContainerButtonClick {
            window_id: VarInt(1),
            button_id: VarInt(0),
        });
    };
    // The enchantments were for another sword.
    press();
    assert_always_free(&seen);
    assert!(!table.get_stack(0).has_enchantments());
    assert_eq!(table.get_stack(1).item_count, 3);

    swap.store(false, Ordering::Relaxed);
    press();
    assert_always_free(&seen);
    assert!(table.get_stack(0).has_enchantments());
    assert_eq!(table.get_stack(1).item_count, 2);
    assert_eq!(player.experience_level.load(Ordering::Relaxed), 29);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_and_new_boots_change_blocks_with_the_screen_unlocked() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Reader")?;
    let seen = Seen::default();
    listen(&server, {
        let (player, seen) = (player.clone(), seen.clone());
        move |_: &mut NotePlayEvent| note(&seen, is_screen_free(&player))
    });
    listen(&server, {
        let (player, seen) = (player.clone(), seen.clone());
        move |_: &mut GenericGameEvent| note(&seen, is_screen_free(&player))
    });

    let pos = BlockPos::new(8, 64, 8);
    player.get_entity().set_pos(pos.to_centered_f64());
    world.set_block_state(
        &pos.east(),
        Block::NOTE_BLOCK.default_state.id,
        BlockFlags::empty(),
    );
    let mut lectern = LecternLikeProperties::default(&Block::LECTERN);
    lectern.has_book = true;
    let state = lectern.to_state_id(&Block::LECTERN);
    world.set_block_state(&pos, state, BlockFlags::empty());
    let entity = LecternBlockEntity::new(pos);
    *entity.book.lock().unwrap() = ItemStack::new_with_component(
        1,
        &Item::WRITABLE_BOOK,
        vec![(
            DataComponent::WritableBookContent,
            Some(
                WritableBookContentImpl {
                    pages: vec![String::new().into(); 2].into(),
                }
                .to_dyn(),
            ),
        )],
    );
    world.add_block_entity(Arc::new(entity));
    let factory = server
        .block_registry
        .get_screen_handler_factory(&Block::LECTERN, &player, &pos, &server, &world)
        .ok_or("no lectern")?;
    let window = player
        .open_handled_screen(factory.as_ref(), Some(pos))
        .ok_or("no screen")?;
    seen.lock().unwrap().clear();
    player.on_container_button_click(&SContainerButtonClick {
        window_id: VarInt(i32::from(window)),
        button_id: VarInt(2),
    });
    assert_always_free(&seen);
    player.on_handled_screen_closed();

    let water = pos.down();
    world.set_block_state(&pos, BlockStateId::AIR, BlockFlags::empty());
    world.set_block_state(&water, Block::WATER.default_state.id, BlockFlags::empty());
    player
        .get_entity()
        .set_pos(pos.to_f64().add_raw(0.5, 0.0, 0.5));
    player.get_entity().on_ground.store(true, Ordering::Relaxed);
    let mut boots = ItemStack::new(1, &Item::DIAMOND_BOOTS);
    boots.add_enchantment(&Enchantment::FROST_WALKER, 1);
    player.inventory().set_stack(0, boots);
    seen.lock().unwrap().clear();
    click(&player, &server, 36, SlotActionType::QuickMove);
    assert_eq!(world.get_block(&water), &Block::FROSTED_ICE);
    assert_always_free(&seen);
    server.shutdown().await;
    Ok(())
}

/// The levels are paid before the anvil is used.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_anvil_wears_off_although_a_listener_closed_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Smith")?;
    listen(&server, {
        let player = player.clone();
        move |_: &mut PlayerLevelChangeEvent| player.on_handled_screen_closed()
    });
    let pos = BlockPos::new(8, 64, 8);
    world.set_block_state(&pos, Block::ANVIL.default_state.id, BlockFlags::empty());

    // An anvil takes damage in 12 of 100 uses.
    for _ in 0..200 {
        player.set_experience_level(5, true);
        player.open_container_pos.store(Some(pos));
        let held = HeldCalls::start(&player);
        InventoryPlayer::add_experience_levels(player.as_ref(), -1);
        InventoryPlayer::use_anvil(player.as_ref());
        drop(held);
        assert_eq!(player.open_container_pos.load(), None);
    }
    assert_ne!(world.get_block(&pos), &Block::ANVIL);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_won_raid_rewards_its_heroes_with_the_raids_unlocked() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    test_support::load_entities(&world, Vector2::new(0, 0));
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Hero")?;
    let seen = Seen::default();
    listen(&server, {
        let (world, seen) = (Arc::downgrade(&world), seen.clone());
        move |_: &mut PlayerStatisticIncrementEvent| {
            let world = world.upgrade().unwrap();
            let is_visible = world
                .raids
                .try_lock()
                .is_ok_and(|raids| raids.get(1).is_some_and(Raid::is_victory));
            note(
                &seen,
                is_visible && is_free(&world.raids_tick_lock.try_lock()),
            );
        }
    });
    let mut raid = Raid::new(1, BlockPos::new(8, 64, 8), Difficulty::Normal);
    raid.started = true;
    raid.groups_spawned = raid.num_groups;
    raid.post_raid_ticks = 40;
    raid.add_hero_of_the_village(player.gameprofile.id);
    world.raids.lock().unwrap().raid_map.insert(raid.id, raid);

    world.tick_raids(&world.regions.root);
    assert_always_free(&seen);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listener_may_change_the_trial_spawner_that_spawns() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let pos = BlockPos::new(8, 64, 8);
    for (block, pos) in [(&Block::STONE, pos.down()), (&Block::TRIAL_SPAWNER, pos)] {
        world.set_block_state(&pos, block.default_state.id, BlockFlags::empty());
    }
    let mut config = TrialSpawnerFullConfig::from_key(&TrialSpawnerKey::Breeze);
    config.normal.spawn_range = 0;
    let mut trial = TrialSpawner::new(config, PlayerDetector::default());
    trial.data.registered_players.insert(Uuid::new_v4());
    trial.set_state(&world, pos, TrialSpawnerState::Active);
    let spawner = Arc::new(TrialSpawnerBlockEntity::new(pos));
    *spawner.trial_spawner.lock().unwrap() = trial;
    world.add_block_entity(spawner.clone());
    let seen = Seen::default();
    listen(&server, {
        let (world, spawner, seen) = (Arc::downgrade(&world), spawner.clone(), seen.clone());
        move |_: &mut TrialSpawnerSpawnEvent| {
            let is_free = is_free(&spawner.trial_spawner.try_lock());
            note(&seen, is_free);
            if is_free {
                spawner.set_entity_type(&EntityType::HUSK, &world.upgrade().unwrap());
            }
        }
    });

    for _ in 0..64 {
        BlockEntity::tick(spawner.as_ref(), &world);
        if !seen.lock().unwrap().is_empty() {
            break;
        }
    }
    assert_always_free(&seen);
    {
        let spawner = spawner.trial_spawner.lock().unwrap();
        let next = spawner.normal_config().pick_spawn_data().ok_or("no mob")?;
        assert_eq!(next.entity_type, Some(&EntityType::HUSK));
        assert_eq!(spawner.data.total_mobs_spawned, 0);
    };
    server.shutdown().await;
    Ok(())
}

/// A listener that looks at the chunk would wait for the thread that waits for its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_that_makes_chunks_waits_for_no_listener() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let seen = Seen::default();
    listen(&server, {
        let seen = seen.clone();
        move |_: &mut EntitySpawnEvent| note(&seen, true)
    });
    let villager = || {
        let mut nbt = NbtCompound::new();
        nbt.put_string("id", "minecraft:villager".to_string());
        nbt.put_list("Pos", vec![8.0.into(), 64.0.into(), 8.0.into()]);
        nbt
    };

    WorldPortal(world.clone()).spawn_structure_entities(vec![(villager(), &Biome::PLAINS, true)]);
    assert_eq!(world.entities.load().iter().count(), 1);
    assert!(seen.lock().unwrap().is_empty());

    world.spawn_structure_entity(villager(), None, true);
    assert_eq!(world.entities.load().iter().count(), 2);
    assert_always_free(&seen);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_click_is_dropped_when_a_listener_closed_the_window() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Clicker")?;
    let screen = create_generic_9x6(
        1,
        player.inventory(),
        Arc::new(SimpleInventory::new(54)),
        player.as_ref(),
    );
    player.open_handled_screen_direct(Arc::new(Mutex::new(screen)), &TextComponent::text("Menu"));
    player
        .inventory()
        .set_stack(9, ItemStack::new(3, &Item::STONE));
    listen(&server, {
        let player = player.clone();
        move |_: &mut InventoryClickEvent| player.close_handled_screen()
    });
    // Slot 9 is a chest slot in the menu, but the stone in the inventory that is open afterwards.
    click(&player, &server, 9, SlotActionType::Throw);
    assert_eq!(player.inventory().get_stack(9).item_count, 3);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_menu_that_closes_takes_no_more_items() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Clicker")?;
    let table = CraftingTableScreenHandler::new(1, player.inventory(), None);
    player.open_handled_screen_direct(Arc::new(Mutex::new(table)), &TextComponent::text("Menu"));
    player
        .inventory()
        .set_stack(0, ItemStack::new(3, &Item::STONE));

    // Another thread closes the menu during the click and is not done with it before the end.
    let (closing, is_closing) = mpsc::channel();
    let (clicked, is_clicked) = mpsc::channel();
    let (is_closing, is_clicked) = (Mutex::new(is_closing), Mutex::new(is_clicked));
    let patience = Duration::from_secs(10);
    listen(&server, move |_: &mut InventoryCloseEvent| {
        let _ = closing.send(());
        let _ = is_clicked.lock().unwrap().recv_timeout(patience);
    });
    let closer = Arc::new(Mutex::new(None));
    listen(&server, {
        let (player, closer) = (player.clone(), closer.clone());
        move |_: &mut InventoryClickEvent| {
            let player = player.clone();
            *closer.lock().unwrap() =
                Some(std::thread::spawn(move || player.close_handled_screen()));
            is_closing.lock().unwrap().recv_timeout(patience).unwrap();
        }
    });
    // The first slot of the hotbar.
    click(&player, &server, 37, SlotActionType::QuickMove);
    clicked.send(())?;
    let closer = closer.lock().unwrap().take().ok_or("nobody closed it")?;
    closer.join().map_err(|_| "closing failed")?;

    assert_eq!(player.inventory().count_item(&Item::STONE), 3);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_menu_stays_open_that_a_listener_opens_while_another_closes() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Clicker")?;
    let menu = |sync_id| -> SharedScreenHandler {
        let table = CraftingTableScreenHandler::new(sync_id, player.inventory(), None);
        Arc::new(Mutex::new(table))
    };
    let (first, second) = (menu(1), menu(2));
    let next = Arc::new(Mutex::new(vec![
        first.clone(),
        first.clone(),
        second.clone(),
    ]));
    listen(&server, {
        let (player, next) = (player.clone(), next.clone());
        move |_: &mut InventoryCloseEvent| {
            let next = next.lock().unwrap().pop();
            if let Some(next) = next {
                player.open_handled_screen_direct(next, &TextComponent::text("Next"));
            }
        }
    });
    player.open_handled_screen_direct(first.clone(), &TextComponent::text("Menu"));

    // The first menu comes back after the second one, and after itself.
    for open in [second, first.clone(), first] {
        player.close_handled_screen();
        let current = player.current_screen_handler.lock().unwrap().clone();
        assert!(Arc::ptr_eq(&current, &open));
        assert!(open.lock().unwrap().can_use(player.as_ref()));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_player_drops_what_was_in_a_menu() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Dead")?;
    let table = CraftingTableScreenHandler::new(1, player.inventory(), None);
    table.get_behaviour().slots[1].set_stack(ItemStack::new(3, &Item::DIAMOND));
    player.open_handled_screen_direct(Arc::new(Mutex::new(table)), &TextComponent::text("Menu"));

    player.living_entity.health.store(0.0);
    player.close_handled_screen();

    assert_eq!(player.inventory().count_item(&Item::DIAMOND), 0);
    let dropped = world.entities.load();
    let dropped: Vec<_> = dropped
        .iter()
        .filter_map(|entity| entity.get_item_entity())
        .map(|item| item.get_item_stack().lock().unwrap().item_count)
        .collect();
    assert_eq!(dropped, [3]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_recipe_book_takes_nothing_from_the_menu_of_a_plugin() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = overworld(&server);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Clicker")?;
    let items = Arc::new(PluginInventory::new(10));
    items.set_stack(1, ItemStack::new(1, &Item::DIAMOND));
    let crafting = WindowType::Crafting;
    let menu = PluginScreenHandler::new(1, crafting, player.inventory(), &items, false, false);
    player.open_handled_screen_direct(Arc::new(Mutex::new(menu)), &TextComponent::text("Menu"));

    let ClientPlatform::Java(client) = player.client.as_ref() else {
        return Err("not a Java player".into());
    };
    let packet = SPlaceRecipe {
        container_id: 1,
        recipe_display_id: VarInt(0),
        use_max_items: false,
    };
    client.handle_place_recipe(&server, &player, &packet);

    assert_eq!(player.inventory().count_item(&Item::DIAMOND), 0);
    Ok(())
}
