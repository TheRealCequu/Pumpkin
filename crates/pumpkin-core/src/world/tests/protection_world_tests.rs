//! What the world does by itself asks the plugins first, and a refusal leaves no trace.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use pumpkin_data::{
    Block, BlockDirection, BlockStateId,
    block_properties::{
        DispenserLikeProperties, Facing, Property, ScaffoldingLikeProperties,
        TripwireLikeProperties,
    },
    data_component_impl::EquipmentSlot,
    entity::EntityType,
    fluid::Fluid,
    item::Item,
    item_stack::ItemStack,
};
use pumpkin_inventory::Inventory;
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use pumpkin_world::world::BlockFlags;
use uuid::Uuid;

use super::protection_tests::{TestResult, blocks_around, listen, put, test_world};
use crate::{
    block::{
        OnScheduledTickArgs, RandomTickArgs,
        blocks::{piston::piston::PistonProps, sponge::SpongeBlock},
        entities::{BlockEntity, chest::ChestBlockEntity, hopper::HopperBlockEntity},
    },
    entity::{
        EntityBase,
        item::ItemEntity,
        projectile::firework_rocket::FireworkRocketEntity,
        r#type::{from_type, load_entity},
    },
    plugin::api::events::{
        block::{
            block_dispense::BlockDispenseEvent, block_dispense_armor::BlockDispenseArmorEvent,
            block_fade::BlockFadeEvent, block_form::BlockFormEvent,
            block_from_to::BlockFromToEvent, block_grow::BlockGrowEvent,
            block_piston::BlockPistonRetractEvent, block_spread::BlockSpreadEvent,
            sponge_absorb::SpongeAbsorbEvent,
        },
        entity::entity_interact::EntityInteractEvent,
        inventory::inventory_move_item::InventoryMoveItemEvent,
        world::portal_create::{PortalCreateEvent, PortalCreateReason},
    },
    world::{World, portal::end::EndPortal},
};

const AT: BlockPos = BlockPos::new(8, 65, 8);

fn put_state(world: &Arc<World>, position: BlockPos, state: BlockStateId) {
    world.set_block_state(&position, state, BlockFlags::empty());
}

/// `block` with one property, everything else as by default.
fn with(block: &'static Block, property: Property) -> BlockStateId {
    block
        .with_property(block.default_state.id, property)
        .unwrap()
}

/// Takes a container away with everything in it.
fn remove(world: &Arc<World>, position: BlockPos) {
    world.remove_block_entity(&position);
    put_state(world, position, BlockStateId::AIR);
}

fn random_tick(world: &Arc<World>, position: BlockPos) {
    let (block, state_id) = world.get_block_and_state_id(&position);
    if let Some(behaviour) = world.block_registry.get_pumpkin_block(block.id) {
        behaviour.random_tick(RandomTickArgs {
            world,
            block,
            state_id,
            position: &position,
        });
    }
}

fn scheduled_tick(world: &Arc<World>, position: BlockPos) {
    let (block, state_id) = world.get_block_and_state_id(&position);
    if let Some(behaviour) = world.block_registry.get_pumpkin_block(block.id) {
        behaviour.on_scheduled_tick(OnScheduledTickArgs {
            world,
            block,
            state_id,
            position: &position,
        });
    }
}

fn update_from_above(world: &Arc<World>, position: BlockPos) {
    world.replace_with_state_for_neighbor_update(
        &position,
        BlockDirection::Up,
        BlockFlags::NOTIFY_ALL,
    );
}

type Blocks = Vec<(BlockPos, BlockStateId)>;
type Trigger = fn(&Arc<World>, BlockPos);
type Touch<'a> = &'a dyn Fn(&Arc<World>, &dyn EntityBase);

/// The event that asks, what stands there before, and what makes it change.
#[expect(clippy::too_many_lines, reason = "a table")]
fn natural_changes() -> Vec<(&'static str, &'static str, Blocks, Trigger)> {
    let old = |block| (AT, with(block, Property::Age(15)));
    let on = |block: &'static Block| (AT.down(), block.default_state.id);
    let under = |block: &'static Block| (AT.up(), block.default_state.id);
    let plain = |block: &'static Block| (AT, block.default_state.id);
    let mut floating = ScaffoldingLikeProperties::default(&Block::SCAFFOLDING);
    floating.distance = 7;
    floating.bottom = true;
    let next_to = (AT.add(1, 0, 0), Block::JUNGLE_LOG.default_state.id);
    vec![
        (
            "cane",
            "grow",
            vec![on(&Block::SAND), old(&Block::SUGAR_CANE)],
            random_tick,
        ),
        (
            "cactus",
            "grow",
            vec![on(&Block::SAND), old(&Block::CACTUS)],
            random_tick,
        ),
        (
            "cocoa",
            "grow",
            vec![
                next_to,
                (AT, with(&Block::COCOA, Property::Facing(Facing::East))),
            ],
            random_tick,
        ),
        (
            "wart",
            "grow",
            vec![on(&Block::SOUL_SAND), plain(&Block::NETHER_WART)],
            random_tick,
        ),
        (
            "turtle egg",
            "grow",
            vec![on(&Block::SAND), plain(&Block::TURTLE_EGG)],
            random_tick,
        ),
        (
            "sniffer egg",
            "grow",
            vec![plain(&Block::SNIFFER_EGG)],
            scheduled_tick,
        ),
        (
            "dried ghast",
            "grow",
            vec![(AT, with(&Block::DRIED_GHAST, Property::Waterlogged(true)))],
            scheduled_tick,
        ),
        (
            "amethyst",
            "spread",
            vec![plain(&Block::BUDDING_AMETHYST)],
            random_tick,
        ),
        (
            "chorus",
            "spread",
            vec![on(&Block::END_STONE), plain(&Block::CHORUS_FLOWER)],
            random_tick,
        ),
        (
            "dead chorus",
            "grow",
            vec![
                on(&Block::END_STONE),
                (AT, with(&Block::CHORUS_FLOWER, Property::Age(4))),
                (AT.up().up(), Block::STONE.default_state.id),
            ],
            random_tick,
        ),
        (
            "grass",
            "fade",
            vec![plain(&Block::GRASS_BLOCK), under(&Block::STONE)],
            random_tick,
        ),
        (
            "nylium",
            "fade",
            vec![plain(&Block::CRIMSON_NYLIUM), under(&Block::STONE)],
            random_tick,
        ),
        (
            "coral",
            "fade",
            vec![plain(&Block::TUBE_CORAL_BLOCK)],
            scheduled_tick,
        ),
        (
            "path",
            "fade",
            vec![plain(&Block::DIRT_PATH)],
            scheduled_tick,
        ),
        (
            "scaffolding",
            "fade",
            vec![(AT, floating.to_state_id(&Block::SCAFFOLDING))],
            scheduled_tick,
        ),
        (
            "copper",
            "form",
            vec![plain(&Block::COPPER_BLOCK)],
            random_tick,
        ),
        (
            "powder",
            "form",
            vec![plain(&Block::RED_CONCRETE_POWDER), under(&Block::WATER)],
            update_from_above,
        ),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn blocks_change_by_themselves_only_where_the_plugins_allow_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let allowed = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(Mutex::new(Vec::new()));
    macro_rules! answer {
        ($($event:ty => $name:literal),*) => {$(
            let (allow, log) = (allowed.clone(), asked.clone());
            listen::<$event>(&server, move |event| {
                event.cancelled = !allow.load(Ordering::Relaxed);
                log.lock().unwrap().push($name);
            });
        )*};
    }
    answer!(
        BlockGrowEvent => "grow",
        BlockSpreadEvent => "spread",
        BlockFadeEvent => "fade",
        BlockFormEvent => "form"
    );

    let nearby = || {
        BlockPos::iterate(AT.add(-1, -1, -1), AT.add(1, 2, 1))
            .map(|position| (position, world.get_block_state_id(&position)))
            .collect::<Vec<_>>()
    };
    let mut wrong = Vec::new();
    for (name, event, blocks, trigger) in natural_changes() {
        for allow in [false, true] {
            allowed.store(false, Ordering::Relaxed);
            for (position, _) in nearby() {
                put_state(&world, position, BlockStateId::AIR);
            }
            for (position, state) in &blocks {
                put_state(&world, *position, *state);
            }
            allowed.store(allow, Ordering::Relaxed);
            asked.lock().unwrap().clear();
            let mut before = nearby();
            for _ in 0..100_000 {
                if !asked.lock().unwrap().is_empty() {
                    break;
                }
                // What a plant does before it grows, like ageing, is not of interest here.
                before = nearby();
                trigger(&world, AT);
            }
            let first = asked.lock().unwrap().first().copied();
            let mut after = nearby();
            if name == "cane" {
                // Its own age starts again in any case.
                before.retain(|(position, _)| *position != AT);
                after.retain(|(position, _)| *position != AT);
            }
            if first != Some(event) || (after != before) != allow {
                wrong.push((name, allow, first));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn containers_lose_and_double_nothing_at_a_border() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let answer = Arc::new(Mutex::new(None));
    let next = answer.clone();
    listen::<InventoryMoveItemEvent>(&server, move |event| match &*next.lock().unwrap() {
        Some(item) => event.item = ItemStack::clone(item),
        None => event.cancelled = true,
    });

    let count = |inventory: &dyn Inventory| {
        let of = |item| {
            (0..inventory.size())
                .map(|slot| inventory.get_stack(slot))
                .filter(|stack| stack.item == item)
                .map(|stack| stack.item_count)
                .sum::<u8>()
        };
        (of(&Item::DIAMOND), of(&Item::DIRT))
    };
    let below = AT.down();
    let down = with(&Block::DROPPER, Property::Facing(Facing::Down));
    // Who moves the item, and where it is before and after.
    let push: Trigger = |world, _| tick_hopper(world, AT);
    let pull: Trigger = |world, _| tick_hopper(world, AT.down());
    for (name, upper, lower, act) in [
        ("push", Block::HOPPER.default_state.id, &Block::CHEST, push),
        ("pull", Block::CHEST.default_state.id, &Block::HOPPER, pull),
        ("drop", down, &Block::CHEST, scheduled_tick as Trigger),
    ] {
        for (reply, expected) in [
            (None, [(3, 0), (0, 0)]),
            (Some(ItemStack::new(1, &Item::DIAMOND)), [(2, 0), (1, 0)]),
            (Some(ItemStack::new(1, &Item::DIRT)), [(2, 0), (0, 1)]),
        ] {
            for position in [AT, below] {
                remove(&world, position);
            }
            // An empty hopper below has nothing under it to push into.
            put(&world, below, lower);
            put_state(&world, AT, upper);
            for (position, block) in [(AT, upper.to_block()), (below, lower)] {
                if block == &Block::CHEST {
                    world.add_block_entity(Arc::new(ChestBlockEntity::new(position)));
                } else if block == &Block::HOPPER {
                    world.add_block_entity(Arc::new(HopperBlockEntity::new(position)));
                }
            }
            let [from, to] = [AT, below].map(|position| {
                world
                    .get_block_entity(&position)
                    .and_then(BlockEntity::get_inventory)
                    .unwrap()
            });
            from.set_stack(0, ItemStack::new(3, &Item::DIAMOND));
            *answer.lock().unwrap() = reply.clone();
            act(&world, AT);
            let now = [count(from.as_ref()), count(to.as_ref())];
            assert_eq!(now, expected, "{name} {}", reply.is_some());
        }
    }
    Ok(())
}

fn tick_hopper(world: &Arc<World>, position: BlockPos) {
    if let Some(hopper) = world.get_block_entity(&position) {
        hopper.tick(world);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mob_that_may_not_use_a_block_triggers_nothing() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let allowed = Arc::new(AtomicBool::new(false));
    let answer = allowed.clone();
    listen::<EntityInteractEvent>(&server, move |event| {
        event.cancelled = !answer.load(Ordering::Relaxed);
    });
    let cow = from_type(
        &EntityType::COW,
        AT.to_f64().add_raw(0.5, 0.0, 0.5),
        &world,
        Uuid::new_v4(),
    );
    assert!(world.add_entity_silent(cow.clone()));
    let cow = cow.as_ref();

    let inside = |world: &Arc<World>, cow: &dyn EntityBase| {
        let (block, state) = world.get_block_and_state(&AT);
        let server = world.server.upgrade().unwrap();
        world
            .block_registry
            .on_entity_collision(block, world, cow, &AT, state, &server);
    };
    let step = |world: &Arc<World>, cow: &dyn EntityBase| {
        let (block, state) = world.get_block_and_state(&AT);
        world
            .block_registry
            .on_entity_step(block, world, cow, &AT, state);
    };
    let mut wire = TripwireLikeProperties::default(&Block::TRIPWIRE);
    wire.attached = true;
    // How far above the block the cow is.
    let sites: [(BlockStateId, f64, Touch<'_>); 5] = [
        (Block::STONE_PRESSURE_PLATE.default_state.id, 0.0, &inside),
        (
            Block::LIGHT_WEIGHTED_PRESSURE_PLATE.default_state.id,
            0.0,
            &inside,
        ),
        (wire.to_state_id(&Block::TRIPWIRE), 0.0, &inside),
        (Block::BIG_DRIPLEAF.default_state.id, 0.95, &inside),
        (Block::REDSTONE_ORE.default_state.id, 1.0, &step),
    ];
    let mut wrong = Vec::new();
    for (state, height, touch) in sites {
        for allow in [false, true] {
            put(&world, AT.down(), &Block::STONE);
            put_state(&world, AT, state);
            allowed.store(allow, Ordering::Relaxed);
            let entity = cow.get_entity();
            entity.set_pos(AT.to_f64().add_raw(0.5, height, 0.5));
            entity.on_ground.store(true, Ordering::Relaxed);
            touch(&world, cow);
            let triggered = world.get_block_state_id(&AT) != state;
            if triggered != allow {
                wrong.push(state.to_block().name);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    Ok(())
}

fn fluid_tick(world: &Arc<World>, position: BlockPos, fluid: &'static Fluid) {
    world
        .block_registry
        .get_pumpkin_fluid(fluid.id)
        .unwrap()
        .on_scheduled_tick(world, fluid, &position);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_flow_leaves_everything_dry() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    listen::<BlockFromToEvent>(&server, |event| event.cancelled = true);

    // Four sources around it would let a source flow down and to the sides at once.
    for side in BlockDirection::horizontal() {
        put(&world, AT.offset(side.to_offset()), &Block::WATER);
    }
    put(&world, AT, &Block::WATER);
    let before = blocks_around(&world, AT);
    fluid_tick(&world, AT, &Fluid::WATER);
    assert_eq!(blocks_around(&world, AT), before);

    // Lava from above would turn water into stone.
    put(&world, AT, &Block::LAVA);
    put(&world, AT.down(), &Block::WATER);
    let before = blocks_around(&world, AT);
    fluid_tick(&world, AT, &Fluid::LAVA);
    assert_eq!(blocks_around(&world, AT), before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sponge_takes_only_the_water_that_the_plugins_leave_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let [east, west] = [1, -1].map(|x| AT.add(x, 0, 0));
    listen::<SpongeAbsorbEvent>(&server, move |event| {
        event.blocks.retain(|position| *position != east);
    });
    put(&world, east, &Block::WATER);
    put(&world, west, &Block::WATER);
    put(&world, AT, &Block::SPONGE);
    SpongeBlock::absorb_water(&world, &AT);
    assert_eq!(world.get_block(&AT), &Block::WET_SPONGE);
    assert_eq!(world.get_block(&east), &Block::WATER);
    assert_eq!(world.get_block(&west), &Block::AIR);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_end_platform_changes_nothing() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let spawn = EndPortal::END_SPAWN_POINT;
    for chunk in EndPortal::platform_chunks() {
        world.level.insert_loaded_chunk(
            chunk,
            pumpkin_world::chunk::ChunkData::empty_sync(chunk.x, chunk.y),
        );
    }
    let allowed = Arc::new(AtomicBool::new(false));
    let answer = allowed.clone();
    listen::<PortalCreateEvent>(&server, move |event| {
        assert_eq!(event.reason, PortalCreateReason::EndPlatform);
        assert_eq!(event.entity_id, Some(7));
        // The floor and the one block that is in the way.
        assert_eq!(event.blocks.len(), 26);
        event.cancelled = !answer.load(Ordering::Relaxed);
    });
    put(&world, spawn, &Block::END_STONE);
    let before = blocks_around(&world, spawn);
    assert!(!EndPortal::create_platform(&world, 7));
    assert_eq!(blocks_around(&world, spawn), before);
    allowed.store(true, Ordering::Relaxed);
    assert!(EndPortal::create_platform(&world, 7));
    assert_eq!(blocks_around(&world, spawn).len(), 25);
    Ok(())
}

fn items_in(world: &World) -> usize {
    world
        .entities
        .load()
        .iter()
        .filter(|entity| entity.cast_any().downcast_ref::<ItemEntity>().is_some())
        .count()
}

/// A dispenser or dropper that looks east, with what it has in it.
fn dispenser(world: &Arc<World>, block: &'static Block, item: ItemStack) -> Arc<dyn Inventory> {
    remove(world, AT);
    let mut props = DispenserLikeProperties::default(block);
    props.facing = Facing::East;
    put_state(world, AT, props.to_state_id(block));
    let inventory = world
        .get_block_entity(&AT)
        .and_then(BlockEntity::get_inventory)
        .unwrap();
    inventory.set_stack(0, item);
    inventory
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dispenser_gives_only_what_it_still_has() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let takes = Arc::new(AtomicBool::new(false));
    let answer = takes.clone();
    listen::<BlockDispenseEvent>(&server, move |event| {
        if !answer.load(Ordering::Relaxed) {
            event.cancelled = true;
            return;
        }
        let inventory = event
            .world
            .get_block_entity(&event.block_pos)
            .and_then(BlockEntity::get_inventory)
            .unwrap();
        inventory.set_stack(0, ItemStack::EMPTY.clone());
    });
    for block in [&Block::DISPENSER, &Block::DROPPER] {
        for (taken, left) in [(false, 3), (true, 0)] {
            takes.store(taken, Ordering::Relaxed);
            let inventory = dispenser(&world, block, ItemStack::new(3, &Item::DIAMOND));
            scheduled_tick(&world, AT);
            assert_eq!(
                inventory.get_stack(0).item_count,
                left,
                "{} {taken}",
                block.name
            );
            assert_eq!(items_in(&world), 0, "{} {taken}", block.name);
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dispenser_dresses_a_mob_only_if_the_plugins_allow_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let allowed = Arc::new(AtomicBool::new(false));
    let answer = allowed.clone();
    listen::<BlockDispenseArmorEvent>(&server, move |event| {
        event.cancelled = !answer.load(Ordering::Relaxed);
        event.item = ItemStack::new(1, &Item::GOLDEN_HELMET);
    });
    let front = AT.to_f64() + Vector3::new(1.5, 0.0, 0.5);
    let stand = from_type(&EntityType::ARMOR_STAND, front, &world, Uuid::new_v4());
    assert!(world.add_entity_silent(stand.clone()));
    let on_head = || {
        let equipment = &stand.get_living_entity().unwrap().entity_equipment;
        equipment.lock().unwrap().get(&EquipmentSlot::HEAD).item
    };
    let inventory = dispenser(
        &world,
        &Block::DISPENSER,
        ItemStack::new(3, &Item::IRON_HELMET),
    );
    scheduled_tick(&world, AT);
    assert_eq!(on_head(), &Item::AIR);
    allowed.store(true, Ordering::Relaxed);
    let before = inventory.get_stack(0).item_count;
    scheduled_tick(&world, AT);
    assert_eq!(on_head(), &Item::GOLDEN_HELMET);
    assert_eq!(inventory.get_stack(0).item_count, before - 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sticky_piston_that_may_not_pull_retracts_alone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let (piston, up) = (&Block::STICKY_PISTON, BlockDirection::Up);
    let refused = Arc::new(AtomicBool::new(true));
    let answer = refused.clone();
    listen::<BlockPistonRetractEvent>(&server, move |event| {
        assert_eq!(event.blocks, [AT.up().up()]);
        event.cancelled = answer.load(Ordering::Relaxed);
    });
    let retract = || {
        let extended = PistonProps {
            extended: true,
            facing: up.to_facing(),
        };
        put_state(&world, AT, extended.to_state_id(piston));
        put(&world, AT.up(), &Block::PISTON_HEAD);
        put(&world, AT.up().up(), &Block::STONE);
        let registry = &world.block_registry;
        assert!(registry.on_synced_block_event(piston, &world, &AT, 1, up.to_index()));
        (world.get_block(&AT.up()), world.get_block(&AT.up().up()))
    };
    assert_eq!(retract(), (&Block::AIR, &Block::STONE));
    remove(&world, AT);
    refused.store(false, Ordering::Relaxed);
    assert_eq!(retract(), (&Block::MOVING_PISTON, &Block::AIR));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loaded_rocket_hurts_only_whom_it_sees() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world) = test_world(&folder).await?;
    for y in 65..68 {
        put(&world, BlockPos::new(6, y, 8), &Block::STONE);
    }
    let load = |entity_type, x, nbt: &NbtCompound| {
        let entity = load_entity(entity_type, Vector3::new(x, 65.0, 8.5), nbt, &world);
        assert!(world.spawn_entity(entity.clone()));
        entity
    };
    let health = |entity: &Arc<dyn EntityBase>| {
        entity
            .get_living_entity()
            .map(|living| living.health.load())
    };
    let seen = load(&EntityType::COW, 10.5, &NbtCompound::new());
    let behind_the_wall = load(&EntityType::COW, 5.0, &NbtCompound::new());

    let mut explosion = NbtCompound::new();
    explosion.put_string("shape", "small_ball".to_owned());
    let mut fireworks = NbtCompound::new();
    fireworks.put_list("explosions", vec![explosion.into()]);
    let mut components = NbtCompound::new();
    components.put_compound("minecraft:fireworks", fireworks);
    let mut item = NbtCompound::new();
    item.put_string("id", "minecraft:firework_rocket".to_owned());
    item.put_int("count", 1);
    item.put_compound("components", components);
    let mut nbt = NbtCompound::new();
    nbt.put_int("LifeTime", 7);
    nbt.put_compound("FireworksItem", item);
    let rocket = load(&EntityType::FIREWORK_ROCKET, 8.5, &nbt);
    let mut saved = NbtCompound::new();
    rocket.write_custom_nbt(&mut saved);
    assert_eq!(saved.get_int("LifeTime"), Some(7));

    let full = health(&seen);
    let rocket = rocket
        .cast_any()
        .downcast_ref::<FireworkRocketEntity>()
        .ok_or("no rocket")?;
    rocket.explode_and_remove(&world);
    assert!(health(&seen) < full);
    assert_eq!(health(&behind_the_wall), full);
    Ok(())
}
