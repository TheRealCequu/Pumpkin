//! Two players of one region tick at the same time, and one can hit or kill the other.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

use pumpkin_data::{
    Block, damage::DamageType, data_component_impl::EquipmentSlot, dimension::Dimension,
    item::Item, item_stack::ItemStack, packet::CURRENT_MC_VERSION,
};
use pumpkin_inventory::{Inventory, screen_handler::ScreenHandler};
use pumpkin_protocol::{
    ClientPacket, RawPacket,
    codec::var_int::VarInt,
    java::server::play::{SClientCommand, SPlayerAction, SlotActionType, Status},
    packet::MultiVersionJavaPacket,
};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2, vector3::Vector3};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};

use super::{
    client_input_tests::{Fixture, TestResult, fixture},
    listener_lock_tests::listen,
};
use crate::{
    entity::{EntityBase, player::Player},
    net::ClientPlatform,
    plugin::api::events::{
        entity::{
            entity_death::{EntityDeathEvent, PlayerDeathEvent},
            entity_resurrect::EntityResurrectEvent,
        },
        player::{
            player_change_world::PlayerChangeWorldEvent, player_drop_item::PlayerDropItemEvent,
        },
    },
};

fn screen(fixture: &Fixture) -> Arc<std::sync::Mutex<dyn ScreenHandler>> {
    fixture
        .player
        .current_screen_handler
        .lock()
        .unwrap()
        .clone()
}

fn click(fixture: &Fixture, slot: i32, button: i32, mode: SlotActionType) {
    let screen = screen(fixture);
    let mut screen = screen.lock().unwrap();
    screen.on_slot_click(slot, button, mode, fixture.player.as_ref());
}

#[tokio::test(flavor = "multi_thread")]
async fn armor_taken_off_during_a_hit_is_not_doubled() -> TestResult {
    const CHEST_SLOT: usize = 6;
    let fixture = fixture().await?;
    for _ in 0..100 {
        let (slot, cursor) = {
            let screen = screen(&fixture);
            let screen = screen.lock().unwrap();
            let menu = screen.get_behaviour();
            (menu.slots[CHEST_SLOT].clone(), menu.cursor_stack.clone())
        };
        slot.set_stack(ItemStack::new(1, &Item::DIAMOND_CHESTPLATE));
        *cursor.lock().unwrap() = ItemStack::EMPTY.clone();
        std::thread::scope(|scope| {
            let hits = scope.spawn(|| {
                for _ in 0..300 {
                    fixture.player.damage_item_in_slot(&EquipmentSlot::CHEST, 1);
                }
            });
            while !hits.is_finished() {
                click(&fixture, CHEST_SLOT as i32, 0, SlotActionType::Pickup);
            }
        });
        let count = slot.get_cloned_stack().item_count + cursor.lock().unwrap().item_count;
        assert_eq!(count, 1);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_killed_in_its_own_turn_drops_its_items_after_it() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player
        .inventory()
        .set_stack(0, ItemStack::new(16, &Item::SNOWBALL));
    let turn = player.get_entity().claim_tick();
    let held = player.inventory().held_item();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                player
                    .living_entity
                    .on_death(DamageType::GENERIC, None, None);
            })
            .join()
    })
    .unwrap();
    // The rest of a throw.
    player.inventory().set_held_item(held.copy_with_count(15));
    let items = || {
        fixture
            .world
            .entities
            .load()
            .iter()
            .filter(|entity| entity.get_item_entity().is_some())
            .count()
    };
    assert_eq!(items(), 0);
    player.run_tick_work();
    drop(turn);
    assert!(player.inventory().is_empty());
    assert_eq!(items(), 1);
    Ok(())
}

/// The respawn would clear the items before they fall. Tasks don't run here until the test waits.
#[tokio::test]
async fn a_respawn_waits_for_the_items_of_the_death() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let ClientPlatform::Java(client) = player.client.as_ref() else {
        return Err("a Java player".into());
    };
    let is_accepted = || {
        let action_id = VarInt(SClientCommand::PERFORM_RESPAWN);
        client.handle_client_status(&fixture.server, player, &SClientCommand { action_id });
        player.begin_respawn().is_none()
    };
    let _turn = player.get_entity().claim_tick();
    player.living_entity.health.store(0.0);
    let kill = || {
        player
            .living_entity
            .on_death(DamageType::GENERIC, None, None);
    };
    std::thread::scope(|scope| scope.spawn(kill).join()).unwrap();
    assert!(!is_accepted());
    player.run_tick_work();
    // This revives nobody.
    player.set_health(20.0);
    assert!(is_accepted());
    Ok(())
}

/// The player throws one of 16 snowballs, and is killed on another thread while plugins hear of it.
#[tokio::test(flavor = "multi_thread")]
async fn who_is_killed_during_a_packet_finishes_it_first() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let stack = ItemStack::new(16, &Item::SNOWBALL);
    player.inventory().set_stack(0, stack);
    let fallen = {
        let world = fixture.world.clone();
        move || -> u32 {
            let entities = world.entities.load();
            let items = entities
                .iter()
                .filter_map(|entity| entity.get_item_entity());
            items.map(|item| u32::from(item.stack().item_count)).sum()
        }
    };
    let (killed, seen) = (player.clone(), Arc::new(std::sync::Mutex::new(Vec::new())));
    let (seen_there, fallen_there) = (seen.clone(), fallen.clone());
    listen(&fixture.server, move |_: &mut PlayerDropItemEvent| {
        let kill = || {
            killed.living_entity.hurt_cooldown.store(0, Relaxed);
            killed.damage(killed.as_ref(), 1000.0, DamageType::STARVE)
        };
        std::thread::scope(|scope| scope.spawn(kill).join()).unwrap();
        let undecided = killed.death_undecided.load(Relaxed);
        seen_there.lock().unwrap().push((fallen_there(), undecided));
    });
    let throw = SPlayerAction {
        status: VarInt(Status::DropItem as i32),
        position: BlockPos::ZERO,
        face: 0,
        sequence: VarInt(0),
    };
    let mut payload = Vec::new();
    throw.write_packet_data(&mut payload, &CURRENT_MC_VERSION)?;
    let packet = RawPacket {
        id: SPlayerAction::to_id(CURRENT_MC_VERSION),
        payload: payload.into(),
    };
    assert!(player.queue_inbound(packet));

    let turn = player.get_entity().claim_tick();
    player.process_inbound_packets(|_| true);
    drop(turn);
    assert_eq!(*seen.lock().unwrap(), [(0, true)]);
    assert!(player.inventory().is_empty());
    assert_eq!(fallen(), 16);
    assert!(!player.death_undecided.load(Relaxed));
    // The others see the death by the health.
    let data = &player.get_entity().synched_data;
    let told = data.get_non_default_values_for_version(&CURRENT_MC_VERSION);
    player.living_entity.set_health(0.0);
    assert_eq!(
        told,
        data.get_non_default_values_for_version(&CURRENT_MC_VERSION)
    );
    Ok(())
}

/// A listener on another thread asks for the respawn while the death still runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_respawn_out_of_the_event_of_the_death_comes_after_it() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player
        .inventory()
        .set_stack(0, ItemStack::new(16, &Item::SNOWBALL));
    let runtime = tokio::runtime::Handle::current();
    listen(&fixture.server, move |event: &mut PlayerDeathEvent| {
        let respawn = || runtime.block_on(event.player.respawn_by_plugin());
        std::thread::scope(|scope| scope.spawn(respawn).join()).unwrap();
    });
    let mut healths = Vec::new();
    // Killed in the own turn, and in the middle of it by somebody else.
    for by_other in [false, true] {
        player.living_entity.reset_state();
        player.respawn_requested.store(false, Relaxed);
        let kill = || {
            player.living_entity.health.store(0.0);
            player
                .living_entity
                .on_death(DamageType::GENERIC, None, None);
        };
        let turn = player.get_entity().claim_tick();
        if by_other {
            std::thread::scope(|scope| scope.spawn(kill).join()).unwrap();
        } else {
            kill();
        }
        player.run_tick_work();
        drop(turn);
        healths.push((
            player.living_entity.health.load(),
            player.living_entity.dead.load(Relaxed),
            player.respawn_requested.load(Relaxed),
        ));
        player.after_death.store(None);
    }
    assert_eq!(healths, [(0.0, true, true); 2]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn who_leaves_while_the_death_waits_leaves_the_items_behind() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player
        .inventory()
        .set_stack(0, ItemStack::new(16, &Item::SNOWBALL));
    let turn = player.get_entity().claim_tick();
    let kill = || {
        player
            .living_entity
            .on_death(DamageType::GENERIC, None, None);
    };
    std::thread::scope(|scope| scope.spawn(kill).join()).unwrap();
    assert!(!player.inventory().is_empty());
    drop(turn);
    player.end_ticks().await;
    assert!(player.inventory().is_empty());
    let entities = fixture.world.entities.load();
    let items = entities
        .iter()
        .filter_map(|entity| entity.get_item_entity());
    assert_eq!(items.count(), 1);
    Ok(())
}

/// The second hit comes from another thread, after the first one has seen the totem.
#[tokio::test(flavor = "multi_thread")]
async fn one_totem_saves_from_two_hits_at_once() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player
        .inventory()
        .set_stack(0, ItemStack::new(1, &Item::TOTEM_OF_UNDYING));
    let (hit, is_second) = (player.clone(), AtomicBool::new(false));
    listen(&fixture.server, move |_: &mut EntityResurrectEvent| {
        if !is_second.swap(true, Relaxed) {
            let save = || is_saved(&hit);
            assert!(std::thread::scope(|scope| scope.spawn(save).join()).unwrap());
        }
    });
    player.living_entity.health.store(0.0);
    assert!(is_saved(player));
    assert_eq!(player.living_entity.health.load(), 1.0);
    // Who saw the health before the totem worked, but looks for a totem after it.
    assert!(is_saved(player));
    player.living_entity.health.store(0.0);
    assert!(!is_saved(player));
    Ok(())
}

fn is_saved(player: &Player) -> bool {
    player
        .living_entity
        .check_totem_death_protection(player, &DamageType::GENERIC)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bed_whose_chunk_cannot_load_now_is_kept() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let is_kept = || player.respawn_point.lock().unwrap().is_some();
    let bed = BlockPos::new(1000, 70, 8);
    player.set_respawn_point(&fixture.world, bed, 0.0, 0.0, false);
    // No chunk loads any more.
    let level = &fixture.world.level;
    level.shut_down_chunk_system.store(true, Relaxed);
    player.living_entity.health.store(0.0);
    player.respawn().await;
    assert!(is_kept());

    let chunk = bed.chunk_position();
    for x in chunk.x - 1..=chunk.x + 1 {
        for z in chunk.y - 1..=chunk.y + 1 {
            let empty = ChunkData::empty_sync(x, z);
            level.loaded_chunks.insert(Vector2::new(x, z), empty);
        }
    }
    player.living_entity.health.store(0.0);
    player.respawn().await;
    assert!(!is_kept());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_takes_nothing_from_who_it_respawns_alive() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player
        .inventory()
        .set_stack(0, ItemStack::new(16, &Item::SNOWBALL));
    player.set_experience(7, 0.5, 5);
    player.living_entity.set_health(5.0);
    player.get_entity().set_pos(Vector3::new(12.5, 250.0, 12.5));
    player.respawn_by_plugin().await;
    let spawn_x = fixture.world.folder_info.load().spawn_x;
    assert_eq!(player.position().x, f64::from(spawn_x) + 0.5);
    assert_eq!(player.living_entity.health.load(), 5.0);
    assert_eq!(player.experience_level.load(Relaxed), 7);
    assert_eq!(player.inventory().held_item().item_count, 16);
    Ok(())
}

/// A listener keeps the player out of the world of the anchor.
#[tokio::test(flavor = "multi_thread")]
async fn a_respawn_kept_out_of_a_world_costs_no_charge() -> TestResult {
    type Anchor = pumpkin_data::block_properties::RespawnAnchorLikeProperties;

    let fixture = fixture().await?;
    let player = &fixture.player;
    let nether = fixture
        .server
        .create_world("Nether".into(), Dimension::THE_NETHER)?;
    let anchor = BlockPos::new(100, 64, 8);
    for x in 5..=7 {
        for z in -1..=1 {
            let empty = ChunkData::empty_sync(x, z);
            nether.level.loaded_chunks.insert(Vector2::new(x, z), empty);
        }
    }
    let charged = Anchor { charges: 1 }.to_state_id(&Block::RESPAWN_ANCHOR);
    nether.set_block_state(&anchor, charged, BlockFlags::empty());
    let floor = Block::STONE.default_state.id;
    nether.set_block_state(&anchor.add(0, -1, -1), floor, BlockFlags::empty());
    player.set_respawn_point(&nether, anchor, 0.0, 0.0, false);
    let calls = AtomicU32::new(0);
    listen(
        &fixture.server,
        move |event: &mut PlayerChangeWorldEvent| match calls.fetch_add(1, Relaxed) {
            0 => event.cancelled = true,
            1 => event.new_world = event.previous_world.clone(),
            _ => {}
        },
    );
    let charges = || Anchor::from_state_id(nether.get_block_state_id(&anchor)).charges;

    player.living_entity.health.store(0.0);
    player.respawn().await;
    let spawn_x = fixture.world.folder_info.load().spawn_x;
    assert_eq!(player.position().x, f64::from(spawn_x) + 0.5);
    player.living_entity.health.store(0.0);
    player.respawn().await;
    assert!(Arc::ptr_eq(&player.world(), &fixture.world));
    assert_eq!(charges(), 1);

    player.living_entity.health.store(0.0);
    player.respawn().await;
    assert!(Arc::ptr_eq(&player.world(), &nether));
    assert_eq!(charges(), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_heal_in_the_event_of_the_death_revives_nobody() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let healed = player.clone();
    listen(&fixture.server, move |_: &mut EntityDeathEvent| {
        healed.set_health(20.0);
    });
    player.damage(player.as_ref(), 1000.0, DamageType::STARVE);
    assert!(player.living_entity.dead.load(Relaxed));
    assert_eq!(player.living_entity.health.load(), 0.0);
    Ok(())
}
