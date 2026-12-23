use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_data::{
    Block, BlockDirection, damage::DamageType, data_component_impl::EquipmentSlot,
    dimension::Dimension, enchantment::Enchantment, entity::EntityType, item::Item,
    item_stack::ItemStack,
};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{RegionHooks, RegionizerConfig};
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use super::{threads::RegionThreads, *};
use crate::{
    block::entities::BlockEntity,
    enchantment::EnchantmentHelper,
    entity::{
        Entity, EntityBase,
        ai::test_support,
        projectile::{ProjectileHit, ThrownItemEntity, ender_pearl::EnderPearlEntity},
        r#type::from_type,
    },
    plugin::api::events::player::player_teleport::TeleportCause,
    server::Server,
    world::portal::{TeleportTransition, end::EndPortal},
};
use pumpkin_util::{math::vector3::Vector3, permission::PermissionLvl};
use pumpkin_world::world::BlockFlags;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Remembers which region ticked it, and whether two ever did at once.
struct Probe {
    position: BlockPos,
    delay: Duration,
    ticks: AtomicU64,
    region: AtomicU64,
    running: AtomicBool,
    overlapped: AtomicBool,
}

impl Probe {
    fn add(world: &Arc<World>, chunk_x: i32, delay: Duration) -> Arc<Self> {
        let probe = Arc::new(Self {
            position: BlockPos::new(chunk_x * 16, 64, 0),
            delay,
            ticks: AtomicU64::new(0),
            region: AtomicU64::new(ROOT_REGION),
            running: AtomicBool::new(false),
            overlapped: AtomicBool::new(false),
        });
        let chunk = Vector2::new(chunk_x, 0);
        world
            .level
            .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk_x, 0));
        world.add_block_entity(probe.clone());
        probe
    }

    fn ticks(&self) -> u64 {
        self.ticks.load(Ordering::SeqCst)
    }

    fn region(&self) -> u64 {
        self.region.load(Ordering::SeqCst)
    }
}

impl BlockEntity for Probe {
    fn write_nbt(&self, _nbt: &mut NbtCompound) {}

    fn from_nbt(_nbt: &NbtCompound, position: BlockPos) -> Self {
        Self {
            position,
            delay: Duration::ZERO,
            ticks: AtomicU64::new(0),
            region: AtomicU64::new(0),
            running: AtomicBool::new(false),
            overlapped: AtomicBool::new(false),
        }
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        if self.running.swap(true, Ordering::SeqCst) {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        sleep(self.delay);
        self.region
            .store(world.current_region().id, Ordering::SeqCst);
        self.ticks.fetch_add(1, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
    }

    fn resource_location(&self) -> &'static str {
        "minecraft:probe"
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) -> TestResult {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(20) {
            return Err(format!("timed out: {what}").into());
        }
        sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn chunks(xs: impl IntoIterator<Item = i32>) -> Vec<Vector2<i32>> {
    xs.into_iter().map(|x| Vector2::new(x, 0)).collect()
}

/// A server whose overworld ticks on two region threads.
async fn threaded_world(
    folder: &tempfile::TempDir,
) -> Result<(Arc<Server>, Arc<World>, Arc<RegionThreads>), Box<dyn std::error::Error>> {
    let server = test_support::server(folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let threads = Arc::new(RegionThreads::new(2)?);
    threads.attach(&world);
    Ok((server, world, threads))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_region_keeps_its_lag_to_itself() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world, threads) = threaded_world(&folder).await?;
    let slow = Probe::add(&world, 0, Duration::from_millis(250));
    let quick = Probe::add(&world, 100, Duration::ZERO);
    world.regions.update_active(&chunks([0, 100]), &[]);

    wait_until("both regions tick", || {
        slow.ticks() > 0 && quick.ticks() > 0
    })?;
    let (slow_before, quick_before) = (slow.ticks(), quick.ticks());
    wait_until("four slow ticks", || slow.ticks() >= slow_before + 4)?;
    let ticks = quick.ticks() - quick_before;
    threads.stop();

    // A second passed. A shared tick would have managed about four.
    assert!(ticks >= 12, "the quick region only ticked {ticks} times");
    assert_ne!(slow.region(), quick.region());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regions_follow_their_chunks() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world, threads) = threaded_world(&folder).await?;
    let probes = [0, 40].map(|x| Probe::add(&world, x, Duration::from_millis(2)));
    let [left, right] = &probes;
    world.regions.update_active(&chunks([0, 40]), &[]);
    let apart = || left.ticks() > 0 && right.ticks() > 0 && left.region() != right.region();
    wait_until("two regions", apart)?;

    let bridge = chunks((1..40).step_by(8));
    world.regions.update_active(&bridge, &[]);
    wait_until("one region", || left.region() == right.region())?;
    world.regions.update_active(&[], &bridge);
    wait_until("two regions again", apart)?;

    world.regions.update_active(&[], &chunks([0]));
    wait_until("the left region to end", || {
        world.region_at(Vector2::new(0, 0)).is_root()
    })?;
    let (left_ticks, right_ticks) = (left.ticks(), right.ticks());
    wait_until("the right region to go on", || {
        right.ticks() > right_ticks + 3
    })?;
    assert_eq!(left.ticks(), left_ticks);

    world.stop_regions().await;
    let right_ticks = right.ticks();
    sleep(Duration::from_millis(150));
    assert_eq!(right.ticks(), right_ticks);
    threads.stop();
    for probe in &probes {
        assert!(!probe.overlapped.load(Ordering::SeqCst));
    }
    Ok(())
}

struct RootInherits(Arc<RegionState>);

impl RegionHooks<RegionCell> for RootInherits {
    fn created(&self, _region: &Arc<WorldRegion>) {}
    fn ready(&self, _region: &Arc<WorldRegion>) {}
    fn removed(&self, region: &Arc<WorldRegion>) {
        region.data.0.close_into(&self.0);
    }
}

/// Splits the world into regions that only tick when the test does it for them.
fn split_by_hand(world: &Arc<World>, active: &[Vector2<i32>]) {
    let hooks = Arc::new(RootInherits(world.regions.root.clone()));
    let new_state = |id| RegionCell(Arc::new(RegionState::new(id, 0, 0)));
    let regionizer = Regionizer::new(RegionizerConfig::default(), hooks, new_state);
    assert!(world.regions.threaded.set(regionizer).is_ok());
    for &chunk in active {
        world
            .level
            .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
    }
    world.regions.update_active(active, &[]);
}

/// Every piece of mail ends in exactly one mailbox, whatever happens to the regions meanwhile.
#[tokio::test]
async fn no_mail_gets_lost_or_doubled() -> TestResult {
    const PER_THREAD: i32 = 20_000;
    let folder = tempfile::tempdir()?;
    let world = test_support::world(&folder);
    split_by_hand(&world, &[]);

    let posted = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for thread in 0..3 {
            let (world, posted) = (&world, &posted);
            scope.spawn(move || {
                let mut random = SmallRng::seed_from_u64(thread as u64);
                for id in thread * PER_THREAD..(thread + 1) * PER_THREAD {
                    let chunk = Vector2::new(random.random_range(0..200), 0);
                    let post = |mail: &mut Mailbox| mail.mounts.push((id, Uuid::nil()));
                    // A slow poster, whose region can merge before the mail arrives.
                    let owner = world.region_at(chunk);
                    std::thread::yield_now();
                    if !owner.try_post(post) {
                        world.post(chunk, post);
                    }
                }
                posted.fetch_add(1, Ordering::SeqCst);
            });
        }
        let mut random = SmallRng::seed_from_u64(99);
        let mut active = [false; 25];
        let regionizer = world.regions.regionizer().unwrap();
        while posted.load(Ordering::SeqCst) < 3 {
            let ticking: Vec<_> = regionizer
                .regions()
                .into_iter()
                .filter(|region| random.random() && regionizer.try_start_tick(region))
                .collect();
            for _ in 0..4 {
                let section = random.random_range(0..active.len());
                let chunk = chunks([section as i32 * 8]);
                active[section] = !active[section];
                if active[section] {
                    world.regions.update_active(&chunk, &[]);
                } else {
                    world.regions.update_active(&[], &chunk);
                }
            }
            for region in ticking {
                regionizer.finish_tick(&region);
            }
        }
    });

    let mut arrived = Vec::new();
    world
        .regions
        .for_each_mailbox(|mail| arrived.extend(mail.mounts.iter().map(|(id, _)| *id)));
    arrived.sort_unstable();
    assert_eq!(arrived, (0..3 * PER_THREAD).collect::<Vec<_>>());
    Ok(())
}

/// The pearl lands in another region while the owner's region still handles a packet of his.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pearl_leaves_its_owner_to_his_region() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    split_by_hand(&world, &chunks([0, 100]));
    let start = Vector3::new(8.5, 64.0, 8.5);
    let target = Vector3::new(1608.5, 64.0, 8.5);
    let [home, away] = [0, 100].map(|x| world.region_at(Vector2::new(x, 0)));

    let (owner, _peer) = test_support::java_sound_recipient(&server, &world, "Thrower")?;
    owner.set_client_loaded(true);
    owner.get_entity().set_pos(start);
    let pearl = Entity::new(world.clone(), target, &EntityType::ENDER_PEARL);
    let pearl = EnderPearlEntity {
        thrown: ThrownItemEntity::owned(pearl, owner.get_entity(), 0.0),
    };
    let state = || (owner.position(), owner.living_entity.health.load());
    let tick = |region| {
        let _scope = RegionScope::enter(&world, region);
        world.apply_remote_effects(region);
        state()
    };

    let packet = owner.get_entity().claim_tick();
    let scope = RegionScope::enter(&world, &away);
    pearl.on_hit(ProjectileHit::Block {
        pos: BlockPos::floored_v(target),
        face: BlockDirection::Up,
        hit_pos: target,
        normal: Vector3::new(0.0, 1.0, 0.0),
        world_border: false,
    });
    drop(scope);
    assert_eq!(state(), (start, 20.0));
    assert_eq!(tick(&home), (start, 20.0));
    drop(packet);

    // The death drops lie where he arrived, so the region there does the damage.
    assert_eq!(tick(&home), (target, 20.0));
    assert_eq!(tick(&away), (target, 15.0));
    server.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mining_ends_when_the_player_changes_the_region() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    split_by_hand(&world, &chunks([0, 100]));
    let block = BlockPos::new(8, 64, 8);
    world.set_block_state(&block, Block::DIRT.default_state.id, BlockFlags::NOTIFY_ALL);
    let (miner, _peer) = test_support::java_sound_recipient(&server, &world, "Miner")?;
    // The spawn is somewhere else in every run, and with it its protection.
    miner.permission_lvl.store(PermissionLvl::Four);
    let mine_from = |x: i32, delayed: bool| {
        miner
            .get_entity()
            .set_pos(Vector3::new(f64::from(x) * 16.0 + 8.5, 65.0, 8.5));
        *lock(&miner.mining_pos) = block;
        miner.mining.store(true, Ordering::Relaxed);
        if delayed {
            miner.start_delayed_destroy(block);
        }
        // Long enough to break it.
        miner.tick_counter.store(10_000, Ordering::Relaxed);
        let _scope = RegionScope::enter(&world, &world.region_at(Vector2::new(x, 0)));
        miner.tick(&server);
        (
            world.get_block(&block),
            miner.mining.load(Ordering::Relaxed)
                || miner.has_delayed_destroy.load(Ordering::Relaxed),
        )
    };

    let from_afar = [false, true].map(|delayed| mine_from(100, delayed));
    assert_eq!(from_afar, [(&Block::DIRT, false); 2]);
    assert_eq!(mine_from(0, true), (&Block::AIR, false));
    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_region_of_the_end_platform_builds_it() -> TestResult {
    let folders = [tempfile::tempdir()?, tempfile::tempdir()?];
    let overworld = test_support::world(&folders[0]);
    let end = test_support::world_in_dimension(&folders[1], Dimension::THE_END.clone());
    let spawn = EndPortal::END_SPAWN_POINT;
    split_by_hand(&end, &EndPortal::platform_chunks());
    end.set_block_state(
        &spawn,
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    let id = Uuid::new_v4();
    let start = Vector3::new(0.5, 64.0, 0.5);
    let cow = from_type(&EntityType::COW, start, &overworld, id);
    assert!(overworld.add_entity_silent(cow.clone()));

    Entity::complete_portal_teleport(
        &overworld,
        &cow,
        TeleportCause::EndPortal,
        TeleportTransition::absolute(end.clone(), spawn.to_f64(), None, None),
        false,
    );
    assert_eq!(end.get_block(&spawn), &Block::STONE);
    assert!(overworld.get_entity_by_uuid(id).is_some());

    let owner = end.region_at(spawn.chunk_position());
    let scope = RegionScope::enter(&end, &owner);
    end.drain_pending_portal_teleports(&owner);
    drop(scope);
    assert_eq!(end.get_block(&spawn), &Block::AIR);
    assert_eq!(end.get_block(&spawn.add(0, -2, 0)), &Block::OBSIDIAN);
    assert!(end.get_entity_by_uuid(id).is_none());

    overworld.drain_pending_portal_teleports(&overworld.regions.root);
    assert!(end.get_entity_by_uuid(id).is_some());
    overworld.level.shutdown().await;
    end.level.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_traveller_waits_for_the_chunks_of_the_end_platform() -> TestResult {
    let folders = [tempfile::tempdir()?, tempfile::tempdir()?];
    let overworld = test_support::world(&folders[0]);
    let end = test_support::world_in_dimension(&folders[1], Dimension::THE_END.clone());
    let spawn = EndPortal::END_SPAWN_POINT;
    let platform = EndPortal::platform_chunks();
    split_by_hand(&end, &[]);
    end.regions.update_active(&platform, &[]);
    let start = Vector3::new(0.5, 64.0, 0.5);
    let cow = from_type(&EntityType::COW, start, &overworld, Uuid::new_v4());
    assert!(overworld.add_entity_silent(cow.clone()));
    let owner = end.region_at(spawn.chunk_position());
    let arrives = || {
        let _scope = RegionScope::enter(&end, &owner);
        end.drain_pending_portal_teleports(&owner);
        let back = |mail: &mut Mailbox| !mail.portal_teleports.is_empty();
        overworld.regions.root.take(back)
    };

    Entity::complete_portal_teleport(
        &overworld,
        &cow,
        TeleportCause::EndPortal,
        TeleportTransition::absolute(end.clone(), spawn.to_f64(), None, None),
        false,
    );
    // The chunks unloaded after the lookup of the destination.
    assert!(end.level.is_chunk_retained(&spawn.chunk_position()));
    assert!(!arrives());

    for chunk in platform {
        end.level
            .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
    }
    assert!(arrives());
    assert_eq!(end.get_block(&spawn.add(0, -2, 0)), &Block::OBSIDIAN);
    overworld.level.shutdown().await;
    end.level.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thorns_leave_a_far_shooter_to_his_region() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    split_by_hand(&world, &chunks([0, 100]));
    let [home, away] = [0, 100].map(|x| world.region_at(Vector2::new(x, 0)));
    let (shooter, _peer) = test_support::java_sound_recipient(&server, &world, "Shooter")?;
    shooter.set_client_loaded(true);
    shooter.get_entity().set_pos(Vector3::new(8.5, 64.0, 8.5));

    let there = Vector3::new(1608.5, 64.0, 8.5);
    let victim = from_type(&EntityType::ZOMBIE, there, &world, Uuid::new_v4());
    assert!(world.add_entity_silent(victim.clone()));
    let mut armor = ItemStack::new(1, &Item::DIAMOND_CHESTPLATE);
    // At this level every hit counts.
    armor.add_enchantment(&Enchantment::THORNS, 7);
    lock(&victim.get_living_entity().unwrap().entity_equipment).put(&EquipmentSlot::CHEST, armor);
    let hit_from = |region| {
        let _scope = RegionScope::enter(&world, region);
        let shooter: &dyn EntityBase = shooter.as_ref();
        EnchantmentHelper::on_post_attack_with_item_source(
            victim.as_ref(),
            None,
            Some(shooter),
            Some(shooter),
            DamageType::ARROW,
        );
        shooter.get_living_entity().unwrap().health.load()
    };

    assert_eq!(hit_from(&away), 20.0);
    {
        let _scope = RegionScope::enter(&world, &home);
        world.apply_remote_effects(&home);
    }
    let health = shooter.living_entity.health.load();
    assert!(health < 20.0);
    shooter
        .living_entity
        .hurt_cooldown
        .store(0, Ordering::Relaxed);
    assert!(hit_from(&home) < health);
    server.shutdown().await;
    Ok(())
}
