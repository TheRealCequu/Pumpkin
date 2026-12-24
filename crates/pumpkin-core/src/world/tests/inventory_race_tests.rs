//! Two players of one region tick at the same time, and one can hit or kill the other.

use std::sync::Arc;

use pumpkin_data::{
    damage::DamageType, data_component_impl::EquipmentSlot, item::Item, item_stack::ItemStack,
};
use pumpkin_inventory::{Inventory, screen_handler::ScreenHandler};
use pumpkin_protocol::{
    codec::var_int::VarInt,
    java::server::play::{SClientCommand, SlotActionType},
};

use super::client_input_tests::{Fixture, TestResult, fixture};
use crate::{entity::EntityBase, net::ClientPlatform};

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
        client.handle_client_status(player, &SClientCommand { action_id });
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
    assert!(is_accepted());
    Ok(())
}
