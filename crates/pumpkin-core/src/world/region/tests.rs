use std::{
    collections::BTreeSet,
    thread::sleep,
    time::{Duration, Instant},
};

use pumpkin_config::{performance::EntityLimitsConfig, region_threading::RegionThreadingConfig};
use pumpkin_data::{
    Block, BlockDirection, damage::DamageType, data_component_impl::EquipmentSlot,
    dimension::Dimension, enchantment::Enchantment, entity::EntityType, item::Item,
    item_stack::ItemStack, packet::CURRENT_MC_VERSION,
};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::{
    MultiVersionJavaPacket, RawPacket, java::server::play::SChatCommand, ser::NetworkWriteExt,
};
use pumpkin_region::{RegionHooks, RegionizerConfig};
use pumpkin_util::{math::vector3::Vector3, permission::PermissionLvl};
use pumpkin_world::world::BlockFlags;
use rand::{RngExt, SeedableRng, rngs::SmallRng};
use tokio::sync::oneshot::error::TryRecvError;

use super::{
    threads::{RegionThreads, is_called, plain_name},
    *,
};
use crate::{
    block::entities::{BlockEntity, trial_spawner::TrialSpawnerBlockEntity},
    command::CommandSender,
    enchantment::EnchantmentHelper,
    entity::{
        Entity, EntityBase,
        ai::test_support,
        passive::cow::CowEntity,
        projectile::{ProjectileHit, ThrownItemEntity, ender_pearl::EnderPearlEntity},
        r#type::from_type,
    },
    plugin::{
        BoxFuture, EventRoHandler, EventRwHandler,
        api::events::{
            EventPriority,
            player::player_command_preprocess::PlayerCommandPreprocessEvent,
            player::player_teleport::TeleportCause,
            server::{
                server_broadcast::ServerBroadcastEvent, server_tick_start::ServerTickStartEvent,
            },
            world::{world_init::WorldInitEvent, world_load::WorldUnloadEvent},
        },
    },
    server::{Server, ticker::Ticker},
    world::{
        portal::{NetherPortal, PortalProcessor, PortalType, TeleportTransition, end::EndPortal},
        tests::set_test_ticket,
    },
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

    /// Adds it to a loaded chunk, with the block that [`BlockEntity::resource_location`] belongs to.
    fn install(self: &Arc<Self>, world: &Arc<World>) {
        let bell = Block::BELL.default_state.id;
        world.write_block_state_if(&self.position, bell, |_| true);
        world.add_block_entity(self.clone());
    }

    fn add(world: &Arc<World>, chunk_x: i32, delay: Duration) -> Arc<Self> {
        let probe = Arc::new(Self::new(BlockPos::new(chunk_x * 16, 64, 0), delay));
        let chunk = Vector2::new(chunk_x, 0);
        world
            .level
            .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk_x, 0));
        probe.install(world);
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
        // Making a chunk takes long in a debug build while other tests run.
        if start.elapsed() > Duration::from_secs(180) {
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
    assert_eq!(server.name_of_world(&arena), "arena the_nether");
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
    server.wait_for_unload("arena", &nether).await;
    let arena = create()?;

    // Nobody waits for the end of this one.
    let begun = async {
        while !arena.is_unloading() {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        () = begun => {}
        ended = server.unload_world("arena") => ended?,
    }
    server.wait_for_unload("arena", &nether).await;
    assert!(!Arc::ptr_eq(&create()?, &arena));
    server.stop_regions();
    Ok(())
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

    let create = || server.try_create_world_with_seed("spawn".into(), Dimension::OVERWORLD, None);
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
    // Of a server tick that hung. The spawn ticked meanwhile and counts for itself.
    server.age_worlds(50);
    let dropped = |world: &World| world.regions.dropped_ticks.load(Ordering::Relaxed);
    assert_eq!((dropped(&overworld), dropped(&spawn)), (50, 0));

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
    let spawn = server.try_create_world_with_seed("spawn".into(), Dimension::OVERWORLD, None)?;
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

/// The next tick would send its older changes after these, and may be busy with a chunk that
/// stops being active.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_its_own_thread_works_ahead_for_a_whole_world() {
    let folder = tempfile::tempdir().unwrap();
    let world = test_support::world(&folder);
    let root = &world.regions.root;
    let waiting = || root.take(|mail| mail.block_changes.len());
    world.regions.whole.store(true, Ordering::SeqCst);
    world.register_block_change(BlockPos::ZERO, BlockStateId::AIR);
    world.flush_block_updates();
    assert_eq!(waiting(), 1);
    let active = || world.active_chunks_of(root).len();
    lock(&world.forced_chunks).insert(Vector2::new(0, 0));
    world.update_active_chunks();
    assert_eq!(active(), 0);
    let _scope = RegionScope::enter(&world, root);
    world.flush_block_updates();
    assert_eq!(waiting(), 0);
    world.update_active_chunks();
    assert_eq!(active(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unloaded_world_keeps_what_its_last_tick_did() -> TestResult {
    unload_during_a_tick(&[]).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unloaded_whole_world_keeps_what_its_last_tick_did() -> TestResult {
    unload_during_a_tick(&["arena"]).await
}

async fn unload_during_a_tick(whole_worlds: &[&str]) -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, true, whole_worlds).await?;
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
    if arena.regions.is_whole() {
        lock(&arena.forced_chunks).insert(chunk);
    } else {
        arena.regions.update_active(&chunks([0]), &[]);
    }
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

/// What the server still lets happen to a world while its unload handlers run.
struct LateVisitor {
    cow: Arc<dyn EntityBase>,
    found: AtomicBool,
    entered: AtomicBool,
    ticked: AtomicBool,
}

impl EventRoHandler<WorldUnloadEvent> for LateVisitor {
    fn handle<'a>(
        &'a self,
        server: &'a Arc<Server>,
        event: &'a WorldUnloadEvent,
    ) -> BoxFuture<'a, ()> {
        let created = server.create_world("arena".into(), Dimension::OVERWORLD);
        let found = created.is_ok() || server.get_world_by_name("arena").is_some();
        self.found.store(found, Ordering::SeqCst);
        let cow = self.cow.get_entity();
        let entered = cow.teleport_and_return(
            Vector3::new(8.5, 64.0, 8.5),
            None,
            None,
            &event.world,
            TeleportCause::Unknown,
        );
        let joined = test_support::java_sound_recipient(server, &event.world, "Late");
        let entered = entered.is_some() || joined.is_ok();
        self.entered.store(entered, Ordering::SeqCst);
        let before = event.world.get_world_age();
        event.world.tick(server);
        let ticked = event.world.get_world_age() != before;
        self.ticked.store(ticked, Ordering::SeqCst);
        Box::pin(async {})
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_enters_a_world_that_ends_at_once() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let arena = server.create_world("arena".into(), Dimension::OVERWORLD)?;
    let cow = cow(&overworld, 0);
    overworld.spawn_entity_non_save(cow.clone());
    let visitor = Arc::new(LateVisitor {
        cow,
        found: AtomicBool::new(false),
        entered: AtomicBool::new(false),
        ticked: AtomicBool::new(false),
    });
    server
        .plugin_manager
        .register_nonblocking::<WorldUnloadEvent, _>(visitor.clone(), EventPriority::Normal, None);

    let on_the_way = arena.let_in();
    assert!(server.unload_world("arena").await.is_err());
    drop(on_the_way);
    server.unload_world("arena").await?;
    assert!(arena.let_in().is_none());
    assert!(!visitor.found.load(Ordering::SeqCst));
    assert!(!visitor.entered.load(Ordering::SeqCst));
    assert!(!visitor.ticked.load(Ordering::SeqCst), "nothing saves it");
    assert_eq!(overworld.entities.load().len(), 1);
    server.create_world("arena".into(), Dimension::OVERWORLD)?;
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

fn command(command: &str) -> RawPacket {
    let mut payload = Vec::new();
    payload.write_string(command).unwrap();
    RawPacket {
        id: SChatCommand::to_id(CURRENT_MC_VERSION),
        payload: payload.into(),
    }
}

/// Remembers the threads that player commands start on. The first one brings the player into the
/// arena, with another command waiting.
#[derive(Default)]
struct CommandThreads(Mutex<Vec<String>>);

impl EventRwHandler<PlayerCommandPreprocessEvent> for CommandThreads {
    fn handle<'a>(
        &'a self,
        server: &'a Arc<Server>,
        event: &'a mut PlayerCommandPreprocessEvent,
    ) -> BoxFuture<'a, ()> {
        let name = std::thread::current().name().unwrap_or_default().to_owned();
        lock(&self.0).push(name);
        let arena = server.get_world_by_name("arena");
        Box::pin(async move {
            if let Some(arena) = arena
                && !Arc::ptr_eq(&arena, &event.player.world())
            {
                assert!(event.player.queue_inbound(command("list")));
                let _ = arena.add_player(&event.player);
                event.player.get_entity().set_world(arena);
            }
        })
    }
}

/// The age of a new world after the event took a while, whether the server knew the world and
/// whether somebody could come. Refuses the world in the next event if it is told to.
#[derive(Default)]
struct SlowInit(Mutex<Option<(i64, bool, bool)>>, AtomicBool);

impl EventRwHandler<WorldInitEvent> for SlowInit {
    fn handle<'a>(
        &'a self,
        server: &'a Arc<Server>,
        event: &'a mut WorldInitEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let known = server.get_world_by_name("arena").is_some();
            let can_enter = event.world.let_in().is_some();
            *lock(&self.0) = Some((event.world.get_world_age(), known, can_enter));
            if self.1.swap(false, Ordering::SeqCst) {
                event.problem = Some("nobody protects it".to_owned());
            }
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_world_opens_after_its_init_event() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, false, &["arena"]).await?;
    let init = Arc::new(SlowInit::default());
    server
        .plugin_manager
        .register_blocking::<WorldInitEvent, _>(init.clone(), EventPriority::Normal, None);
    let create = || server.create_world("arena".into(), Dimension::OVERWORLD);
    init.1.store(true, Ordering::SeqCst);
    assert_eq!(create().err().as_deref(), Some("nobody protects it"));
    wait_until("goes", || {
        server.get_world_by_name("arena").is_none() && server.worlds.load().len() == 1
    })?;
    let arena = create()?;
    assert_eq!(*lock(&init.0), Some((0, true, false)));
    assert!(arena.let_in().is_some());
    wait_until("ticks", || arena.get_world_age() > 0)?;
    server.stop_regions();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_run_in_the_tick_of_the_player() -> TestResult {
    for (whole_worlds, expected) in [
        (&["spawn", "arena"][..], ["World-spawn", "World-arena"]),
        (&[], ["Region-Ticker-0"; 2]),
    ] {
        let folder = tempfile::tempdir()?;
        let server = server_with_whole_worlds(&folder, true, whole_worlds).await?;
        let threads = Arc::new(CommandThreads::default());
        server
            .plugin_manager
            .register_blocking::<PlayerCommandPreprocessEvent, _>(
                threads.clone(),
                EventPriority::Normal,
                None,
            );
        let create =
            |name: &str| server.try_create_world_with_seed(name.into(), Dimension::OVERWORLD, None);
        let (spawn, arena) = (create("spawn")?, create("arena")?);
        let (player, _peer) = test_support::java_sound_recipient(&server, &spawn, "Resident")?;
        let chunk = player.get_entity().chunk_pos.load();
        for world in [&spawn, &arena] {
            world.regions.update_active(&[chunk], &[]);
        }
        assert!(player.queue_inbound(command("list")));
        wait_until("both commands", || lock(&threads.0).len() == 2)?;
        assert_eq!(*lock(&threads.0), expected);
        server.stop_regions();
    }
    Ok(())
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
async fn no_region_ticks_while_the_server_tick_runs_commands() -> TestResult {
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
    let source = CommandSender::Console.into_source(&server);
    let mut ran = server.queue_command(source, "say hi".into());
    assert_eq!(ran.try_recv(), Err(TryRecvError::Empty));
    server.tick();
    assert_eq!(ran.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(watch.broadcasts.load(Ordering::SeqCst), 3);
    assert!(!watch.ticked.load(Ordering::SeqCst));
    let ticks = watch.probe.ticks();
    wait_until("the regions to go on", || watch.probe.ticks() > ticks)?;

    // A tick that hangs: the command fails, and the functions wait for the next server tick.
    let hang = watch.probe.gate.lock().await;
    // One that was past the gate already still ends.
    tokio::time::sleep(Duration::from_millis(100)).await;
    wait_until("a tick", || watch.probe.running.load(Ordering::SeqCst))?;
    let id = "test:say".to_owned();
    server
        .scheduled_functions
        .schedule(id.clone(), 0, id, false, false);
    let source = CommandSender::Console.into_source(&server);
    let mut ran = server.queue_command(source, "say hi".into());
    server.tick();
    assert_eq!(ran.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(watch.broadcasts.load(Ordering::SeqCst), 3);
    let ticks = watch.probe.ticks();
    drop(hang);
    wait_until("the end of the tick", || watch.probe.ticks() > ticks + 1)?;
    server.tick();
    assert_eq!(watch.broadcasts.load(Ordering::SeqCst), 5);
    server.stop_regions();
    Ok(())
}

/// The ticks of the probe that its chunk has on record.
fn saved_ticks(chunk: &ChunkData, probe: &Probe) -> Option<u64> {
    let saved = chunk.pending_block_entities.lock().unwrap();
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

    let gate = probe.gate.lock().await;
    *world.active_chunks.write().map_err(|_| "poisoned")? =
        Arc::new(std::iter::once(pos).collect());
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
    drop(gate);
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
    probe.install(&world);
    let chunk = world.level.read_chunk_sync(&near, Arc::clone);
    let chunk = chunk.ok_or("the chunk is not loaded")?;
    let unload = || {
        world.level.should_unload.store(true, Ordering::Relaxed);
        world.level.level_channel.notify();
    };

    let gate = probe.gate.lock().await;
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
    drop(gate);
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

/// The server tick waits for the regions then, and the regions for the plugin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugins_can_stop_the_ticks_of_a_sprint() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with_whole_worlds(&folder, true, &["spawn"]).await?;
    let manager = &server.tick_rate_manager;
    manager.set_frozen(&server, true);
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let spawn = server.create_world("spawn".into(), Dimension::OVERWORLD)?;
    drop(Probe::add(&world, 0, Duration::from_millis(50)));
    let ages = || [&world, &spawn].map(|world| world.shared_world_age());

    with_ticker(&server, || {
        wait_until("the freeze", || !manager.runs_normally())?;
        world.regions.update_active(&chunks([0]), &[]);
        sleep(Duration::from_millis(200));
        let [start, of_spawn] = ages();
        manager.request_game_to_sprint(&server, 20);
        for _ in 0..5 {
            drop(server.stop_others()?);
            sleep(Duration::from_millis(60));
        }
        wait_until("the freeze after it", || manager.is_frozen())?;
        sleep(Duration::from_millis(200));
        assert_eq!(ages(), [start + 20, of_spawn + 20]);
        Ok(())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_world_runs_the_ticks_of_a_step_and_a_sprint_once() -> TestResult {
    for enabled in [true, false] {
        let folder = tempfile::tempdir()?;
        let server = server_with_whole_worlds(&folder, enabled, &["spawn"]).await?;
        let manager = &server.tick_rate_manager;
        manager.set_frozen(&server, true);
        with_ticker(&server, || {
            wait_until("the freeze", || !manager.runs_normally())?;
            // Not for a world that comes later.
            assert!(manager.step_game_if_paused(&server, 2));
            wait_until("the first steps", || manager.counted_ticks() == 2)?;
            let spawn =
                server.try_create_world_with_seed("spawn".into(), Dimension::OVERWORLD, None)?;
            let probe = add_forced_probe(&spawn, 0);
            let ticks = || (probe.ticks(), spawn.shared_world_age());
            sleep(Duration::from_millis(200));
            assert_eq!(ticks(), (0, 0));

            assert!(manager.step_game_if_paused(&server, 3));
            wait_until("three steps", || ticks() == (3, 3))?;
            manager.request_game_to_sprint(&server, 20);
            wait_until("the sprint", || ticks() == (23, 23))?;
            wait_until("the freeze after it", || manager.is_frozen())?;
            sleep(Duration::from_millis(200));
            assert_eq!(ticks(), (23, 23));
            Ok(())
        })?;
    }
    Ok(())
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

/// Nothing ticked meanwhile, so no world may age.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worlds_do_not_age_while_a_plugin_stops_them() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    server.start_regions()?;
    with_ticker(&server, || {
        wait_until("ticks", || world.shared_world_age() > 2)?;
        let stopped = server.stop_others()?;
        let age = world.shared_world_age();
        sleep(Duration::from_millis(2500));
        drop(stopped);
        wait_until("the next ticks", || world.shared_world_age() > age + 2)?;
        assert!(world.shared_world_age() < age + 30);
        Ok(())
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

/// Lets the world have regions, which nothing ticks.
fn attach_idle_regions(world: &World) {
    let hooks = Arc::new(RootInherits(world.regions.root.clone()));
    let new_state = |id| RegionCell(Arc::new(RegionState::new(id, 0, 0)));
    let regionizer = Regionizer::new(RegionizerConfig::default(), hooks, new_state);
    assert!(world.regions.threaded.set(regionizer).is_ok());
}

/// Splits the world into regions that only tick when the test does it for them.
fn split_by_hand(world: &Arc<World>, active: &[Vector2<i32>]) {
    attach_idle_regions(world);
    for &chunk in active {
        world
            .level
            .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
    }
    world.regions.update_active(active, &[]);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everyone_belongs_to_the_region_of_their_chunk() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    attach_idle_regions(&world);
    world.regions.update_active(&chunks([0, 100]), &[]);
    // The last chunk belongs to no region, so to the root.
    let positions = chunks([0, 100, 1000]);
    let owners = [
        world.region_at(positions[0]),
        world.region_at(positions[1]),
        world.regions.root.clone(),
    ];
    let mut ids = Vec::new();
    let mut peers = Vec::new();
    for chunk in &positions {
        let pos = Vector3::new(f64::from(chunk.x * 16 + 8), 64.0, 8.0);
        let (player, peer) = test_support::java_sound_recipient(&server, &world, "Resident")?;
        player.get_entity().set_pos(pos);
        let cow = from_type(&EntityType::COW, pos, &world, Uuid::new_v4());
        assert!(world.add_entity_silent(cow.clone()));
        ids.push((player.entity_id(), cow.get_entity().entity_id));
        peers.push(peer);
    }

    let check = |place: &str| {
        for (region, id) in owners.iter().zip(&ids) {
            for (chunk, owner) in positions.iter().zip(&owners) {
                assert_eq!(world.owns(region, *chunk), owner.id == region.id, "{place}");
            }
            let players = world.players_of(region);
            let players: Vec<_> = players.iter().map(|player| player.entity_id()).collect();
            assert_eq!(players, [id.0], "{place}");
            let entities = world.entities_of(region);
            let entities: Vec<_> = entities
                .iter()
                .map(|cow| cow.get_entity().entity_id)
                .collect();
            assert_eq!(entities, [id.1], "{place}");
        }
    };
    check("before the first tick");
    for region in world.regions.regionizer().ok_or("no regions")?.regions() {
        world.regions.refresh(&region);
    }
    check("outside of the regions");
    let scope = RegionScope::enter(&world, &owners[0]);
    check("inside of a region");
    drop(scope);
    drop(peers);
    server.shutdown().await;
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
    left.start_world_age(RegionTurn::Free, 1000);
    right.start_world_age(RegionTurn::Free, 1040);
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

/// The same for a pearl of another world, or one that a command moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pearl_leaves_its_owner_to_his_whole_world() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    world.regions.whole.store(true, Ordering::SeqCst);
    let start = Vector3::new(8.5, 64.0, 8.5);
    let target = Vector3::new(40.5, 64.0, 8.5);
    let (owner, _peer) = test_support::java_sound_recipient(&server, &world, "Thrower")?;
    owner.set_client_loaded(true);
    owner.get_entity().set_pos(start);
    let pearl = Entity::new(world.clone(), target, &EntityType::ENDER_PEARL);
    let pearl = EnderPearlEntity {
        thrown: ThrownItemEntity::owned(pearl, owner.get_entity(), 0.0),
    };
    pearl.on_hit(ProjectileHit::Block {
        pos: BlockPos::floored_v(target),
        face: BlockDirection::Up,
        hit_pos: target,
        normal: Vector3::new(0.0, 1.0, 0.0),
        world_border: false,
    });
    assert_eq!(owner.position(), start);
    let root = &world.regions.root;
    let _scope = RegionScope::enter(&world, root);
    world.apply_remote_effects(root);
    assert_eq!(owner.position(), target);
    assert!(owner.living_entity.health.load() < 20.0);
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

/// A world that is `whole` or split, without threads that tick it.
fn own_by_hand(world: &Arc<World>, whole: bool, active: &[Vector2<i32>]) {
    if whole {
        for &chunk in active {
            world
                .level
                .insert_loaded_chunk(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
        }
        world.regions.whole.store(true, Ordering::Release);
    } else {
        split_by_hand(world, active);
    }
}

#[tokio::test]
async fn the_region_of_the_exit_builds_one_nether_portal_for_two_travellers() -> TestResult {
    let folders = [tempfile::tempdir()?, tempfile::tempdir()?];
    let overworld = test_support::world(&folders[0]);
    let nether = test_support::world_in_dimension(&folders[1], Dimension::THE_NETHER.clone());
    let around: Vec<_> = (-1..=1)
        .flat_map(|x| (-1..=1).map(move |z| Vector2::new(x, z)))
        .collect();
    split_by_hand(&nether, &around);
    let exit = BlockPos::new(8, 64, 8);
    let portal = || NetherPortal::closest_portal(&nether, exit).is_some();
    // The second one alone would get a portal beside the first.
    for x in [68.5, 100.5] {
        let start = Vector3::new(x, 64.0, 68.5);
        let cow = from_type(&EntityType::COW, start, &overworld, Uuid::new_v4());
        assert!(overworld.add_entity_silent(cow.clone()));
        let destination = PortalType::Nether
            .get_portal_destination(
                &overworld,
                nether.clone(),
                cow.as_ref(),
                BlockPos::floored_v(start),
                None,
                None,
            )
            .await;
        assert!(destination.is_none());
        assert!(!portal());
    }

    let owner = nether.region_at(exit.chunk_position());
    let scope = RegionScope::enter(&nether, &owner);
    nether.drain_pending_portal_teleports(&owner);
    drop(scope);
    assert!(portal());
    let blocks = lock(&nether.portal_poi).get_in_square(exit, 16, None);
    assert_eq!(blocks.len(), 6);
    let back = overworld
        .regions
        .root
        .take(|mail| mail.portal_teleports.len());
    assert_eq!(back, 2);
    overworld.level.shutdown().await;
    nether.level.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_region_of_the_end_platform_builds_it() -> TestResult {
    for whole in [false, true] {
        end_platform_waits_for_its_region(whole).await?;
    }
    Ok(())
}

async fn end_platform_waits_for_its_region(whole: bool) -> TestResult {
    let folders = [tempfile::tempdir()?, tempfile::tempdir()?];
    let overworld = test_support::world(&folders[0]);
    let end = test_support::world_in_dimension(&folders[1], Dimension::THE_END.clone());
    let spawn = EndPortal::END_SPAWN_POINT;
    own_by_hand(&end, whole, &EndPortal::platform_chunks());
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
    let scope = RegionScope::enter(&world, &home);
    world.apply_remote_effects(&home);
    drop(scope);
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

/// What a plugin may change without stopping the others.
#[tokio::test]
async fn a_tick_only_owns_what_nobody_else_ticks() -> TestResult {
    let folders = [tempfile::tempdir()?, tempfile::tempdir()?];
    let split = test_support::world(&folders[0]);
    let other = test_support::world(&folders[1]);
    split_by_hand(&split, &chunks([0, 100]));
    let [near, far, idle] = [0, 100, 50].map(|x| Some(Vector2::new(x, 0)));
    let owned = || {
        [
            split.is_ticked_here(near),
            split.is_ticked_here(far),
            split.is_ticked_here(idle),
            split.is_ticked_here(None),
            other.is_ticked_here(near),
            other.is_ticked_here(None),
        ]
    };

    assert_eq!(owned(), [false; 6], "a login");
    let region = split.enter_region_at(near);
    assert_eq!(owned(), [true, false, false, false, false, false]);
    drop(region);

    super::mark_server_tick_thread();
    assert_eq!(owned(), [false, false, true, false, true, true]);
    other.regions.whole.store(true, Ordering::SeqCst);
    assert_eq!(owned(), [false, false, true, false, false, false]);
    let _whole = other.enter_region_at(None);
    assert_eq!(owned(), [false, false, false, false, true, true]);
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
        "test:caller"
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
            tokio::time::timeout(Duration::from_secs(150), chunk).await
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
