//! What a protection plugin forbids entities and players to do to the world and to entities.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use pumpkin_data::{
    Block, BlockDirection, BlockStateId,
    damage::DamageType,
    data_component_impl::{EquipmentSlot, PotionContentsImpl},
    effect::StatusEffect,
    entity::EntityType,
    item::Item,
    item_stack::ItemStack,
    potion::Potion,
};
use pumpkin_util::{
    Hand,
    math::{boundingbox::BoundingBox, position::BlockPos, vector3::Vector3},
};
use pumpkin_world::world::BlockFlags;

use super::protection_tests::{TestResult, listen, put, test_world};
use crate::{
    block::{BlockHitResult, entities::end_gateway::EndGatewayBlockEntity},
    entity::{
        Entity, EntityBase,
        ai::test_support,
        area_effect_cloud::AreaEffectCloudEntity,
        decoration::{item_frame::ItemFrameEntity, leash_knot::LeashKnotEntity},
        lightning::LightningBoltEntity,
        mob::conversion::{ConversionParams, convert_to},
        player::Player,
        projectile::{
            HitOutcome, ProjectileHit, ender_pearl::EnderPearlEntity, hit_target_or_deflect_self,
            lingering_potion::LingeringPotionEntity, splash_potion::SplashPotionEntity,
        },
        r#type::from_type,
    },
    item::{
        ItemBehaviour,
        items::{bow::BowItem, crossbow::CrossbowItem, place_on_water::PlaceOnWaterBlockItem},
    },
    plugin::api::events::{
        block::block_place::BlockPlaceEvent,
        entity::{
            creature_spawn::CreatureSpawnReason,
            entity_change_block::EntityChangeBlockEvent,
            entity_combust_by_block::EntityCombustByBlockEvent,
            entity_combust_by_entity::EntityCombustByEntityEvent,
            entity_damage::EntityDamageEvent,
            entity_knockback_by_entity::EntityKnockbackByEntityEvent,
            entity_place::EntityPlaceEvent,
            entity_potion_effect::EffectCause,
            entity_shoot_bow::EntityShootBowEvent,
            entity_transform::EntityTransformEvent,
            entity_unleash::{EntityUnleashEvent, UnleashReason},
            entity_zap::EntityZapEvent,
            lingering_potion_splash::LingeringPotionSplashEvent,
            pig_zap::PigZapEvent,
            potion_splash::PotionSplashEvent,
            projectile_hit::ProjectileHitEvent,
        },
        hanging::{HangingBreakCause, HangingBreakEvent, HangingPlaceEvent},
        player::{
            player_armor_stand_manipulate::PlayerArmorStandManipulateEvent,
            player_bucket_entity::PlayerBucketEntityEvent,
            player_item_frame_change::{ItemFrameChangeAction, PlayerItemFrameChangeEvent},
            player_leash_entity::PlayerLeashEntityEvent,
            player_name_entity::PlayerNameEntityEvent,
            player_portal::PlayerPortalEvent,
            player_shear_entity::PlayerShearEntityEvent,
            player_teleport::{PlayerTeleportEvent, TeleportCause},
        },
        vehicle::{
            vehicle_create::VehicleCreateEvent, vehicle_damage::VehicleDamageEvent,
            vehicle_destroy::VehicleDestroyEvent, vehicle_enter::VehicleEnterEvent,
            vehicle_exit::VehicleExitEvent,
        },
    },
    server::Server,
    world::{World, entity_consent::Combuster, portal::PortalType},
};

const CENTER: BlockPos = BlockPos::new(8, 65, 8);

fn spawn(
    world: &Arc<World>,
    kind: &'static EntityType,
    position: Vector3<f64>,
) -> Arc<dyn EntityBase> {
    let entity = from_type(kind, position, world, uuid::Uuid::new_v4());
    assert!(world.add_entity_silent(entity.clone()));
    entity
}

fn all(world: &World, kind: &'static EntityType) -> Vec<Arc<dyn EntityBase>> {
    let center = CENTER.to_centered_f64();
    let around = BoundingBox::new(center, center).expand(12.0, 12.0, 12.0);
    world.get_entities_of_type_at_box(&around, |found| found == kind)
}

fn player(
    server: &Arc<Server>,
    world: &Arc<World>,
) -> Result<Arc<Player>, Box<dyn std::error::Error>> {
    let (player, peer) = test_support::java_sound_recipient(server, world, "Vandal")?;
    // The connection has to outlive the test.
    std::mem::forget(peer);
    player.set_client_loaded(true);
    player.get_entity().set_pos(CENTER.to_centered_f64());
    Ok(player)
}

/// A frame on the east side of [`CENTER`].
fn frame_with(world: &Arc<World>, item: &'static Item) -> Arc<ItemFrameEntity> {
    put(world, CENTER, &Block::STONE);
    let entity = crate::entity::Entity::new(
        world.clone(),
        CENTER.add(1, 0, 0).to_centered_f64(),
        &EntityType::ITEM_FRAME,
    );
    let frame = Arc::new(ItemFrameEntity::new(entity));
    frame.set_facing(BlockDirection::East);
    frame.set_item(ItemStack::new(1, item), false);
    assert!(world.add_entity_silent(frame.clone()));
    frame
}

fn hit(target: &dyn EntityBase, by: &dyn EntityBase, attacker: &dyn EntityBase) -> bool {
    target.damage_with_context(
        target,
        4.0,
        DamageType::PLAYER_ATTACK,
        None,
        Some(by),
        Some(attacker),
    )
}

/// A listener's answer that the test can change.
fn switch() -> (
    Arc<AtomicBool>,
    impl Fn() -> bool + Clone + Send + Sync + 'static,
) {
    let refuse = Arc::new(AtomicBool::new(true));
    let answer = refuse.clone();
    (refuse, move || answer.load(Ordering::Relaxed))
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_things_break_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let arrow = spawn(&world, &EntityType::ARROW, CENTER.to_centered_f64());
    let (refuse, refused) = switch();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    listen::<HangingBreakEvent>(&server, move |event| {
        event.cancelled = refused();
        log.lock().unwrap().push((
            event.cause,
            event
                .remover
                .as_ref()
                .map(|remover| remover.get_entity().entity_id),
            event
                .causing_entity
                .as_ref()
                .map(|by| by.get_entity().entity_id),
        ));
    });

    let post = CENTER.add(0, 0, 3);
    put(&world, post, &Block::OAK_FENCE);
    let frame = frame_with(&world, &Item::AIR);
    let knot = LeashKnotEntity::create_knot(&world, post);
    for hanging in [frame as Arc<dyn EntityBase>, knot] {
        refuse.store(true, Ordering::Relaxed);
        hit(hanging.as_ref(), arrow.as_ref(), player.as_ref());
        assert!(!hanging.get_entity().is_removed());
        refuse.store(false, Ordering::Relaxed);
        hit(hanging.as_ref(), arrow.as_ref(), player.as_ref());
        assert!(hanging.get_entity().is_removed());
    }
    let by_arrow = (
        HangingBreakCause::Entity,
        Some(arrow.get_entity().entity_id),
        Some(player.entity_id()),
    );
    assert_eq!(*seen.lock().unwrap(), vec![by_arrow; 4]);
    assert_eq!(all(&world, &EntityType::ITEM).len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_falls_when_its_block_is_gone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let frame = frame_with(&world, &Item::DIAMOND);
    let (refuse, refused) = switch();
    listen::<HangingBreakEvent>(&server, move |event| {
        assert_eq!(event.cause, HangingBreakCause::Physics);
        assert!(event.remover.is_none());
        event.cancelled = refused();
    });
    let wait = || {
        for _ in 0..=101 {
            frame.tick(frame.as_ref(), &server);
        }
        frame.get_entity().is_removed()
    };
    assert!(!wait());
    world.set_block_state(&CENTER, BlockStateId::AIR, BlockFlags::empty());
    assert!(!wait());
    assert_eq!(frame.get_item().item, &Item::DIAMOND);
    refuse.store(false, Ordering::Relaxed);
    assert!(wait());
    assert_eq!(all(&world, &EntityType::ITEM).len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_item_of_a_frame_is_protected() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let frame = frame_with(&world, &Item::DIAMOND);
    let (refuse_damage, refused) = switch();
    listen::<EntityDamageEvent>(&server, move |event| event.cancelled = refused());
    let (refuse_change, refused) = switch();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    listen::<PlayerItemFrameChangeEvent>(&server, move |event| {
        event.cancelled = refused();
        log.lock().unwrap().push((event.action, event.item.item.id));
    });

    let take = || {
        hit(frame.as_ref(), player.as_ref(), player.as_ref());
        frame.get_item().is_empty()
    };
    assert!(!take());
    assert!(seen.lock().unwrap().is_empty());
    refuse_damage.store(false, Ordering::Relaxed);
    assert!(!take());
    frame.interact(&player, &mut ItemStack::EMPTY.clone());
    assert_eq!(frame.get_rotation(), 0);
    refuse_change.store(false, Ordering::Relaxed);
    assert!(take());
    assert_eq!(all(&world, &EntityType::ITEM).len(), 1);

    refuse_change.store(true, Ordering::Relaxed);
    let mut held = ItemStack::new(2, &Item::EMERALD);
    frame.interact(&player, &mut held);
    assert_eq!((held.item_count, frame.get_item().is_empty()), (2, true));
    refuse_change.store(false, Ordering::Relaxed);
    frame.interact(&player, &mut held);
    assert_eq!(
        (held.item_count, frame.get_item().item),
        (1, &Item::EMERALD)
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (ItemFrameChangeAction::Remove, Item::DIAMOND.id),
            (ItemFrameChangeAction::Rotate, Item::DIAMOND.id),
            (ItemFrameChangeAction::Remove, Item::DIAMOND.id),
            (ItemFrameChangeAction::Place, Item::EMERALD.id),
            (ItemFrameChangeAction::Place, Item::EMERALD.id)
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_frame_painting_or_knot_is_not_placed() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let (refuse, refused) = switch();
    listen::<HangingPlaceEvent>(&server, move |event| {
        assert!(event.player.is_some());
        event.cancelled = refused();
    });
    put(&world, CENTER, &Block::STONE);
    let post = CENTER.add(0, 0, 3);
    put(&world, post, &Block::OAK_FENCE);
    let cow = spawn(&world, &EntityType::COW, post.to_centered_f64());
    assert!(cow.get_entity().leash_to(player.clone()));

    for (item, kind, block) in [
        (&Item::ITEM_FRAME, &EntityType::ITEM_FRAME, CENTER),
        (&Item::PAINTING, &EntityType::PAINTING, CENTER.add(0, 1, 0)),
        (&Item::LEAD, &EntityType::LEASH_KNOT, post),
    ] {
        put(&world, CENTER.up(), &Block::STONE);
        let place = |refuse_it| {
            refuse.store(refuse_it, Ordering::Relaxed);
            let mut stack = ItemStack::new(3, item);
            server.item_registry.use_on_block(
                &mut stack,
                &player,
                block,
                BlockDirection::East,
                Vector3::new(1.0, 0.5, 0.5),
                world.get_block(&block),
                &server,
            );
            (all(&world, kind).len(), stack.item_count)
        };
        assert_eq!(place(true), (0, 3), "{}", item.registry_key);
        assert_eq!(place(false).0, 1, "{}", item.registry_key);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_leash_goes_on_and_off_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let cow = spawn(&world, &EntityType::COW, CENTER.to_centered_f64());
    let (refuse_leash, refused) = switch();
    listen::<PlayerLeashEntityEvent>(&server, move |event| event.cancelled = refused());
    let (refuse_unleash, refused) = switch();
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let log = reasons.clone();
    listen::<EntityUnleashEvent>(&server, move |event| {
        event.cancelled = refused();
        log.lock().unwrap().push(event.reason);
    });

    let mut lead = ItemStack::new(2, &Item::LEAD);
    let mut touch = || {
        cow.interact_with_hand(&player, &mut lead, Hand::Right);
        (cow.get_entity().is_leashed(), lead.item_count)
    };
    assert_eq!(touch(), (false, 2));
    refuse_leash.store(false, Ordering::Relaxed);
    assert_eq!(touch(), (true, 1));
    assert_eq!(touch(), (true, 1));
    assert!(all(&world, &EntityType::ITEM).is_empty());
    refuse_unleash.store(false, Ordering::Relaxed);
    assert_eq!(touch(), (false, 1));
    assert_eq!(all(&world, &EntityType::ITEM).len(), 1);
    assert_eq!(*reasons.lock().unwrap(), [UnleashReason::PlayerUnleash; 2]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn shears_buckets_and_name_tags_ask_first() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let (refuse, refused) = switch();
    let answer = refused.clone();
    listen::<PlayerShearEntityEvent>(&server, move |event| {
        event.cancelled = answer();
        assert_eq!(event.drops[0].item, &Item::WHITE_WOOL);
        event.drops = vec![ItemStack::new(1, &Item::DIAMOND)];
    });
    let answer = refused.clone();
    listen::<PlayerBucketEntityEvent>(&server, move |event| {
        event.cancelled = answer();
        assert_eq!(event.entity_bucket.item, &Item::COD_BUCKET);
        event.entity_bucket = ItemStack::new(1, &Item::DIAMOND);
    });
    listen::<PlayerNameEntityEvent>(&server, move |event| {
        event.cancelled = refused();
        event.persistent = false;
    });

    let sheep = spawn(&world, &EntityType::SHEEP, CENTER.to_centered_f64());
    let mut shears = ItemStack::new(1, &Item::SHEARS);
    sheep.interact(&player, &mut shears);
    assert_eq!(shears.get_damage(), 0);
    assert!(all(&world, &EntityType::ITEM).is_empty());

    let cod = spawn(&world, &EntityType::COD, CENTER.to_centered_f64());
    let mut bucket = ItemStack::new(1, &Item::WATER_BUCKET);
    cod.interact_with_hand(&player, &mut bucket, Hand::Right);
    assert_eq!(bucket.item, &Item::WATER_BUCKET);
    assert!(!cod.get_entity().is_removed());

    let mut tag = ItemStack::new(1, &Item::NAME_TAG);
    tag.set_custom_name("Dolly".to_string());
    server
        .item_registry
        .use_on_entity(&mut tag, &player, sheep.clone());
    assert_eq!(tag.item_count, 1);
    assert!(sheep.get_entity().custom_name.load().is_none());

    refuse.store(false, Ordering::Relaxed);
    sheep.interact(&player, &mut shears);
    assert_eq!(shears.get_damage(), 1);
    assert_eq!(all(&world, &EntityType::ITEM).len(), 1);
    cod.interact_with_hand(&player, &mut bucket, Hand::Right);
    assert_eq!(bucket.item, &Item::DIAMOND);
    assert!(cod.get_entity().is_removed());
    server
        .item_registry
        .use_on_entity(&mut tag, &player, sheep.clone());
    assert_eq!(tag.item_count, 0);
    assert!(sheep.get_entity().custom_name.load().is_some());
    let persistent = sheep.get_mob().map(|mob| {
        mob.get_mob_entity()
            .persistence_required
            .load(Ordering::Relaxed)
    });
    assert_eq!(persistent, Some(false));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_armor_stand_is_dressed_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let stand = spawn(&world, &EntityType::ARMOR_STAND, CENTER.to_centered_f64());
    let (refuse, refused) = switch();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    listen::<PlayerArmorStandManipulateEvent>(&server, move |event| {
        event.cancelled = refused();
        log.lock().unwrap().push((
            event.equipment_slot.clone(),
            event.player_item.item,
            event.armor_stand_item.item,
        ));
    });

    let mut pumpkins = ItemStack::new(2, &Item::CARVED_PUMPKIN);
    let mut nothing = ItemStack::EMPTY.clone();
    let click = |stack: &mut ItemStack| {
        stand.interact_at(&player, stack, Hand::Right, Vector3::new(0.0, 1.8, 0.0));
        (stack.item, stack.item_count)
    };
    assert_eq!(click(&mut pumpkins), (&Item::CARVED_PUMPKIN, 2));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(click(&mut pumpkins), (&Item::CARVED_PUMPKIN, 1));
    refuse.store(true, Ordering::Relaxed);
    assert_eq!(click(&mut nothing).1, 0);
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(click(&mut nothing), (&Item::CARVED_PUMPKIN, 1));
    let head = |player_item, stand_item| (EquipmentSlot::HEAD, player_item, stand_item);
    assert!(
        *seen.lock().unwrap()
            == [
                head(&Item::CARVED_PUMPKIN, &Item::AIR),
                head(&Item::CARVED_PUMPKIN, &Item::AIR),
                head(&Item::AIR, &Item::CARVED_PUMPKIN),
                head(&Item::AIR, &Item::CARVED_PUMPKIN),
            ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn things_without_health_take_damage_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let arrow = spawn(&world, &EntityType::ARROW, CENTER.to_centered_f64());
    let by = (arrow.get_entity().entity_id, player.entity_id());
    let (refuse_damage, refused) = switch();
    listen::<EntityDamageEvent>(&server, move |event| {
        let id = |entity: &Option<Arc<dyn EntityBase>>| {
            entity.as_ref().map(|entity| entity.get_entity().entity_id)
        };
        let damager = event.direct_entity.as_ref().map(|by| by.get_entity());
        // What the explosion of the crystal hits.
        if damager.is_some_and(|by| by.entity_type == &EntityType::END_CRYSTAL) {
            return;
        }
        assert_eq!(id(&event.direct_entity), Some(by.0));
        assert_eq!(id(&event.causing_entity), Some(by.1));
        event.cancelled = refused();
    });
    let (refuse_vehicle, refused) = switch();
    listen::<VehicleDamageEvent>(&server, move |event| {
        assert_eq!(event.attacker_id, Some(by.0));
        event.cancelled = refused();
    });
    let (refuse_destroy, refused) = switch();
    let damage_refused = refuse_vehicle.clone();
    listen::<VehicleDestroyEvent>(&server, move |event| {
        assert!(!damage_refused.load(Ordering::Relaxed));
        event.cancelled = refused();
    });

    for (kind, answers) in [
        (&EntityType::END_CRYSTAL, vec![&refuse_damage]),
        (&EntityType::SHULKER_BULLET, vec![&refuse_damage]),
        (&EntityType::ARMOR_STAND, vec![&refuse_damage]),
        (
            &EntityType::OAK_BOAT,
            vec![&refuse_vehicle, &refuse_destroy],
        ),
        (
            &EntityType::MINECART,
            vec![&refuse_vehicle, &refuse_destroy],
        ),
    ] {
        for answer in [&refuse_damage, &refuse_vehicle, &refuse_destroy] {
            answer.store(true, Ordering::Relaxed);
        }
        let target = spawn(&world, kind, CENTER.add(0, 3, 0).to_centered_f64());
        for answer in answers {
            for _ in 0..12 {
                hit(target.as_ref(), arrow.as_ref(), player.as_ref());
            }
            assert!(!target.get_entity().is_removed(), "{}", kind.resource_name);
            answer.store(false, Ordering::Relaxed);
        }
        for _ in 0..12 {
            hit(target.as_ref(), arrow.as_ref(), player.as_ref());
        }
        assert!(target.get_entity().is_removed(), "{}", kind.resource_name);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_entity_is_not_placed_and_costs_nothing() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    player
        .get_entity()
        .set_pos(CENTER.add(4, 0, 0).to_centered_f64());
    let (refuse, refused) = switch();
    listen::<EntityPlaceEvent>(&server, move |event| {
        assert!(event.player.is_some() && event.entity.is_some());
        event.cancelled = refused();
    });
    let created = Arc::new(Mutex::new(Vec::new()));
    let log = created.clone();
    listen::<VehicleCreateEvent>(&server, move |event| {
        let vehicle = event.vehicle.as_ref().unwrap().get_entity().entity_type;
        log.lock().unwrap().push(vehicle.resource_name);
    });
    for (item, kind, block) in [
        (&Item::ARMOR_STAND, &EntityType::ARMOR_STAND, &Block::STONE),
        (&Item::MINECART, &EntityType::MINECART, &Block::RAIL),
        (
            &Item::END_CRYSTAL,
            &EntityType::END_CRYSTAL,
            &Block::OBSIDIAN,
        ),
    ] {
        put(&world, CENTER, block);
        for refuse_it in [true, false] {
            refuse.store(refuse_it, Ordering::Relaxed);
            let mut stack = ItemStack::new(3, item);
            server.item_registry.use_on_block(
                &mut stack,
                &player,
                CENTER,
                BlockDirection::Up,
                Vector3::new(0.5, 1.0, 0.5),
                block,
                &server,
            );
            let placed = u8::from(!refuse_it);
            assert_eq!(
                (all(&world, kind).len(), stack.item_count),
                (usize::from(placed), 3 - placed),
                "{}",
                item.registry_key
            );
        }
        for entity in all(&world, kind) {
            entity.get_entity().remove();
        }
    }
    assert_eq!(*created.lock().unwrap(), ["minecart"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_stays_on_a_vehicle_that_is_gone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let (refuse_enter, refused) = switch();
    listen::<VehicleEnterEvent>(&server, move |event| event.cancelled = refused());
    listen::<VehicleExitEvent>(&server, |event| event.cancelled = true);
    let boat = spawn(&world, &EntityType::OAK_BOAT, CENTER.to_centered_f64());
    let cow = spawn(&world, &EntityType::COW, CENTER.to_centered_f64());
    let rides = || cow.get_entity().get_vehicle().is_some();
    boat.get_entity().add_passenger(boat.clone(), cow.clone());
    assert!(!rides());
    refuse_enter.store(false, Ordering::Relaxed);
    boat.get_entity().add_passenger(boat.clone(), cow.clone());
    boat.get_entity()
        .remove_passenger(cow.get_entity().entity_id);
    assert!(rides());
    boat.get_entity().remove();
    assert!(!rides());
    Ok(())
}

/// What somebody does to the block at [`CENTER`], with the stack in the hand.
type Deed<'a> = Box<dyn Fn(&Block, &mut ItemStack) + 'a>;

#[expect(clippy::too_many_lines, reason = "one table for all the blocks")]
#[tokio::test(flavor = "multi_thread")]
async fn entities_and_players_change_blocks_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    player.hunger_manager.level.store(5);
    let (refuse, refused) = switch();
    listen::<EntityChangeBlockEvent>(&server, move |event| {
        assert_eq!(event.block_pos, CENTER);
        assert!(event.entity.is_some());
        event.cancelled = refused();
    });

    let registry = &world.block_registry;
    let face = BlockDirection::Up;
    let cursor_pos = Vector3::new(0.5, 1.0, 0.5);
    let state = || world.get_block_state(&CENTER);
    let touched_by = |kind: &'static EntityType| -> Deed<'_> {
        let entity = spawn(&world, kind, CENTER.add(0, 5, 0).to_centered_f64());
        let (registry, world, server) = (registry, &world, &server);
        Box::new(move |block, _| {
            entity.get_entity().fire_ticks.store(200, Ordering::Relaxed);
            registry.on_entity_collision(
                block,
                world,
                entity.as_ref(),
                &CENTER,
                world.get_block_state(&CENTER),
                server,
            );
        })
    };
    let shot_with = |kind: &'static EntityType| -> Deed<'_> {
        let shot = spawn(&world, kind, CENTER.add(0, 5, 0).to_centered_f64());
        shot.get_entity().fire_ticks.store(200, Ordering::Relaxed);
        shot.get_entity().set_velocity(Vector3::new(0.0, -2.0, 0.0));
        let (registry, world, server) = (registry, &world, &server);
        Box::new(move |block, _| {
            registry.on_projectile_hit(
                block,
                world,
                shot.as_ref(),
                &CENTER,
                world.get_block_state(&CENTER),
                &CENTER.to_centered_f64(),
                server,
            );
        })
    };
    let hit = BlockHitResult {
        face: &face,
        cursor_pos: &cursor_pos,
    };
    let used = || -> Deed<'_> {
        Box::new(|block, _| {
            registry.on_use(block, &player, &CENTER, &hit, &server, &world);
        })
    };
    let used_with = || -> Deed<'_> {
        Box::new(|block, stack| {
            let hand = &EquipmentSlot::MAIN_HAND;
            registry.use_with_item(block, &player, &CENTER, &hit, stack, hand, &server, &world);
        })
    };
    let item_used = || -> Deed<'_> {
        Box::new(|block, stack| {
            server
                .item_registry
                .use_on_block(stack, &player, CENTER, face, cursor_pos, block, &server);
        })
    };
    let water = potion(&Item::POTION, &Potion::WATER);
    let one = |item| ItemStack::new(1, item);
    let nothing = || ItemStack::EMPTY.clone();
    let cases = [
        (
            &Block::LILY_PAD,
            touched_by(&EntityType::OAK_BOAT),
            nothing(),
        ),
        (&Block::POWDER_SNOW, touched_by(&EntityType::COW), nothing()),
        (&Block::WHEAT, touched_by(&EntityType::RAVAGER), nothing()),
        (
            &Block::PITCHER_CROP,
            touched_by(&EntityType::RAVAGER),
            nothing(),
        ),
        (
            &Block::CHORUS_FLOWER,
            shot_with(&EntityType::ARROW),
            nothing(),
        ),
        (
            &Block::DECORATED_POT,
            shot_with(&EntityType::ARROW),
            nothing(),
        ),
        (
            &Block::POINTED_DRIPSTONE,
            shot_with(&EntityType::TRIDENT),
            nothing(),
        ),
        (&Block::TNT, shot_with(&EntityType::ARROW), nothing()),
        (&Block::CAKE, used(), nothing()),
        (&Block::OXIDIZED_COPPER_GOLEM_STATUE, used(), nothing()),
        (&Block::CAKE, used_with(), one(&Item::CANDLE)),
        (&Block::COMPOSTER, used_with(), one(&Item::APPLE)),
        (
            &Block::COPPER_GOLEM_STATUE,
            used_with(),
            one(&Item::IRON_AXE),
        ),
        (&Block::COPPER_BLOCK, item_used(), one(&Item::HONEYCOMB)),
        (&Block::END_PORTAL_FRAME, item_used(), one(&Item::ENDER_EYE)),
        (&Block::DIRT, item_used(), water),
        (&Block::DIRT, item_used(), one(&Item::IRON_HOE)),
        (&Block::OAK_LOG, item_used(), one(&Item::IRON_AXE)),
        (&Block::GRASS_BLOCK, item_used(), one(&Item::IRON_SHOVEL)),
    ];
    for (block, deed, held) in cases {
        put(&world, CENTER.down(), &Block::STONE);
        put(&world, CENTER, block);
        let before = state();
        let mut stack = held.clone();
        refuse.store(true, Ordering::Relaxed);
        deed(block, &mut stack);
        assert_eq!(state().id, before.id, "{}", block.name);
        assert!(stack.are_equal(&held), "{}", block.name);
        assert!(all(&world, &EntityType::ITEM).is_empty(), "{}", block.name);
        assert_eq!(player.hunger_manager.level.load(), 5);
        refuse.store(false, Ordering::Relaxed);
        deed(block, &mut stack);
        assert_ne!(state().id, before.id, "{}", block.name);
        for item in all(&world, &EntityType::ITEM) {
            item.get_entity().remove();
        }
        player.hunger_manager.level.store(5);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn what_floats_is_placed_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    world.add_player(&player)?;
    let (refuse, refused) = switch();
    listen::<BlockPlaceEvent>(&server, move |event| event.cancelled = refused());
    let above = CENTER.add(2, 1, 0);
    player.get_entity().set_pos(above.to_centered_f64());
    put(&world, CENTER.add(2, -1, 0), &Block::STONE);
    put(&world, above.down(), &Block::WATER);
    let inventory = player.inventory();
    inventory.set_stack_in_hand(Hand::Right, ItemStack::new(2, &Item::LILY_PAD));
    for refuse_it in [true, false] {
        refuse.store(refuse_it, Ordering::Relaxed);
        PlaceOnWaterBlockItem.normal_use_with_hand(
            &Item::LILY_PAD,
            &player,
            0.0,
            90.0,
            Hand::Right,
        );
        assert_eq!(world.get_block(&above) == &Block::LILY_PAD, !refuse_it);
        let left = inventory.get_stack_in_hand(Hand::Right).item_count;
        assert_eq!(left, 2 - u8::from(!refuse_it));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_can_let_a_mob_change_blocks_that_the_game_rule_protects() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let sheep = spawn(&world, &EntityType::SHEEP, CENTER.up().to_centered_f64());
    let dirt = Block::DIRT.default_state.id;
    let entity = sheep.get_entity();
    put(&world, CENTER, &Block::GRASS_BLOCK);
    assert!(!world.entity_may_change_block_unless(entity, &CENTER, dirt, true));
    listen::<EntityChangeBlockEvent>(&server, |event| {
        assert!(event.cancelled);
        event.cancelled = false;
    });
    assert!(world.entity_may_change_block_unless(entity, &CENTER, dirt, true));
    Ok(())
}

fn potion(item: &'static Item, potion: &Potion) -> ItemStack {
    let mut bottle = ItemStack::new(1, item);
    bottle.set_data_component(PotionContentsImpl {
        potion_id: Some(i32::from(potion.id)),
        custom_color: None,
        custom_effects: Vec::new(),
        custom_name: None,
    });
    bottle
}

fn bare(world: &Arc<World>, kind: &'static EntityType, position: Vector3<f64>) -> Entity {
    Entity::new(world.clone(), position, kind)
}

fn top_hit() -> ProjectileHit {
    ProjectileHit::Block {
        pos: CENTER,
        face: BlockDirection::Up,
        hit_pos: CENTER.up().to_f64(),
        normal: Vector3::new(0.0, 1.0, 0.0),
        world_border: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn projectiles_hit_only_with_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let (refuse, refused) = switch();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    listen::<ProjectileHitEvent>(&server, move |event| {
        event.cancelled = refused();
        let entity = event.hit_entity.as_ref();
        log.lock().unwrap().push((
            entity.map(|entity| entity.get_entity().entity_id),
            event.hit_block,
        ));
    });

    let above = CENTER.up().to_centered_f64();
    for kind in [
        &EntityType::ARROW,
        &EntityType::TRIDENT,
        &EntityType::SMALL_FIREBALL,
        &EntityType::SHULKER_BULLET,
    ] {
        let cow = spawn(&world, &EntityType::COW, above);
        let health = || cow.get_living_entity().map(|living| living.health.load());
        let full = health();
        let shot = spawn(&world, kind, above);
        shot.get_entity().set_velocity(Vector3::new(0.0, -2.0, 0.0));
        let fly = || {
            let hit = ProjectileHit::Entity {
                entity: cow.clone(),
                hit_pos: above,
                normal: Vector3::new(0.0, 1.0, 0.0),
            };
            hit_target_or_deflect_self(shot.as_ref(), hit, &server)
        };
        refuse.store(true, Ordering::Relaxed);
        assert_eq!(fly(), HitOutcome::Ignored);
        assert_eq!(health(), full, "{}", kind.resource_name);
        assert!(!shot.get_entity().is_removed());
        refuse.store(false, Ordering::Relaxed);
        assert_eq!(fly(), HitOutcome::Hit);
        assert!(health() < full, "{}", kind.resource_name);
        let hit = (Some(cow.get_entity().entity_id), None);
        assert_eq!(std::mem::take(&mut *seen.lock().unwrap()), [hit, hit]);
        cow.get_entity().remove();
        shot.get_entity().remove();
    }

    put(&world, CENTER, &Block::CHORUS_FLOWER);
    for refuses in [true, false] {
        let shot = spawn(&world, &EntityType::SNOWBALL, above);
        refuse.store(refuses, Ordering::Relaxed);
        // The projectile ends either way, only the block doesn't notice it.
        assert_eq!(
            hit_target_or_deflect_self(shot.as_ref(), top_hit(), &server),
            HitOutcome::Hit
        );
        assert_eq!(world.get_block_state(&CENTER).is_air(), !refuses);
    }
    let hit = (None, Some((CENTER, BlockDirection::Up)));
    assert_eq!(*seen.lock().unwrap(), [hit, hit]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_shot_costs_an_arrow_but_no_durability() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let (refuse, refused) = switch();
    listen::<EntityShootBowEvent>(&server, move |event| {
        assert!(event.projectile.is_some() && event.hand == Hand::Right);
        assert_eq!(event.ammunition.item, &Item::ARROW);
        event.cancelled = refused();
    });
    let inventory = player.inventory();
    let shots = || {
        let arrows = all(&world, &EntityType::ARROW);
        for arrow in &arrows {
            arrow.get_entity().remove();
        }
        arrows.len()
    };

    inventory.set_slot(9, ItemStack::new(5, &Item::ARROW));
    inventory.set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::BOW));
    let shoot = || {
        let bow = inventory.get_stack_in_hand(Hand::Right);
        let living = &player.living_entity;
        living.set_active_hand(Hand::Right, bow.clone(), BowItem::USE_DURATION);
        let drawn = BowItem::USE_DURATION - 20;
        living.item_use_time.store(drawn, Ordering::Relaxed);
        BowItem::release_bow(&player, &bow);
        let damage = inventory.get_stack_in_hand(Hand::Right).get_damage();
        (shots(), inventory.get_slot(9).item_count, damage)
    };
    assert_eq!(shoot(), (0, 4, 0));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(shoot(), (1, 3, 1));

    let shoot = || {
        let mut crossbow = ItemStack::new(1, &Item::CROSSBOW);
        assert!(CrossbowItem::load_mob_default_projectiles(&mut crossbow));
        inventory.set_stack_in_hand(Hand::Right, crossbow);
        CrossbowItem.normal_use_with_hand(&Item::CROSSBOW, &player, 0.0, 0.0, Hand::Right);
        let crossbow = inventory.get_stack_in_hand(Hand::Right);
        let charged = CrossbowItem::is_charged(&crossbow);
        (shots(), charged, crossbow.get_damage())
    };
    refuse.store(true, Ordering::Relaxed);
    assert_eq!(shoot(), (0, false, 0));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(shoot(), (1, false, 1));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugins_choose_whom_a_potion_works_on() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let at = CENTER.up().to_f64();
    let spared = spawn(&world, &EntityType::COW, at);
    let weakened = spawn(&world, &EntityType::COW, at);
    let poison = |entity: &Arc<dyn EntityBase>| {
        let living = entity.get_living_entity()?;
        let effect = living.get_effect(&StatusEffect::POISON);
        living.remove_effect(&StatusEffect::POISON, EffectCause::Plugin);
        effect.map(|effect| effect.duration)
    };
    let (refuse, refused) = switch();
    let second = weakened.get_entity().entity_id;
    listen::<PotionSplashEvent>(&server, move |event| {
        event.cancelled = refused();
        for (id, intensity) in event.affected_entities.iter().zip(&mut event.intensities) {
            assert!(*intensity > 0.9);
            *intensity = if *id == second { 0.5 } else { 0.0 };
        }
    });
    let throw = || {
        let bottle = SplashPotionEntity::new(bare(&world, &EntityType::SPLASH_POTION, at));
        *bottle.item_stack.write().unwrap() = potion(&Item::SPLASH_POTION, &Potion::POISON);
        bottle.on_hit(top_hit());
        (poison(&spared), poison(&weakened))
    };
    assert_eq!(throw(), (None, None));
    refuse.store(false, Ordering::Relaxed);
    // Poison lasts 900 ticks.
    assert_eq!(throw(), (None, Some(450)));

    let (refuse, refused) = switch();
    listen::<LingeringPotionSplashEvent>(&server, move |event| {
        assert!(event.cloud.is_some());
        event.cancelled = refused();
    });
    let clouds = || {
        let bottle = LingeringPotionEntity::new_shot(
            bare(&world, &EntityType::LINGERING_POTION, at),
            player.get_entity(),
        );
        *bottle.item_stack.write().unwrap() = potion(&Item::LINGERING_POTION, &Potion::POISON);
        bottle.on_hit(top_hit());
        all(&world, &EntityType::AREA_EFFECT_CLOUD)
    };
    assert!(clouds().is_empty());
    refuse.store(false, Ordering::Relaxed);
    let clouds = clouds();
    let cloud = clouds[0]
        .cast_any()
        .downcast_ref::<AreaEffectCloudEntity>()
        .ok_or("no cloud")?;
    let owner = cloud.owner.get(&world).ok_or("nobody threw the cloud")?;
    assert_eq!(owner.get_entity().entity_id, player.entity_id());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn fire_and_pushes_need_the_leave_of_the_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let (refuse, refused) = switch();
    let answer = refused.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (by_block, by_entity) = (seen.clone(), seen.clone());
    listen::<EntityCombustByBlockEvent>(&server, move |event| {
        event.cancelled = refused();
        by_block.lock().unwrap().push((None, event.duration));
    });
    let refused = answer.clone();
    listen::<EntityCombustByEntityEvent>(&server, move |event| {
        event.cancelled = refused();
        by_entity
            .lock()
            .unwrap()
            .push((Some(event.combuster_id), event.duration));
        event.duration = 1.0;
    });
    listen::<EntityKnockbackByEntityEvent>(&server, move |event| event.cancelled = answer());

    let cow = spawn(&world, &EntityType::COW, CENTER.to_f64());
    let ravager = spawn(&world, &EntityType::RAVAGER, CENTER.to_f64());
    let entity = cow.get_entity();
    let burn = |set_on_fire: &dyn Fn()| {
        entity.fire_ticks.store(0, Ordering::Relaxed);
        set_on_fire();
        entity.fire_ticks.load(Ordering::Relaxed)
    };
    let in_lava = || cow.lava_ignite(CENTER);
    let attacked = || {
        cow.set_on_fire_by(8.0, Combuster::Entity(ravager.get_entity()));
    };
    let push = || {
        entity.velocity.store(Vector3::default());
        cow.push_by_entity(Vector3::new(0.0, 1.0, 0.0), ravager.get_entity());
        entity.velocity.load().y
    };
    assert_eq!((burn(&in_lava), burn(&attacked), push()), (0, 0, 0.0));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!((burn(&in_lava), burn(&attacked), push()), (300, 20, 1.0));
    let (lava, attack) = ((None, 15.0), (Some(ravager.get_entity().entity_id), 8.0));
    assert_eq!(*seen.lock().unwrap(), [lava, attack, lava, attack]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_transformation_leaves_the_mob_as_it_was() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let (refuse, refused) = switch();
    let (zap, villager_zap, transform) = (refused.clone(), refused.clone(), refused);
    listen::<PigZapEvent>(&server, move |event| event.cancelled = zap());
    listen::<EntityZapEvent>(&server, move |event| event.cancelled = villager_zap());
    listen::<EntityTransformEvent>(&server, move |event| {
        event.cancelled = transform() && event.transform_reason != "LIGHTNING";
    });

    let at = CENTER.to_f64();
    let bolt = LightningBoltEntity::new(bare(&world, &EntityType::LIGHTNING_BOLT, at));
    let pig = spawn(&world, &EntityType::PIG, at);
    let villager = spawn(&world, &EntityType::VILLAGER, at);
    let zombie = spawn(&world, &EntityType::ZOMBIE, at);
    let zombie_mob = zombie.get_mob().ok_or("no mob")?;
    let sword = ItemStack::new(1, &Item::IRON_SWORD);
    zombie_mob
        .get_mob_entity()
        .set_item_slot(&EquipmentSlot::MAIN_HAND, sword);
    let act = || {
        pig.on_lightning_strike(pig.as_ref(), &bolt);
        villager.on_lightning_strike(villager.as_ref(), &bolt);
        convert_to(
            zombie_mob,
            &EntityType::DROWNED,
            ConversionParams::single(true, true, CreatureSpawnReason::Drowned),
            |into| {
                zombie
                    .get_entity()
                    .may_transform(std::slice::from_ref(into), "DROWNED")
            },
            |_| {},
        );
        [&pig, &villager, &zombie].map(|mob| mob.get_entity().is_removed())
    };
    let holds_sword = |mob: &Arc<dyn EntityBase>| {
        mob.get_living_entity()
            .is_some_and(|living| living.held_item(mob.as_ref()).item == &Item::IRON_SWORD)
    };
    assert_eq!(act(), [false; 3]);
    assert!(holds_sword(&zombie));
    assert_eq!(
        pig.get_entity().fire_ticks.load(Ordering::Relaxed).max(0),
        0
    );
    let new = [
        &EntityType::ZOMBIFIED_PIGLIN,
        &EntityType::WITCH,
        &EntityType::DROWNED,
    ];
    assert!(new.iter().all(|kind| all(&world, kind).is_empty()));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(act(), [true; 3]);
    assert!(new.iter().all(|kind| all(&world, kind).len() == 1));
    assert!(holds_sword(&all(&world, &EntityType::DROWNED)[0]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_pearl_neither_moves_nor_hurts() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let (refuse, refused) = switch();
    listen::<PlayerTeleportEvent>(&server, move |event| {
        assert_eq!(event.cause, TeleportCause::EnderPearl);
        event.cancelled = refused();
    });
    let start = player.position();
    let land = || {
        let pearl = EnderPearlEntity::new_shot(
            bare(&world, &EntityType::ENDER_PEARL, start),
            player.get_entity(),
        );
        pearl.get_entity().set_pos(start.add_raw(4.0, 0.0, 0.0));
        pearl.get_entity().update_last_pos();
        pearl
            .get_entity()
            .portal_cooldown
            .store(5, Ordering::Relaxed);
        pearl.on_hit(top_hit());
        (
            player.position().x - start.x,
            player.living_entity.health.load(),
            player.get_entity().portal_cooldown.load(Ordering::Relaxed) > 0,
        )
    };
    assert_eq!(land(), (0.0, 20.0, false));
    refuse.store(false, Ordering::Relaxed);
    assert_eq!(land(), (4.0, 15.0, true));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_portal_keeps_the_player() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let player = player(&server, &world)?;
    let exit = CENTER.add(6, 0, 0);
    let gateway = Arc::new(EndGatewayBlockEntity::new(CENTER));
    gateway.set_exit_position(exit, true);
    world.add_block_entity(gateway);
    let (refuse, refused) = switch();
    let nether = world.clone();
    listen::<PlayerPortalEvent>(&server, move |event| {
        assert_eq!(event.cause, TeleportCause::EndGateway);
        assert!(
            event
                .to_world
                .as_ref()
                .is_some_and(|to| Arc::ptr_eq(to, &nether))
        );
        event.cancelled = refused();
    });
    let start = player.position();
    let entity = player.get_entity();
    for (refuses, target) in [(true, start), (false, exit.to_f64())] {
        refuse.store(refuses, Ordering::Relaxed);
        entity.portal_cooldown.store(0, Ordering::Relaxed);
        assert!(entity.try_use_portal(
            player.as_ref(),
            world.clone(),
            CENTER,
            PortalType::EndGateway
        ));
        entity.base_tick(player.as_ref());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let root = &world.regions.root;
            while !root.take(|mail| !mail.portal_teleports.is_empty()) {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        world.drain_pending_portal_teleports(&world.regions.root);
        assert_eq!(player.position(), target);
    }
    Ok(())
}
