use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_config::performance::EntityLimitsConfig;
use pumpkin_data::{dimension::Dimension, entity::EntityType};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{RegionHooks, RegionizerConfig};
use pumpkin_util::math::vector3::Vector3;
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use super::{threads::RegionThreads, *};
use crate::{
    block::entities::BlockEntity,
    entity::{EntityBase, ai::test_support, r#type::from_type},
    server::Server,
    world::portal::{PortalProcessor, PortalType},
};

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

/// Lets the world have regions, which nothing ticks.
fn attach_idle_regions(world: &World) {
    let hooks = Arc::new(RootInherits(world.regions.root.clone()));
    let new_state = |id| RegionCell(Arc::new(RegionState::new(id, 0, 0)));
    let regionizer = Regionizer::new(RegionizerConfig::default(), hooks, new_state);
    assert!(world.regions.threaded.set(regionizer).is_ok());
}

/// Every piece of mail ends in exactly one mailbox, whatever happens to the regions meanwhile.
#[tokio::test]
async fn no_mail_gets_lost_or_doubled() -> TestResult {
    const PER_THREAD: i32 = 20_000;
    let folder = tempfile::tempdir()?;
    let world = test_support::world(&folder);
    attach_idle_regions(&world);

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

const LEFT: i32 = 0;
const RIGHT: i32 = 100;

/// A world with regions at the chunks [`LEFT`] and [`RIGHT`].
async fn two_limited_regions(
    folder: &tempfile::TempDir,
    limits: EntityLimitsConfig,
) -> Result<(Arc<Server>, Arc<World>, [Arc<RegionState>; 2]), Box<dyn std::error::Error>> {
    let server = test_support::server_with(folder, |config| {
        config.performance.entities.limits = limits;
    })
    .await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    attach_idle_regions(&world);
    world.regions.update_active(&chunks([LEFT, RIGHT]), &[]);
    let regions = [LEFT, RIGHT].map(|x| world.region_at(Vector2::new(x, 0)));
    assert_ne!(regions[0].id, regions[1].id);
    Ok((server, world, regions))
}

fn cow(world: &Arc<World>, chunk_x: i32) -> Arc<dyn EntityBase> {
    let position = Vector3::new(f64::from(chunk_x * 16) + 8.0, 64.0, 8.0);
    from_type(&EntityType::COW, position, world, Uuid::new_v4())
}

#[tokio::test]
async fn the_global_limit_counts_every_region_for_itself() -> TestResult {
    let folder = tempfile::tempdir()?;
    let limits = EntityLimitsConfig {
        global: 2,
        ..EntityLimitsConfig::default()
    };
    let (_server, world, _regions) = two_limited_regions(&folder, limits).await?;
    let spawn = |x| world.spawn_entity(cow(&world, x));
    assert!(spawn(LEFT) && spawn(LEFT));
    assert!(!spawn(LEFT));
    assert!(spawn(RIGHT));
    // Long enough for a full region to be counted anew.
    sleep(Duration::from_millis(60));
    assert!(!spawn(LEFT));
    assert!(spawn(RIGHT));
    assert!(!spawn(RIGHT));
    Ok(())
}

#[tokio::test]
async fn a_region_uses_up_only_its_own_portal_transfers() -> TestResult {
    let folder = tempfile::tempdir()?;
    let limits = EntityLimitsConfig {
        portal_transfers_per_second: 1,
        ..EntityLimitsConfig::default()
    };
    let (_server, world, [left, right]) = two_limited_regions(&folder, limits).await?;
    let position = BlockPos::new(0, 64, 0);
    let portal = PortalProcessor::new(PortalType::EndGateway, position, world.clone());
    let leaves = |region, x| {
        let _scope = RegionScope::enter(&world, region);
        world.admits_transfer(cow(&world, x).as_ref(), &portal)
    };
    assert!(leaves(&left, LEFT));
    assert!(!leaves(&left, LEFT));
    assert!(leaves(&right, RIGHT));
    Ok(())
}

/// A lagging root leaves the regions with world ages far apart.
#[tokio::test]
async fn regions_with_other_world_ages_share_one_entity_count() -> TestResult {
    let folder = tempfile::tempdir()?;
    let limits = EntityLimitsConfig {
        animals: 1,
        ..EntityLimitsConfig::default()
    };
    let (_server, world, [left, right]) = two_limited_regions(&folder, limits).await?;
    left.start_world_age(1000);
    right.start_world_age(1040);
    world.hold_entity_count();
    let admits = |region, x| {
        let _scope = RegionScope::enter(&world, region);
        world.admits_spawn(cow(&world, x).as_ref())
    };
    // No cow is ever added to the world, so a new count would forget the first one.
    assert!(admits(&left, LEFT));
    assert!(admits(&right, RIGHT));
    assert!(!admits(&left, LEFT));
    Ok(())
}
