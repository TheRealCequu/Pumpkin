use std::{
    collections::BTreeSet,
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_config::{performance::EntityLimitsConfig, region_threading::RegionThreadingConfig};
use pumpkin_data::{dimension::Dimension, entity::EntityType};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::{RegionHooks, RegionizerConfig};
use pumpkin_util::math::vector3::Vector3;
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use super::{
    threads::{RegionThreads, is_called, plain_name},
    *,
};
use crate::{
    block::entities::BlockEntity,
    entity::{Entity, EntityBase, ai::test_support, passive::cow::CowEntity, r#type::from_type},
    plugin::{
        BoxFuture, EventRoHandler,
        api::events::{
            EventPriority,
            server::{
                server_broadcast::ServerBroadcastEvent, server_tick_start::ServerTickStartEvent,
            },
            world::world_load::WorldUnloadEvent,
        },
    },
    server::{Server, ticker::Ticker},
    world::portal::{PortalProcessor, PortalType},
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Remembers which region ticked it, and whether two ever did at once.
struct Probe {
    position: BlockPos,
    delay: Duration,
    /// Every tick waits for this.
    gate: tokio::sync::Mutex<()>,
    ticks: AtomicU64,
    region: AtomicU64,
    /// The names of the threads that ticked it.
    threads: std::sync::Mutex<BTreeSet<String>>,
    running: AtomicBool,
    overlapped: AtomicBool,
}

impl Probe {
    fn new(position: BlockPos, delay: Duration) -> Self {
        Self {
            position,
            delay,
            gate: tokio::sync::Mutex::default(),
            ticks: AtomicU64::new(0),
            region: AtomicU64::new(ROOT_REGION),
            threads: std::sync::Mutex::default(),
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

    fn threads(&self) -> Vec<String> {
        let threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        threads.iter().cloned().collect()
    }
}

impl BlockEntity for Probe {
    fn write_nbt(&self, _nbt: &mut NbtCompound) {}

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
        drop(self.gate.blocking_lock());
        sleep(self.delay);
        self.region
            .store(world.current_region().id, Ordering::SeqCst);
        let thread = std::thread::current().name().unwrap_or("?").to_owned();
        self.threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread);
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
    let config = RegionThreadingConfig {
        threads: 2,
        ..Default::default()
    };
    let threads = Arc::new(RegionThreads::new(&config, server.gate.clone())?);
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

/// Stands for a plugin call that holds what the events of a region tick wait for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unloading_a_world_does_not_wait_for_a_tick_that_waits_for_the_caller() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    server.start_regions()?;
    // No other world of the server has this dimension.
    let nether = Dimension::THE_NETHER;
    let create = || server.create_world("arena".into(), nether.clone());
    let arena = create()?;
    assert!(Arc::ptr_eq(
        &server.get_world_from_dimension(&nether),
        &arena
    ));
    let probe = Probe::add(&arena, 0, Duration::ZERO);
    let gate = probe.gate.lock().await;
    arena.regions.update_active(&chunks([0]), &[]);
    wait_until("a tick that waits", || probe.running.load(Ordering::SeqCst))?;

    tokio::time::timeout(Duration::from_secs(5), server.unload_world("arena")).await??;
    assert!(server.get_world_by_name("arena").is_none());
    assert!(create().is_err(), "the old world still has its files open");
    assert!(server.get_loaded_world(&nether).is_none());
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let instead = server.get_world_from_dimension(&nether);
    assert!(Arc::ptr_eq(&instead, &overworld), "a portal leads there");

    drop(gate);
    wait_until("the end of the world", || {
        let worlds = server.worlds.load();
        !worlds.iter().any(|world| Arc::ptr_eq(world, &arena))
    })?;
    assert!(!Arc::ptr_eq(&create()?, &arena));
    server.stop_regions();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unloaded_world_keeps_what_its_last_tick_did() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    server.start_regions()?;
    let create = || server.create_world("arena".into(), Dimension::OVERWORLD);
    let arena = create()?;
    let unloads = Arc::new(Unloads::default());
    server
        .plugin_manager
        .register_nonblocking::<WorldUnloadEvent, _>(unloads.clone(), EventPriority::Normal, None);
    let probe = Probe::add(&arena, 0, Duration::ZERO);
    let chunk = Vector2::new(0, 0);
    arena.activate_entity_chunk(&arena.level.get_entity_chunk(chunk).await);
    let spawn = || {
        let position = Vector3::new(8.5, 64.0, 8.5);
        let cow = CowEntity::new(Entity::new(arena.clone(), position, &EntityType::COW));
        arena.spawn_entity_non_save(cow.clone());
        cow
    };
    let uuid = |cow: &dyn EntityBase| cow.get_entity().entity_uuid;
    let killed = spawn();
    let gate = probe.gate.lock().await;
    arena.regions.update_active(&chunks([0]), &[]);
    wait_until("a tick that waits", || probe.running.load(Ordering::SeqCst))?;

    // Two calls at once must not end the world twice.
    let (first, second) = tokio::join!(server.unload_world("arena"), server.unload_world("arena"));
    first.and(second)?;
    // The rest of the tick.
    arena.remove_entity(killed.as_ref());
    let born = spawn();
    drop(gate);
    wait_until("the end of the world", || {
        let worlds = server.worlds.load();
        !worlds.iter().any(|world| Arc::ptr_eq(world, &arena))
    })?;
    sleep(Duration::from_millis(200));
    assert_eq!(unloads.0.load(Ordering::SeqCst), 1);

    let arena = create()?;
    let cows = arena.activate_entity_chunk(&arena.level.get_entity_chunk(chunk).await);
    let cows = cows.ok_or("already active")?;
    let cows: Vec<_> = cows.iter().map(|cow| uuid(cow.as_ref())).collect();
    assert_eq!(cows, [uuid(born.as_ref())]);
    server.stop_regions();
    Ok(())
}

#[derive(Default)]
struct Unloads(AtomicU64);

impl EventRoHandler<WorldUnloadEvent> for Unloads {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a WorldUnloadEvent,
    ) -> BoxFuture<'a, ()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}

async fn server_with_whole_worlds(
    folder: &tempfile::TempDir,
    enabled: bool,
    whole_worlds: &[&str],
) -> Result<Arc<Server>, Box<dyn std::error::Error>> {
    let server = test_support::server_with(folder, |config| {
        config.region_threading = RegionThreadingConfig {
            enabled,
            threads: 1,
            whole_worlds: whole_worlds.iter().map(ToString::to_string).collect(),
        };
    });
    let server = server.await?;
    server.start_regions()?;
    Ok(server)
}

/// Adds a probe to a chunk that ticks without players or a region update by hand.
fn add_forced_probe(world: &Arc<World>, chunk_x: i32) -> Arc<Probe> {
    let probe = Probe::add(world, chunk_x, Duration::from_millis(1));
    let mut forced = world
        .forced_chunks
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    forced.insert(Vector2::new(chunk_x, 0));
    probe
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_world_ticks_on_its_own_thread() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, true, &["minecraft:SPAWN"]).await?;
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let blocked = Probe::add(&overworld, 0, Duration::ZERO);
    let gate = blocked.gate.lock().await;
    overworld.regions.update_active(&chunks([0]), &[]);
    wait_until("the only region thread to hang", || {
        blocked.running.load(Ordering::SeqCst)
    })?;

    let create = || server.create_world("spawn".into(), Dimension::OVERWORLD);
    let spawn = create()?;
    let probes = [0, 1000].map(|x| add_forced_probe(&spawn, x));
    let age = spawn.get_world_age();
    for _ in 0..20 {
        server.tick_worlds();
        sleep(Duration::from_millis(10));
    }
    wait_until("ticks far apart", || {
        probes.iter().all(|probe| probe.ticks() > 5)
    })?;
    for probe in &probes {
        assert_eq!(probe.threads(), ["World-spawn"]);
        assert!(!probe.overlapped.load(Ordering::SeqCst));
    }
    assert!(spawn.get_world_age() > age, "the time stands still");
    assert_eq!(server.region_load(Duration::from_secs(5)).threads, 2);

    server.unload_world("spawn").await?;
    let ticks = probes[0].ticks();
    sleep(Duration::from_millis(150));
    assert_eq!(probes[0].ticks(), ticks);
    let probe = add_forced_probe(&create()?, 0);
    wait_until("the next world of that name", || probe.ticks() > 0)?;

    drop(gate);
    server.stop_regions();
    let ticks = probe.ticks();
    sleep(Duration::from_millis(150));
    assert_eq!(probe.ticks(), ticks);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_world_needs_no_region_threading() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, false, &["spawn"]).await?;
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let spawn = server.create_world("spawn".into(), Dimension::OVERWORLD)?;
    let [shared, own] = [&overworld, &spawn].map(|world| add_forced_probe(world, 0));
    wait_until("the spawn to tick itself", || own.ticks() > 3)?;
    assert_eq!(shared.ticks(), 0);
    server.tick();
    assert_eq!(shared.ticks(), 1);
    assert_eq!(server.region_load(Duration::from_secs(5)).threads, 2);
    server.stop_regions();
    let ticks = own.ticks();
    server.tick();
    assert_eq!(own.ticks(), ticks);
    assert_eq!(own.threads(), ["World-spawn"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worlds_go_by_their_folder_and_their_key() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let spawn = server.try_create_world_with_seed("Spawn".into(), Dimension::OVERWORLD, None)?;
    let main_folder = overworld.get_world_name().to_owned();
    let nether = server.try_create_world_with_seed(main_folder, Dimension::THE_NETHER, None)?;
    let names = |world: &World| {
        let folder = overworld.get_world_name();
        ["overworld", folder, "Minecraft:The_Nether ", "spawn"]
            .map(|name| is_called(world, &plain_name(name)))
    };
    assert_eq!(names(&overworld), [true, true, false, false]);
    assert_eq!(names(&nether), [false, false, true, false]);
    assert_eq!(names(&spawn), [false, false, false, true]);
    Ok(())
}

/// The next tick would send its older changes after these.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_its_own_thread_sends_the_block_changes_of_a_whole_world() {
    let folder = tempfile::tempdir().unwrap();
    let world = test_support::world(&folder);
    let root = &world.regions.root;
    let waiting = || root.take(|mail| mail.block_changes.len());
    world.regions.whole.store(true, Ordering::SeqCst);
    world.register_block_change(BlockPos::ZERO, BlockStateId::AIR);
    world.flush_block_updates();
    assert_eq!(waiting(), 1);
    let _scope = RegionScope::enter(&world, root);
    world.flush_block_updates();
    assert_eq!(waiting(), 0);
}

struct FailingTick;

impl EventRoHandler<ServerTickStartEvent> for FailingTick {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a ServerTickStartEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async { assert!(event.tick < 0, "a server tick that fails") })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_region_ticks_on_after_a_panic_in_the_server_tick() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    server.start_regions()?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let probe = Probe::add(&world, 0, Duration::ZERO);
    world.regions.update_active(&chunks([0]), &[]);
    wait_until("a tick", || probe.ticks() > 0)?;

    server
        .plugin_manager
        .register_nonblocking::<ServerTickStartEvent, _>(
            Arc::new(FailingTick),
            EventPriority::Normal,
            None,
        );
    Ticker::spawn(server.clone())?;
    server.shutdown().await;
    let ticks = probe.ticks();
    sleep(Duration::from_millis(200));
    assert_eq!(probe.ticks(), ticks);
    Ok(())
}

/// Looks for ticks of the probe while the server broadcasts something.
struct Watch {
    probe: Arc<Probe>,
    broadcasts: AtomicU64,
    ticked: AtomicBool,
}

impl EventRoHandler<ServerBroadcastEvent> for Watch {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a ServerBroadcastEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let ticks = self.probe.ticks();
            tokio::time::sleep(Duration::from_millis(200)).await;
            if self.probe.running.load(Ordering::SeqCst) || self.probe.ticks() != ticks {
                self.ticked.store(true, Ordering::SeqCst);
            }
            self.broadcasts.fetch_add(1, Ordering::SeqCst);
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_region_ticks_during_a_datapack_function() -> TestResult {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("datapacks/test/data");
    for (file, content) in [
        ("../pack.mcmeta", r#"{"pack":{"description":""}}"#),
        ("test/function/say.mcfunction", "say hi"),
        (
            "minecraft/tags/function/tick.json",
            r#"{"values":["test:say"]}"#,
        ),
    ] {
        let path = data.join(file);
        std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        std::fs::write(path, content)?;
    }
    let server = test_support::server(&folder).await?;
    server.datapack_manager.load_all(
        folder.path(),
        &["file/test".to_owned()],
        &server.recipe_manager,
    );
    server.start_regions()?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let watch = Arc::new(Watch {
        probe: Probe::add(&world, 0, Duration::from_millis(10)),
        broadcasts: AtomicU64::new(0),
        ticked: AtomicBool::new(false),
    });
    world.regions.update_active(&chunks([0]), &[]);
    wait_until("a tick", || watch.probe.ticks() > 0)?;
    server
        .plugin_manager
        .register_nonblocking::<ServerBroadcastEvent, _>(
            watch.clone(),
            EventPriority::Normal,
            None,
        );

    let id = "test:say".to_owned();
    server
        .scheduled_functions
        .schedule(id.clone(), 0, id, false, false);
    server.tick_worlds();
    assert_eq!(watch.broadcasts.load(Ordering::SeqCst), 2);
    assert!(!watch.ticked.load(Ordering::SeqCst));
    let ticks = watch.probe.ticks();
    wait_until("the regions to go on", || watch.probe.ticks() > ticks)?;
    server.stop_regions();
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

/// A world with regions that only tick by hand.
fn unscheduled_world(folder: &tempfile::TempDir) -> Arc<World> {
    let world = test_support::world(folder);
    attach_idle_regions(&world);
    world
}

/// The new owner may have sent changes of the chunk, which the old one didn't count.
#[tokio::test]
async fn a_chunk_that_changes_its_region_on_the_way_is_sent_again() -> TestResult {
    let folder = tempfile::tempdir()?;
    let world = unscheduled_world(&folder);
    let regionizer = world.regions.regionizer().ok_or("no regions")?;
    let owner = || regionizer.region_at(0, 0).ok_or("no owner");
    let viewer = RegionState::new(u64::MAX, 0, 0);
    let on_the_way = || {
        let chunk = PreparedChunk {
            position: Vector2::new(0, 0),
            chunk: ChunkData::empty_sync(0, 0),
        };
        let foreign = world.foreign_flushes(&viewer, &[chunk]).pop();
        foreign.ok_or("not foreign")
    };

    world.regions.update_active(&chunks([0, 40, 56, 72]), &[]);
    let small = owner()?;
    assert!(regionizer.try_start_tick(&small));
    let bridge = chunks((8..40).step_by(8));
    world.regions.update_active(&bridge, &[]);
    let chunk = on_the_way()?;
    assert!(!chunk.flushed(&world));
    regionizer.finish_tick(&small);
    assert!(!small.is_alive());
    assert!(chunk.flushed(&world), "merged");

    world.regions.update_active(&[], &bridge);
    let large = owner()?;
    let chunk = on_the_way()?;
    assert!(!chunk.flushed(&world));
    for _ in 0..RegionizerConfig::default().split_interval {
        assert!(regionizer.try_start_tick(&large));
        regionizer.finish_tick(&large);
    }
    assert_ne!(owner()?.id, large.id);
    assert!(chunk.flushed(&world), "split");
    Ok(())
}

/// Every piece of mail ends in exactly one mailbox, whatever happens to the regions meanwhile.
#[tokio::test]
async fn no_mail_gets_lost_or_doubled() -> TestResult {
    const PER_THREAD: i32 = 20_000;
    let folder = tempfile::tempdir()?;
    let world = unscheduled_world(&folder);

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

/// Fires an event in its tick, so to speak: hands a job to the only thread of the plugins.
struct Caller {
    position: BlockPos,
    job: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    finished: AtomicBool,
}

impl BlockEntity for Caller {
    fn write_nbt(&self, _nbt: &mut NbtCompound) {}

    fn from_nbt(_nbt: &NbtCompound, position: BlockPos) -> Self {
        Self {
            position,
            job: Mutex::default(),
            finished: AtomicBool::new(false),
        }
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        let (Some(job), Some(server)) = (lock(&self.job).take(), world.server.upgrade()) else {
            return;
        };
        let done = server.gate.parked(|| std::thread::spawn(job).join());
        self.finished.store(done.is_ok(), Ordering::SeqCst);
    }

    fn resource_location(&self) -> &'static str {
        "minecraft:caller"
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// What a plugin may do in an event of a region while nothing else ticks: load chunks, make and
/// unload worlds, let regions come up. And the server can stop although nothing may tick.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_stops_all_other_ticks() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, true, &["spawn"]).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let spawn = server.create_world("spawn".into(), Dimension::OVERWORLD)?;
    let caller = Arc::new(Caller::from_nbt(
        &NbtCompound::new(),
        BlockPos::new(0, 64, 0),
    ));
    drop(Probe::add(&world, 0, Duration::ZERO));
    world.add_block_entity(caller.clone());
    let probes = [
        Probe::add(&world, 100, Duration::from_millis(2)),
        add_forced_probe(&spawn, 0),
    ];
    world.regions.update_active(&chunks([0, 100]), &[]);
    let of_ticker = server.clone();
    let ticker = std::thread::spawn(move || Ticker::run(&of_ticker));
    let ticks = {
        let server = server.clone();
        move || {
            let server_ticks = u64::from(server.tick_count.load(Ordering::SeqCst).cast_unsigned());
            [server_ticks, probes[0].ticks(), probes[1].ticks()]
        }
    };
    wait_until("ticks", || ticks().iter().all(|ticks| *ticks > 2))?;

    let runtime = tokio::runtime::Handle::current();
    let (plugin, of_job, ticks_in_job) = (server.clone(), world.clone(), ticks.clone());
    let born = Probe::add(&world, 200, Duration::ZERO);
    let of_born = born.clone();
    *lock(&caller.job) = Some(Box::new(move || {
        // Making a world spawns tasks.
        let _runtime = runtime.enter();
        pumpkin_region::gate::serve_ticks();
        let stopped = plugin.stop_others().unwrap();
        let before = ticks_in_job();
        of_job.regions.update_active(&chunks([200, 104]), &[]);
        let loaded = runtime.block_on(async {
            let far = Vector2::new(1000, 1000);
            let chunk = of_job
                .level
                .try_get_or_fetch_chunk(far, |chunk| (chunk.x, chunk.z));
            tokio::time::timeout(Duration::from_secs(60), chunk).await
        });
        assert_eq!(loaded.unwrap(), Some((1000, 1000)));
        plugin
            .create_world("arena".into(), Dimension::OVERWORLD)
            .unwrap();
        for name in ["arena", "spawn"] {
            runtime.block_on(plugin.unload_world(name)).unwrap();
            assert!(plugin.get_world_by_name(name).is_none());
        }
        assert_eq!(ticks_in_job(), before);
        assert_eq!(of_born.ticks(), 0);
        drop(stopped);
    }));
    wait_until("the end of the job", || {
        caller.finished.load(Ordering::SeqCst)
    })?;
    let before = ticks();
    wait_until("ticks after the job", || {
        let now = ticks();
        now[0] > before[0] + 2 && now[1] > before[1] + 2 && born.ticks() > 2
    })?;

    let _stopped = server.stop_others()?;
    // Longer than a tick, so the server waits at the gate.
    sleep(Duration::from_millis(200));
    server.stop_token.cancel();
    wait_until("the end of all ticks", || ticker.is_finished())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_ticks_in_order_stays_on_one_thread() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, false, &[]).await?;
    let spawn = server.create_world("spawn".into(), Dimension::OVERWORLD)?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let probes: Vec<_> = [&spawn, &world]
        .into_iter()
        // As many as a helper would take some of.
        .flat_map(|world| (0..80).map(|x| add_forced_probe(world, x)))
        .collect();
    server.tick_in_order();
    let thread = std::thread::Builder::new().name("Only".into());
    let done = thread.spawn(move || (0..3).for_each(|_| server.tick()))?;
    done.join().map_err(|_| "a tick panicked")?;
    for probe in probes {
        assert_eq!(probe.threads(), ["Only"]);
    }
    Ok(())
}
