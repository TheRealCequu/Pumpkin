//! What one client sends must neither stop the tick nor panic in it.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use pumpkin_data::{
    Block, BlockDirection,
    block_properties::{
        ComparatorLikeProperties, HorizontalFacing,
        RedstoneWireLikeProperties as RedstoneWireProperties,
    },
    entity::EntityType,
    game_rules::GameRuleValue,
    item::Item,
    item_stack::ItemStack,
    packet::CURRENT_MC_VERSION,
};
use pumpkin_inventory::Inventory;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::{
    ClientPacket, RawPacket,
    codec::{item_stack_seralizer::ItemStackSerializer, var_int::VarInt},
    java::server::play::{SSetCreativeSlot, SUseItemOn},
    packet::MultiVersionJavaPacket,
};
use pumpkin_util::{
    GameMode,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
use uuid::Uuid;

use crate::{
    block::{
        blocks::redstone::redstone_wire::update_power_strength,
        entities::{BlockEntity, comparator::ComparatorBlockEntity},
    },
    entity::{
        EntityBase,
        ai::test_support,
        experience_orb::ExperienceOrbEntity,
        passive::villager::VillagerEntity,
        player::{ClientMove, ClientMoveOutcome, MovesThisTick, Player},
        r#type::from_type,
    },
    plugin::player::player_move::PlayerMoveEvent,
    server::Server,
    world::{
        World,
        explosion::{ExplosionInteraction, SimpleExplosionDamageCalculator},
    },
};

use super::listener_lock_tests::listen;

pub(super) type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Runs `work` on its own thread, so that an endless loop fails the test instead of hanging it.
fn finishes<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> TestResult<T> {
    finishes_in(Duration::from_secs(10), work)
}

pub(super) fn finishes_in<T: Send + 'static>(
    time: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> TestResult<T> {
    let (sender, receiver) = mpsc::channel();
    let runtime = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let _runtime = runtime.enter();
            let _ = sender.send(work());
        })?;
    receiver
        .recv_timeout(time)
        .map_err(|error| format!("endless loop or panic: {error}").into())
}

pub(super) struct Fixture {
    pub(super) _folder: tempfile::TempDir,
    pub(super) server: Arc<Server>,
    pub(super) world: Arc<World>,
    pub(super) player: Arc<Player>,
    pub(super) _peer: tokio::io::DuplexStream,
}

pub(super) async fn fixture() -> TestResult<Fixture> {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&pumpkin_data::dimension::Dimension::OVERWORLD);
    for x in -1..=1 {
        for z in -1..=1 {
            world
                .level
                .loaded_chunks
                .insert(Vector2::new(x, z), ChunkData::empty_sync(x, z));
        }
    }
    let (player, peer) = test_support::java_sound_recipient(&server, &world, "Client")?;
    player.set_client_loaded(true);
    player.get_entity().set_pos(Vector3::new(8.5, 100.0, 8.5));
    Ok(Fixture {
        _folder: folder,
        server,
        world,
        player,
        _peer: peer,
    })
}

/// Somebody else in the same world.
pub(super) fn second_player(first: &Fixture) -> TestResult<Fixture> {
    let (player, peer) = test_support::java_sound_recipient(&first.server, &first.world, "Other")?;
    player.set_client_loaded(true);
    player
        .get_entity()
        .set_pos(first.player.get_entity().pos.load());
    Ok(Fixture {
        _folder: tempfile::tempdir()?,
        server: first.server.clone(),
        world: first.world.clone(),
        player,
        _peer: peer,
    })
}

const fn move_to(position: Vector3<f64>) -> ClientMove {
    ClientMove {
        position: Some(position),
        yaw: None,
        pitch: None,
        head_yaw: None,
        on_ground: false,
        horizontal_collision: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_faster_than_vanilla_allows_is_sent_back() -> TestResult {
    let fixture = fixture().await?;
    let (server, player) = (&fixture.server, &fixture.player);
    let entity = player.get_entity();
    let start = entity.pos.load();
    let try_move = |x: f64| {
        *player.awaiting_teleport.lock().unwrap() = None;
        entity.set_pos(start);
        player.moves_this_tick.store(MovesThisTick::default());
        player.apply_client_move(server, move_to(start.add_raw(x, 0.0, 0.0)))
    };

    assert_eq!(try_move(9.5), ClientMoveOutcome::Applied);
    assert_eq!(entity.movement.load().x, 9.5);
    assert_eq!(try_move(1.0e6), ClientMoveOutcome::Rejected);
    assert_eq!(entity.pos.load(), start);
    assert_eq!(entity.movement.load().x, 9.5);
    assert!(player.is_awaiting_teleport());

    // An explosion may have made the player faster than that.
    entity.velocity.store(Vector3::new(40.0, 0.0, 0.0));
    assert_eq!(try_move(40.0), ClientMoveOutcome::Applied);
    entity.velocity.store(Vector3::default());

    assert_eq!(try_move(17.0), ClientMoveOutcome::Rejected);
    entity.set_fall_flying(true);
    assert_eq!(try_move(17.0), ClientMoveOutcome::Applied);
    assert_eq!(try_move(17.5), ClientMoveOutcome::Rejected);

    fixture.world.set_game_rule(
        &pumpkin_data::game_rules::GameRule::ElytraMovementCheck,
        GameRuleValue::Bool(false),
    );
    assert_eq!(try_move(100.0), ClientMoveOutcome::Applied);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn many_moves_in_one_tick_cover_no_more_than_vanilla_allows() -> TestResult {
    let fixture = fixture().await?;
    let (server, player) = (&fixture.server, &fixture.player);
    let entity = player.get_entity();
    let start = entity.pos.load();
    let move_by = |blocks: f64| {
        let target = entity.pos.load().add_raw(blocks, 0.0, 0.0);
        player.apply_client_move(server, move_to(target))
    };

    assert_eq!(move_by(9.0), ClientMoveOutcome::Applied);
    assert_eq!(move_by(9.0), ClientMoveOutcome::Rejected);
    assert_eq!(entity.pos.load(), start.add_raw(9.0, 0.0, 0.0));

    // Being sent back does not start a new count.
    *player.awaiting_teleport.lock().unwrap() = None;
    assert_eq!(move_by(9.0), ClientMoveOutcome::Rejected);

    // A client that catches up after a lag sprints on.
    *player.awaiting_teleport.lock().unwrap() = None;
    player.tick(server);
    for _ in 0..30 {
        assert_eq!(move_by(0.3), ClientMoveOutcome::Applied);
    }
    // So does one that the server teleported far away in between.
    entity.set_pos(start);
    assert_eq!(move_by(0.3), ClientMoveOutcome::Applied);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vehicle_and_a_bed_do_not_start_a_new_count_of_the_way() -> TestResult {
    let fixture = fixture().await?;
    let (server, player) = (&fixture.server, &fixture.player);
    let entity = player.get_entity();
    let move_by = |blocks: f64| {
        *player.awaiting_teleport.lock().unwrap() = None;
        let target = entity.pos.load().add_raw(blocks, 0.0, 0.0);
        player.apply_client_move(server, move_to(target))
    };

    assert_eq!(move_by(9.0), ClientMoveOutcome::Applied);
    let boat = from_type(
        &EntityType::OAK_BOAT,
        entity.pos.load(),
        &fixture.world,
        Uuid::new_v4(),
    );
    assert!(fixture.world.add_entity_silent(boat.clone()));
    boat.interact(player, &mut ItemStack::EMPTY.clone());
    assert!(entity.has_vehicle());
    assert!(entity.stop_riding());
    assert_eq!(move_by(9.0), ClientMoveOutcome::Rejected);

    // A tick can also start on a vehicle.
    boat.interact(player, &mut ItemStack::EMPTY.clone());
    assert!(entity.has_vehicle());
    player.tick(server);
    boat.get_entity()
        .set_pos(entity.pos.load().add_raw(9.0, 0.0, 0.0));
    let before = entity.pos.load();
    entity.set_pos(before.add_raw(9.0, 0.0, 0.0));
    player.keep_move_start(before);
    assert!(entity.stop_riding());
    assert_eq!(move_by(9.0), ClientMoveOutcome::Rejected);

    player.tick(server);
    assert_eq!(move_by(9.0), ClientMoveOutcome::Applied);
    player.sleep(BlockPos::floored_v(entity.pos.load()));
    player.stop_sleep_in_bed(true, false);
    assert_eq!(move_by(9.0), ClientMoveOutcome::Rejected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_creative_slot_of_a_survival_player_is_ignored() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let stone = ItemStack::new(1, &Item::STONE);
    let mut payload = Vec::new();
    SSetCreativeSlot::new(36, ItemStackSerializer::from(stone))
        .write_packet_data(&mut payload, &CURRENT_MC_VERSION)?;
    let packet = RawPacket {
        id: SSetCreativeSlot::to_id(CURRENT_MC_VERSION),
        payload: payload.into(),
    };
    let client = player.client.java().ok_or("no Java client")?;
    for (gamemode, count) in [(GameMode::Survival, 0), (GameMode::Creative, 1)] {
        player.gamemode.store(gamemode);
        client
            .handle_play_packet(player, &fixture.server, &packet)
            .map_err(|error| error.to_string())?;
        assert_eq!(player.inventory().get_stack(0).item_count, count);
    }
    Ok(())
}

fn mob_from_egg(
    world: &Arc<World>,
    entity_type: &'static EntityType,
    attribute: &str,
    base: f64,
) -> Arc<dyn EntityBase> {
    let mob = from_type(
        entity_type,
        Vector3::new(8.5, 100.0, 8.5),
        world,
        Uuid::new_v4(),
    );
    let mut scale = NbtCompound::new();
    scale.put_string("id", attribute.to_string());
    scale.put_double("base", base);
    let mut nbt = NbtCompound::new();
    nbt.put_int("Size", 126);
    nbt.put_list("attributes", vec![NbtTag::Compound(scale)]);
    mob.read_nbt_non_mut(&nbt);
    mob
}

#[tokio::test(flavor = "multi_thread")]
async fn the_largest_slime_does_not_stop_the_tick() -> TestResult {
    let fixture = fixture().await?;
    let slime = mob_from_egg(&fixture.world, &EntityType::SLIME, "minecraft:scale", 16.0);
    let server = fixture.server.clone();
    finishes(move || slime.tick(slime.as_ref(), &server))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_for_a_way_ends_with_any_follow_range() -> TestResult {
    let fixture = fixture().await?;
    let range = "minecraft:follow_range";
    let parrot = mob_from_egg(&fixture.world, &EntityType::PARROT, range, 1.0e30);
    let target = BlockPos::new(8, 100, 14);
    let stone = Block::STONE.default_state.id;
    for pos in BlockPos::iterate(target.add(-1, -1, -1), target.add(1, 1, 1)) {
        fixture
            .world
            .set_block_state(&pos, stone, BlockFlags::empty());
    }
    finishes(move || {
        let mob = parrot.get_mob().unwrap().get_mob_entity();
        let mut navigator = mob.navigator.lock().unwrap();
        navigator.create_path_to_targets(&mob.living_entity, &[target], 0);
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_remembers_only_so_many_cooldowns() -> TestResult {
    let player = fixture().await?.player;
    for group in 0..3000 {
        player.start_cooldown(group.to_string(), if group < 2000 { i32::MAX } else { 1 });
    }
    assert_eq!(player.item_cooldowns.lock().unwrap().len(), 1024);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_launched_by_many_explosions_is_not_sent_back() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let start = player.get_entity().pos.load();
    for _ in 0..20 {
        fixture.world.explode_with_calculator(
            start.add_raw(0.0, -1.0, 0.0),
            4.0,
            ExplosionInteraction::None,
            Some(Arc::new(SimpleExplosionDamageCalculator::new(
                false, false, None, None,
            ))),
        );
    }
    let up = move_to(start.add_raw(0.0, 15.0, 0.0));
    assert_eq!(
        player.apply_client_move(&fixture.server, up),
        ClientMoveOutcome::Applied
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sleeping_player_does_not_move() -> TestResult {
    let fixture = fixture().await?;
    let (server, player) = (&fixture.server, &fixture.player);
    let pos = player.get_entity().pos.load();
    player.sleep(BlockPos::floored_v(pos));
    let bed = player.get_entity().pos.load();
    *player.awaiting_teleport.lock().unwrap() = None;
    let step = move_to(bed.add_raw(0.9, 0.0, 0.0));
    assert_eq!(
        player.apply_client_move(server, step),
        ClientMoveOutcome::Ignored
    );
    assert_eq!(player.get_entity().pos.load(), bed);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_move_does_not_undo_where_a_listener_put_the_player() -> TestResult {
    let fixture = fixture().await?;
    let (server, player) = (&fixture.server, &fixture.player);
    let start = player.get_entity().pos.load();
    let elsewhere = start.add_raw(0.0, 1.0, 0.0);
    let redirected = AtomicBool::new(false);
    listen(server, move |event: &mut PlayerMoveEvent| {
        if !redirected.swap(true, Ordering::Relaxed) {
            event.to = elsewhere;
        }
    });
    player.apply_client_move(server, move_to(start.add_raw(0.1, 0.0, 0.0)));
    assert_eq!(player.get_entity().pos.load(), elsewhere);
    player.apply_client_move(server, move_to(start.add_raw(0.2, 0.0, 0.0)));
    assert_eq!(player.get_entity().pos.load(), elsewhere);
    Ok(())
}

/// Explosions add up on an entity that doesn't tick, so its first tick can be this fast.
#[tokio::test(flavor = "multi_thread")]
async fn a_very_fast_entity_still_lands_on_the_floor() -> TestResult {
    let fixture = fixture().await?;
    let world = fixture.world;
    for x in 0..16 {
        for z in 0..16 {
            world.set_block_state(
                &BlockPos::new(x, 64, z),
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_LISTENERS,
            );
        }
    }
    let cow = from_type(
        &EntityType::COW,
        Vector3::new(8.5, 100.0, 8.5),
        &world,
        Uuid::new_v4(),
    );
    assert!(world.add_entity_silent(cow.clone()));
    let landed = finishes(move || {
        let entity = cow.get_entity();
        entity.move_entity(cow.as_ref(), Vector3::new(1300.0, -1300.0, 1300.0));
        (
            entity.pos.load(),
            entity.on_ground.load(Ordering::Relaxed),
            entity.supporting_block_pos.load(),
        )
    })?;
    assert_eq!(landed.0, Vector3::new(1308.5, 65.0, 1308.5));
    assert!(landed.1);
    assert_eq!(landed.2, Some(BlockPos::new(8, 64, 8)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_ray_ends() -> TestResult {
    let fixture = fixture().await?;
    let world = fixture.world;
    let snowball = from_type(
        &EntityType::SNOWBALL,
        Vector3::new(8.5, 100.0, 8.5),
        &world,
        Uuid::new_v4(),
    );
    snowball
        .get_entity()
        .velocity
        .store(Vector3::new(3.0e7, 1.0, 3.0e7));
    let server = fixture.server;
    assert!(world.add_entity_silent(snowball.clone()));
    finishes(move || snowball.tick(snowball.as_ref(), &server))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_door_at_the_top_of_the_world_is_refused_and_a_lone_half_still_closes() -> TestResult {
    let fixture = fixture().await?;
    let (server, world, player) = (&fixture.server, &fixture.world, &fixture.player);
    let top = world.get_top_y();
    let door = BlockPos::new(8, top, 8);
    world.set_block_state(
        &door.down(),
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_LISTENERS,
    );
    player
        .get_entity()
        .set_pos(Vector3::new(8.5, f64::from(top), 10.5));
    player
        .inventory()
        .set_stack(0, ItemStack::new(1, &Item::OAK_DOOR));
    let client = player.client.java().ok_or("not a Java client")?;
    let click = |position: BlockPos| {
        let _ = client.handle_use_item_on(
            player,
            &SUseItemOn {
                hand: VarInt(0),
                position,
                face: VarInt(BlockDirection::Up.to_index().into()),
                cursor_pos: Vector3::new(0.5, 1.0, 0.5),
                inside_block: false,
                is_against_world_border: false,
                sequence: VarInt(1),
            },
            server,
        );
    };
    click(door.down());
    assert_eq!(world.get_block(&door), &Block::AIR);

    // Older worlds can hold such a door.
    world.set_block_state(
        &door,
        Block::OAK_DOOR.default_state.id,
        BlockFlags::NOTIFY_LISTENERS,
    );
    click(door);
    let opened = world.get_block_state_id(&door);
    assert_ne!(opened, Block::OAK_DOOR.default_state.id);
    click(door);
    assert_eq!(
        world.get_block_state_id(&door),
        Block::OAK_DOOR.default_state.id
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_outside_of_the_clicked_block_is_refused() -> TestResult {
    let fixture = fixture().await?;
    let (server, world, player) = (&fixture.server, &fixture.world, &fixture.player);
    let floor = BlockPos::new(8, 99, 8);
    world.set_block_state(
        &floor,
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_LISTENERS,
    );
    let client = player.client.java().ok_or("not a Java client")?;
    let rockets = || {
        world
            .entities
            .load()
            .iter()
            .filter(|entity| entity.get_entity().entity_type == &EntityType::FIREWORK_ROCKET)
            .count()
    };
    let click = |cursor_pos| {
        player
            .inventory()
            .set_stack(0, ItemStack::new(1, &Item::FIREWORK_ROCKET));
        let _ = client.handle_use_item_on(
            player,
            &SUseItemOn {
                hand: VarInt(0),
                position: floor,
                face: VarInt(BlockDirection::Up.to_index().into()),
                cursor_pos,
                inside_block: false,
                is_against_world_border: false,
                sequence: VarInt(1),
            },
            server,
        );
        rockets()
    };
    for bad in [f32::NAN, f32::INFINITY, 3.4e38, 1.6, -0.6] {
        assert_eq!(click(Vector3::new(0.5, bad, 0.5)), 0, "{bad}");
    }
    assert_eq!(click(Vector3::new(0.5, 1.5, 0.5)), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn any_amount_of_experience_fits_into_few_orbs() -> TestResult {
    let fixture = fixture().await?;
    let world = &fixture.world;
    let amount = 100_000_000;
    let spawner = world.clone();
    finishes(move || {
        ExperienceOrbEntity::spawn(&spawner, Vector3::new(8.5, 100.0, 8.5), amount);
    })?;
    let entities = world.entities.load();
    let orbs: Vec<u32> = entities
        .iter()
        .filter_map(|entity| entity.cast_any().downcast_ref::<ExperienceOrbEntity>())
        .map(ExperienceOrbEntity::experience_amount)
        .collect();
    assert_eq!(orbs.iter().sum::<u32>(), amount);
    assert!(orbs.len() < 100, "{}", orbs.len());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signal_stronger_than_fifteen_does_not_leave_the_states_of_a_wire() -> TestResult {
    let fixture = fixture().await?;
    let world = &fixture.world;
    let pos = BlockPos::new(8, 100, 8);
    let comparator = ComparatorLikeProperties {
        facing: HorizontalFacing::East,
        powered: true,
        ..ComparatorLikeProperties::default(&Block::COMPARATOR)
    };
    for (pos, state) in [
        (pos, comparator.to_state_id(&Block::COMPARATOR)),
        (pos.west(), Block::REDSTONE_WIRE.default_state.id),
    ] {
        world.set_block_state(
            &pos.down(),
            Block::STONE.default_state.id,
            BlockFlags::empty(),
        );
        world.set_block_state(&pos, state, BlockFlags::empty());
    }
    let mut nbt = NbtCompound::new();
    nbt.put_int("OutputSignal", 255);
    world.add_block_entity(Arc::new(ComparatorBlockEntity::from_nbt(&nbt, pos)));
    update_power_strength(world, &pos.west());
    let wire = RedstoneWireProperties::from_state_id(world.get_block_state_id(&pos.west()));
    assert_eq!(wire.power, 15);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_villager_catches_up_only_on_restocks_it_missed() -> TestResult {
    let fixture = fixture().await?;
    let villager = from_type(
        &EntityType::VILLAGER,
        Vector3::new(8.5, 100.0, 8.5),
        &fixture.world,
        Uuid::new_v4(),
    );
    let mut nbt = NbtCompound::new();
    nbt.put_int("RestocksToday", i32::MIN);
    villager.read_nbt_non_mut(&nbt);
    let villager = villager
        .cast_any()
        .downcast_ref::<VillagerEntity>()
        .ok_or("no villager")?;
    assert_eq!(villager.restocks_today.load(Ordering::Relaxed), 0);
    Ok(())
}

/// Vanilla kicks a player who floats too long. A long fall is none, and neither is a wait for the
/// next world.
#[tokio::test]
async fn only_a_player_who_does_not_fall_floats() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.worlds.load()[0].clone();
    world
        .level
        .loaded_chunks
        .insert(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
    let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Faller")?;
    player.set_client_loaded(true);
    player.get_entity().set_pos(Vector3::new(8.5, 200.0, 8.5));
    let floats_after_move_to = |y: f64| {
        let outcome = player.apply_client_move(
            &server,
            ClientMove {
                position: Some(Vector3::new(8.5, y, 8.5)),
                yaw: None,
                pitch: None,
                head_yaw: None,
                on_ground: false,
                horizontal_collision: false,
            },
        );
        assert_eq!(outcome, ClientMoveOutcome::Applied);
        let client = player.client.java().ok_or("a Java client")?;
        TestResult::Ok(client.client_is_floating.load(Ordering::Relaxed))
    };
    assert!(floats_after_move_to(200.0)?);
    assert!(!floats_after_move_to(199.0)?);
    assert!(floats_after_move_to(199.0)?);
    player.set_client_loaded(false);
    let client = player.client.java().ok_or("a Java client")?;
    assert!(!client.client_is_floating.load(Ordering::Relaxed));
    world.level.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_respawn_changes_the_health() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let living = &player.living_entity;
    let nether = fixture.server.create_world(
        "Nether".into(),
        pumpkin_data::dimension::Dimension::THE_NETHER,
    )?;
    for x in -1..=1 {
        for z in -1..=1 {
            let empty = ChunkData::empty_sync(x, z);
            nether.level.loaded_chunks.insert(Vector2::new(x, z), empty);
        }
    }
    living.set_max_health(40.0);
    let place = Vector3::new(8.5, 100.0, 8.5);
    let mut healths = Vec::new();
    for (health, world) in [
        (5.0, &nether),
        (40.0, &fixture.world),
        // Who is dead stays it.
        (0.0, &nether),
    ] {
        living.set_health(health);
        player.reload_client();
        healths.push(living.health.load());
        let change = player
            .clone()
            .teleport_world(world.clone(), place, None, None);
        assert!(change.await);
        assert!(Arc::ptr_eq(&player.world(), world));
        healths.push(living.health.load());
    }
    assert_eq!(healths, [5.0, 5.0, 40.0, 40.0, 0.0, 0.0]);

    player.respawn().await;
    assert_eq!(living.health.load(), 40.0);
    Ok(())
}
