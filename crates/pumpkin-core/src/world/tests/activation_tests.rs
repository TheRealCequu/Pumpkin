use std::sync::{Arc, atomic::Ordering::Relaxed};

use pumpkin_data::{Block, dimension::Dimension, effect::StatusEffect, entity::EntityType};
use pumpkin_util::{
    Difficulty,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
use uuid::Uuid;

use crate::{
    entity::{
        EntityBase,
        ai::{brain::memory::types, test_support},
        r#type::from_type,
    },
    plugin::api::events::entity::entity_potion_effect::EffectCause,
    world::{
        World,
        activation::{ActivationRange, Turn},
    },
};

type Change = fn(&dyn EntityBase);
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn mob(world: &Arc<World>, entity_type: &'static EntityType, x: f64) -> Arc<dyn EntityBase> {
    let entity = from_type(
        entity_type,
        Vector3::new(x, 65.0, 0.5),
        world,
        Uuid::new_v4(),
    );
    entity.get_entity().on_ground.store(true, Relaxed);
    entity
}

/// What the entity does outside of its regular turns and after its first seconds.
fn turn(range: &ActivationRange<'_>, entity: &dyn EntityBase) -> Turn {
    // At most one of these is within a regular turn, and at most one looks around.
    let turns = [1000, 1107, 1214].map(|age| {
        entity.get_entity().tick_count.store(age, Relaxed);
        range.turn(entity)
    });
    turns
        .into_iter()
        .find(|turn| *turn != Turn::Tick)
        .unwrap_or(Turn::Tick)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_entities_that_are_far_and_have_nothing_to_do_rest() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Farmer")?;
    let config = &server.advanced_config.performance.entities.activation_range;
    let players = [player.clone()];
    let range_from = |pos| {
        player.get_entity().pos.store(pos);
        ActivationRange::new(config, players.iter(), Difficulty::Normal)
    };
    let range = range_from(Vector3::new(0.5, 65.0, 0.5));

    for (entity_type, near, far) in [
        (&EntityType::ZOMBIE, 35.0, 37.0),
        (&EntityType::ENDERMAN, 60.0, 66.0),
        (&EntityType::VILLAGER, 32.0, 34.0),
        (&EntityType::BAT, 32.0, 34.0),
        (&EntityType::PILLAGER, 64.0, 66.0),
        (&EntityType::ARMOR_STAND, 16.0, 18.0),
    ] {
        let name = entity_type.resource_name;
        assert_eq!(
            turn(&range, &*mob(&world, entity_type, near)),
            Turn::Tick,
            "{name}"
        );
        assert_eq!(
            turn(&range, &*mob(&world, entity_type, far)),
            Turn::Rest,
            "{name}"
        );
    }
    let slime = mob(&world, &EntityType::SLIME, 100.0);
    assert_eq!(turn(&range, &*slime), Turn::Tick);
    let item = mob(&world, &EntityType::ITEM, 100.0);
    assert_eq!(turn(&range, &*item), Turn::Tick);
    let zombie = mob(&world, &EntityType::ZOMBIE, 140.0);
    assert_eq!(turn(&range, &*zombie), Turn::Despawn);

    // Somebody waits high above the farm.
    let above = range_from(Vector3::new(90.5, 300.0, 0.5));
    let cow = mob(&world, &EntityType::COW, 100.0);
    assert_eq!(turn(&above, &*cow), Turn::Tick);

    let range = range_from(Vector3::new(0.5, 65.0, 0.5));
    let changes: [(&str, Change); 6] = [
        ("moves", |cow| {
            cow.get_entity().velocity.store(Vector3::new(0.1, 0.0, 0.0));
        }),
        ("falls", |cow| {
            cow.get_entity().on_ground.store(false, Relaxed);
        }),
        ("burns", |cow| {
            cow.get_entity().fire_ticks.store(20, Relaxed);
        }),
        ("is a baby", |cow| cow.get_entity().age.store(-100, Relaxed)),
        ("is in love", |cow| {
            let mob = cow.get_mob().unwrap();
            mob.get_mob_entity().set_love_ticks(100, None);
        }),
        ("has an effect", |cow| {
            cow.get_living_entity().unwrap().add_effect(
                pumpkin_data::potion::Effect {
                    effect_type: &StatusEffect::POISON,
                    duration: 100,
                    amplifier: 0,
                    ambient: false,
                    show_particles: false,
                    show_icon: false,
                    blend: false,
                },
                EffectCause::Command,
            );
        }),
    ];
    for (change, apply) in changes {
        let cow = mob(&world, &EntityType::COW, 100.0);
        assert_eq!(turn(&range, &*cow), Turn::Rest);
        apply(&*cow);
        assert_eq!(turn(&range, &*cow), Turn::Tick, "a cow that {change}");
    }

    // A target stays awake because of the mob that wants it.
    let cow = mob(&world, &EntityType::COW, 100.0);
    let hunter = mob(&world, &EntityType::ZOMBIE, 0.0);
    hunter
        .get_mob()
        .unwrap()
        .get_mob_entity()
        .set_target(Some(cow.clone()));
    cow.get_entity().tick_count.store(1000, Relaxed);
    for age in 0..20 {
        hunter.get_entity().tick_count.store(age, Relaxed);
        range.turn(&*hunter);
    }
    assert!(cow.get_entity().is_awake());
    Ok(())
}

/// Two floors in a chunk that ticks without players.
fn platforms(world: &Arc<World>) {
    let chunk = Vector2::new(0, 0);
    let chunk_data = ChunkData::empty_sync(0, 0);
    world.level.loaded_chunks.insert(chunk, chunk_data);
    world.forced_chunks.lock().unwrap().insert(chunk);
    let stone = Block::STONE.default_state.id;
    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        for y in [55, 64] {
            world.set_block_state(&BlockPos::new(x, y, z), stone, BlockFlags::empty());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resting_villager_remembers_its_golem_and_notices_fire() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    platforms(&world);
    // Nobody walks over the edge.
    let glass = Block::GLASS.default_state.id;
    for i in 0..16 {
        for (x, z) in [(i, 0), (i, 15), (0, i), (15, i)] {
            for y in [65, 66] {
                world.set_block_state(&BlockPos::new(x, y, z), glass, BlockFlags::empty());
            }
        }
    }
    let spawn = |entity_type, x| {
        let entity = mob(&world, entity_type, x);
        entity.get_entity().set_pos(Vector3::new(x, 65.0, 8.5));
        assert!(world.spawn_entity(entity.clone()));
        entity
    };
    let villager = spawn(&EntityType::VILLAGER, 5.5);
    let golem = spawn(&EntityType::IRON_GOLEM, 10.5);
    golem.get_mob().unwrap().get_mob_entity().set_no_ai(true);
    let remembers = || {
        let mob = villager.get_mob().unwrap().get_mob_entity();
        mob.brain_has_memory_value(types::GOLEM_DETECTED_RECENTLY.id())
    };
    let mut rested = 0;
    for age in 0..3000 {
        world.tick(&server);
        rested += world.regions.root.resting_entities.load(Relaxed);
        // It can fall asleep before it has seen the golem.
        assert!(age < 800 || remembers(), "forgotten after {age} ticks");
    }
    assert!(rested > 1000, "{rested}");

    let feet = villager.get_entity().block_pos.load();
    let fire = Block::FIRE.default_state.id;
    world.set_block_state(&feet, fire, BlockFlags::empty());
    for _ in 0..25 {
        world.tick(&server);
    }
    assert!(villager.get_entity().fire_ticks.load(Relaxed) > 0);
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resting_cow_ages_and_falls_when_its_ground_is_gone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    platforms(&world);
    let cow = mob(&world, &EntityType::COW, 8.5);
    let base = cow.get_entity();
    base.set_pos(Vector3::new(8.5, 65.0, 8.5));
    assert!(world.spawn_entity(cow.clone()));
    base.age.store(6000, Relaxed);

    let resting = || world.regions.root.resting_entities.load(Relaxed);
    let mut rested = 0;
    for _ in 0..1000 {
        world.tick(&server);
        rested += resting();
    }
    // It stays awake for 200 ticks, for a turn now and then, and while it walks to its goal.
    assert!((400..800).contains(&rested), "{rested}");
    assert_eq!(base.tick_count.load(Relaxed), 1000);
    assert_eq!(base.age.load(Relaxed), 5000);

    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        world.set_block_state(
            &BlockPos::new(x, 64, z),
            Block::AIR.default_state.id,
            BlockFlags::empty(),
        );
    }
    // It looks once a second and falls 9 blocks.
    for _ in 0..3 * 20 {
        world.tick(&server);
    }
    assert!(base.pos.load().y < 57.0, "{:?}", base.pos.load());
    server.shutdown().await;
    Ok(())
}
