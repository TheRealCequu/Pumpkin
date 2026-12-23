use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_data::dimension::Dimension;
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{RegionHooks, RegionizerConfig};
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use super::{threads::RegionThreads, *};
use crate::{
    block::entities::{BlockEntity, trial_spawner::TrialSpawnerBlockEntity},
    entity::ai::test_support,
    server::{Server, ticker::Ticker},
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
        // One that ticks under every load.
        "minecraft:bell"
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

/// Runs the server tick during `test`.
fn with_ticker(server: &Arc<Server>, test: impl FnOnce() -> TestResult) -> TestResult {
    let ticker = std::thread::spawn({
        let server = server.clone();
        move || Ticker::run(&server)
    });
    let result = test();
    server.stop();
    assert!(ticker.join().is_ok());
    result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_region_runs_the_ticks_of_a_step_and_a_sprint_once() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let manager = &server.tick_rate_manager;
    manager.set_frozen(&server, true);
    server.start_regions()?;
    let slow = Probe::add(&world, 0, Duration::from_millis(100));
    Probe::add(&world, 100, Duration::ZERO);
    // The game ticks and the world age of both regions, and the age of the world.
    let ticks = || {
        let [slow, quick] = [0, 100].map(|x| {
            let region = world.region_at(Vector2::new(x, 0));
            (region.clock().now, region.world_age.load(Ordering::Relaxed))
        });
        (slow, quick, world.shared_world_age())
    };
    let ran = |ticks| ((ticks, ticks), (ticks, ticks), ticks);

    with_ticker(&server, || {
        wait_until("the freeze", || !manager.runs_normally())?;
        world.regions.update_active(&chunks([0, 100]), &[]);
        sleep(Duration::from_millis(200));
        assert_eq!(ticks(), ran(0));

        assert!(manager.step_game_if_paused(&server, 3));
        wait_until("three steps", || ticks() == ran(3))?;
        sleep(Duration::from_millis(200));
        assert_eq!(ticks(), ran(3));

        manager.request_game_to_sprint(&server, 20);
        wait_until("the sprint", || ticks() == ran(23))?;
        wait_until("the freeze after it", || manager.is_frozen())?;
        sleep(Duration::from_millis(200));
        assert_eq!(ticks(), ran(23));

        manager.set_frozen(&server, false);
        wait_until("normal ticks", || slow.ticks() > 25)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regions_do_not_stay_ahead_of_a_server_tick_that_hung() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    server.start_regions()?;
    let probe = Probe::add(&world, 0, Duration::ZERO);
    world.regions.update_active(&chunks([0]), &[]);
    let ahead = || {
        let region = world.region_at(Vector2::new(0, 0));
        region.world_age.load(Ordering::Relaxed) - world.shared_world_age()
    };
    with_ticker(&server, || {
        wait_until("the region to tick", || probe.ticks() > 2)?;
        // Only the server tick takes this lock. It drops ticks from two seconds on.
        let held = lock(&world.forced_chunks);
        wait_until("the region to run ahead", || ahead() > 45)?;
        drop(held);
        wait_until("the world to follow", || ahead().abs() < 5)
    })
}

#[test]
fn the_world_age_of_a_region_follows_the_world() {
    let region = RegionState::new(1, 100, 100);
    let start = |turn, world_age| {
        region.start_world_age(turn, world_age);
        region.world_age.load(Ordering::Relaxed)
    };
    for _ in 0..5 {
        assert_eq!(start(RegionTurn::Frozen, 100), 100);
    }
    // The ticks a region makes up for after a lag spike are not ahead of the world.
    let made_up: Vec<_> = (0..10).map(|_| start(RegionTurn::Free, 110)).collect();
    assert_eq!(made_up, (101..=110).collect::<Vec<_>>());
    assert_eq!(start(RegionTurn::Free, 200), 200);
    assert_eq!(start(RegionTurn::Counted, 300), 201);
}

/// The age of a region is not the one of the world, so a timer needs one of them for both ends.
#[tokio::test]
async fn timers_end_by_the_clock_they_started_with() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world, threads) = threaded_world(&folder).await?;
    let position = BlockPos::new(0, 64, 0);
    let region = Arc::new(RegionState::new(1, 1000, 1000));
    let _scope = RegionScope::enter(&world, &region);
    assert_eq!((world.get_world_age(), world.shared_world_age()), (1000, 0));

    // The spawner ticks in the region.
    let spawner = TrialSpawnerBlockEntity::new(position);
    let mut spawner = lock(&spawner.trial_spawner);
    spawner.apply_ominous(&world, position);
    assert!(spawner.data.next_mob_spawns_at >= 1000);

    // The root region ends the tickets.
    world.place_portal_ticket(position);
    let expires = lock(&world.portal_tickets)[&position.chunk_position()];
    assert_eq!(expires, World::PORTAL_TICKET_TIMEOUT);
    threads.stop();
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

/// Every piece of mail ends in exactly one mailbox, whatever happens to the regions meanwhile.
#[tokio::test]
async fn no_mail_gets_lost_or_doubled() -> TestResult {
    const PER_THREAD: i32 = 20_000;
    let folder = tempfile::tempdir()?;
    let world = test_support::world(&folder);
    let hooks = Arc::new(RootInherits(world.regions.root.clone()));
    let new_state = |id| RegionCell(Arc::new(RegionState::new(id, 0, 0)));
    let regionizer = Regionizer::new(RegionizerConfig::default(), hooks, new_state);
    assert!(world.regions.threaded.set(regionizer).is_ok());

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
