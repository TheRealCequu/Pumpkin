use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_data::{dimension::Dimension, entity::EntityType};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{RegionHooks, RegionizerConfig};
use pumpkin_util::math::vector3::Vector3;
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use super::{threads::RegionThreads, *};
use crate::{
    block::entities::BlockEntity,
    entity::{ai::test_support, r#type::from_type},
    server::Server,
    world::tests::set_test_ticket,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Remembers which region ticked it, and whether two ever did at once.
struct Probe {
    position: BlockPos,
    delay: Duration,
    /// Keeps a tick from ending.
    paused: AtomicBool,
    ticks: AtomicU64,
    region: AtomicU64,
    running: AtomicBool,
    overlapped: AtomicBool,
}

impl Probe {
    const fn new(position: BlockPos, delay: Duration) -> Self {
        Self {
            position,
            delay,
            paused: AtomicBool::new(false),
            ticks: AtomicU64::new(0),
            region: AtomicU64::new(ROOT_REGION),
            running: AtomicBool::new(false),
            overlapped: AtomicBool::new(false),
        }
    }

    fn add(world: &Arc<World>, chunk_x: i32, delay: Duration) -> Arc<Self> {
        let probe = Arc::new(Self::new(BlockPos::new(chunk_x * 16, 64, 0), delay));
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
    fn write_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_int("ticks", self.ticks() as i32);
    }

    fn from_nbt(_nbt: &NbtCompound, position: BlockPos) -> Self {
        Self::new(position, Duration::ZERO)
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        if self.running.swap(true, Ordering::SeqCst) {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        sleep(self.delay);
        while self.paused.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(1));
        }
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

/// The ticks of the probe that its chunk has on record.
fn saved_ticks(chunk: &ChunkData, probe: &Probe) -> Option<u64> {
    let saved = lock(&chunk.pending_block_entities);
    let ticks = saved.get(&probe.position)?.get_int("ticks")?;
    u64::try_from(ticks).ok()
}

/// What a region still ticks must not be saved and dropped: an item it moves then would be saved
/// twice or never.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entities_unload_only_after_the_tick_that_has_them() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world, threads) = threaded_world(&folder).await?;
    let probe = Probe::add(&world, 0, Duration::ZERO);
    let pos = Vector2::new(0, 0);
    let entity = from_type(
        &EntityType::ITEM_DISPLAY,
        Vector3::new(8.5, 64.0, 8.5),
        &world,
        Uuid::new_v4(),
    );
    assert!(world.add_entity_silent(entity.clone()));
    let id = entity.get_entity().entity_id;

    probe.paused.store(true, Ordering::SeqCst);
    *world.active_chunks.write().map_err(|_| "poisoned")? = Arc::new([pos].into_iter().collect());
    world.regions.update_active(&[pos], &[]);
    wait_until("a tick", || probe.running.load(Ordering::SeqCst))?;
    // The last player leaves, as in `update_tickets`.
    *world.active_chunks.write().map_err(|_| "poisoned")? = Arc::default();
    world.regions.update_active(&[], &[pos]);
    world.remove_entities_in_chunks([pos]).await;
    let kept = (
        world.entities.by_id(id).is_some() && !entity.get_entity().is_removed(),
        world.block_entities.contains_key(&pos),
    );
    probe.paused.store(false, Ordering::SeqCst);
    assert_eq!(kept, (true, true), "unloaded in the middle of a tick");

    wait_until("the region to end", || world.region_at(pos).is_root())?;
    world.remove_entities_in_chunks([pos]).await;
    threads.stop();
    assert!(world.entities.by_id(id).is_none());
    assert!(!world.block_entities.contains_key(&pos));
    let records = world.level.get_entity_chunk(pos).await;
    assert_eq!(lock(&records.data).len(), 1);
    let saved = world
        .level
        .read_chunk_sync(&pos, |chunk| saved_ticks(chunk, &probe));
    assert_eq!(saved.flatten(), Some(probe.ticks()));
    Ok(())
}

/// The same for whole chunks, which the chunk scheduler unloads on its own thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chunk_unloads_only_after_the_tick_that_has_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (_server, world, threads) = threaded_world(&folder).await?;
    world.attach_level_hooks();
    let (near, far) = (Vector2::new(0, 0), Vector2::new(100, 0));
    for pos in [near, far] {
        set_test_ticket(&world, pos, true);
        world.level.get_or_fetch_chunk(pos, |_| ()).await;
    }
    let probe = Arc::new(Probe::new(BlockPos::new(0, 64, 0), Duration::ZERO));
    world.add_block_entity(probe.clone());
    let chunk = world.level.read_chunk_sync(&near, Arc::clone);
    let chunk = chunk.ok_or("the chunk is not loaded")?;
    let unload = || {
        world.level.should_unload.store(true, Ordering::Relaxed);
        world.level.level_channel.notify();
    };

    probe.paused.store(true, Ordering::SeqCst);
    world.regions.update_active(&[near], &[]);
    wait_until("a tick", || probe.running.load(Ordering::SeqCst))?;
    for pos in [near, far] {
        set_test_ticket(&world, pos, false);
    }
    unload();
    wait_until("the far chunk to unload", || {
        !world.level.is_chunk_loaded(&far)
    })?;
    // Both chunks were in the same pass.
    sleep(Duration::from_millis(100));
    let kept = world.level.is_chunk_loaded(&near) && world.block_entities.contains_key(&near);
    probe.paused.store(false, Ordering::SeqCst);
    assert!(kept, "unloaded in the middle of a tick");

    world.regions.update_active(&[], &[near]);
    unload();
    wait_until("the near chunk to unload", || {
        !world.level.is_chunk_loaded(&near) && !world.block_entities.contains_key(&near)
    })?;
    wait_until("the region to end", || world.region_at(near).is_root())?;
    threads.stop();
    assert_eq!(saved_ticks(&chunk, &probe), Some(probe.ticks()));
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
