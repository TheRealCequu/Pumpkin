//! An item that is used up stays in the hand as a stack of zero.

use std::sync::atomic::Ordering::Relaxed;

use pumpkin_data::{damage::DamageType, item::Item, item_stack::ItemStack};
use pumpkin_protocol::{codec::var_int::VarInt, java::server::play::SUseItem};
use pumpkin_util::Hand;

use super::client_input_tests::{TestResult, fixture};
use crate::{entity::EntityBase, net::ClientPlatform};

#[tokio::test(flavor = "multi_thread")]
async fn a_totem_saves_only_once() -> TestResult {
    for hand in [Hand::Right, Hand::Left] {
        let fixture = fixture().await?;
        let player = &fixture.player;
        player
            .inventory()
            .set_stack_in_hand(hand, ItemStack::new(1, &Item::TOTEM_OF_UNDYING));
        let mut healths = Vec::new();
        for _ in 0..2 {
            player.living_entity.hurt_cooldown.store(0, Relaxed);
            player.damage(player.as_ref(), 1000.0, DamageType::STARVE);
            healths.push(player.living_entity.health.load());
        }
        assert_eq!(healths, [1.0, 0.0], "{hand:?}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_eaten_apple_is_not_eaten_again() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let ClientPlatform::Java(client) = player.client.as_ref() else {
        return Err("a Java player".into());
    };
    let mut starts_to_eat = Vec::new();
    for count in [1, 0] {
        player.inventory().set_stack_in_hand(
            Hand::Right,
            ItemStack::new(1, &Item::GOLDEN_APPLE).copy_with_count(count),
        );
        client.handle_use_item(
            player,
            &SUseItem {
                hand: VarInt(0),
                sequence: VarInt(1),
                yaw: 0.0,
                pitch: 0.0,
            },
            &fixture.server,
        );
        starts_to_eat.push(player.living_entity.item_use_time.swap(0, Relaxed) > 0);
    }
    assert_eq!(starts_to_eat, [true, false]);
    Ok(())
}
