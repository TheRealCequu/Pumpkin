//! What a region of a world stores, and which region a position belongs to.
//!
//! Every world has a root region. Without region threading it owns the whole world, and
//! `World::tick` ticks it. With region threading every group of active chunks is a region with its
//! own tick on one of the region threads. The root then keeps what no region owns, and its tick
//! does the work for the world as a whole: time, weather, tickets, autosave.
//!
//! A whole world (`region_threading.whole_worlds`) is not split either. Its root region owns
//! everything and does the same as without region threading, but on a thread of its own instead
//! of in the server tick.
//!
//! # Rules
//! - Block and entity data stays in the chunks and in the entity store. A region only stores what
//!   waits for its next tick ([`Mailbox`]) and what one tick needs, so merges and splits move
//!   almost nothing.
//! - Anyone may post into a mailbox, from any thread. [`World::post`] finds the owner of the
//!   position, also while regions merge.
//! - Only the region's own tick takes things out of its mailbox. It hands on what it doesn't own
//!   any more.

mod jobs;
mod phase;
#[cfg(test)]
mod tests;
mod thread_context;
pub mod threads;
mod watchdog;

pub use jobs::{RegionJobs, SimulationPool};
pub use phase::{Phase, PhaseTimer};
pub use thread_context::{ThreadContext, ThreadOrigin, mark_server_tick_thread};

use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use arc_swap::ArcSwap;
use dashmap::DashMap;
use pumpkin_data::{BlockStateId, damage::DamageType};
use pumpkin_region::{
    MAX_CATCH_UP_TICKS, Region, RegionData, Regionizer, Section, SectionMap, section_of,
};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::{chunk::ChunkData, level::LoadedChunkChange, tick::TickClock};
use ringmap::RingSet;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use uuid::Uuid;

use super::{
    BlockEvent, BlockTicksThisTick, NaturalSpawnChunkCache, PendingArrival, PendingPortalTeleport,
    World, entities::entity_islands, natural_spawner::SpawnState,
};
use crate::{
    entity::{EntityBase, projectile::ender_pearl::PearlLanding},
    net::chunk_sender::{EncodedChunk, PreparedChunk},
    server::tick_rate_manager::RegionTurn,
};

/// Id of the root region and of the level's own tick clock.
pub const ROOT_REGION: u64 = 0;

/// Things that wait for the next tick of the region that owns their position.
#[derive(Default)]
pub struct Mailbox {
    /// Vanilla's `ObjectLinkedOpenHashSet<BlockEventData>`: FIFO, and an event equal to one
    /// still waiting is not queued twice.
    pub block_events: RingSet<BlockEvent, FxBuildHasher>,
    /// Block changes the players don't know yet.
    pub block_changes: FxHashMap<BlockPos, BlockStateId>,
    pub loaded_chunks: Vec<Vector2<i32>>,
    /// What the plugins don't know yet.
    pub chunk_changes: Vec<LoadedChunkChange>,
    pub block_entity_migrations: Vec<Vector2<i32>>,
    pub wet_vein_retries: Vec<Vector2<i32>>,
    pub portal_teleports: Vec<PendingPortalTeleport>,
    pub arrivals: Vec<PendingArrival>,
    /// Entity id and what happens to it.
    pub remote_effects: Vec<(i32, RemoteEffect)>,
    /// Vehicle id and rider.
    pub mounts: Vec<(i32, Uuid)>,
}

impl Mailbox {
    fn append(&mut self, other: Self) {
        self.block_events.extend(other.block_events);
        self.block_changes.extend(other.block_changes);
        self.loaded_chunks.extend(other.loaded_chunks);
        self.chunk_changes.extend(other.chunk_changes);
        self.block_entity_migrations
            .extend(other.block_entity_migrations);
        self.wet_vein_retries.extend(other.wet_vein_retries);
        self.portal_teleports.extend(other.portal_teleports);
        self.arrivals.extend(other.arrivals);
        self.remote_effects.extend(other.remote_effects);
        self.mounts.extend(other.mounts);
    }
}

/// What a region does to an entity that another one ticks. A death takes the inventory, and only
/// there no packet of the player uses it at the same time.
pub enum RemoteEffect {
    /// For the owner of the pearl.
    PearlLanding(PearlLanding),
    Damage {
        amount: f32,
        damage_type: DamageType,
        source: Option<Arc<dyn EntityBase>>,
    },
}

impl RemoteEffect {
    /// Call it from the region that owns the target, with the target's claim.
    pub(crate) fn apply(self, target: &Arc<dyn EntityBase>) {
        match self {
            Self::PearlLanding(landing) => landing.teleport(target),
            Self::Damage {
                amount,
                damage_type,
                source,
            } => {
                let source = source.as_deref();
                target.damage_with_context(
                    target.as_ref(),
                    amount,
                    damage_type,
                    None,
                    source,
                    source,
                );
            }
        }
    }
}

/// What a region owns, as of the start of its last tick.
#[derive(Default)]
pub struct RegionView {
    /// `None` for the root region, which owns what no other region does.
    pub sections: Option<Arc<FxHashSet<Section>>>,
    pub active_chunks: Arc<FxHashSet<Vector2<i32>>>,
}

/// Buffers and schedules that only the region's own tick uses.
#[derive(Default)]
pub struct TickState {
    pub tick_data: pumpkin_world::level::TickData,
    pub block_tick_budget: super::load::BlockTickBudget,
    pub spawning_chunks: Vec<(Vector2<i32>, Arc<ChunkData>)>,
    pub block_change_buffer: Vec<(BlockPos, BlockStateId)>,
    /// The players who could see entities of this region in its last tick.
    pub viewers: FxHashSet<i32>,
}

pub struct RegionState {
    pub id: u64,
    view: ArcSwap<RegionView>,
    /// Held while a new view is made.
    refreshing: Mutex<()>,
    /// `Region::revision` of the last view.
    view_revision: AtomicI64,
    /// An active chunk in one of the sections changed.
    active_changed: AtomicBool,
    /// `None` once the region merged into another one.
    mailbox: Mutex<Option<Mailbox>>,
    /// Ticks of this region. Scheduled block and fluid ticks count in these.
    clock: AtomicI64,
    /// The world age this tick sees, and the one the previous tick saw.
    world_age: AtomicI64,
    previous_world_age: AtomicI64,
    /// How many of the ticks counted by `ServerTickRateManager` this region ran.
    counted_ticks: AtomicI64,
    pub handling_tick: AtomicBool,
    /// Block ticks of the running tick, for `will_block_tick_this_tick`.
    pub(super) block_ticks_this_tick: Mutex<BlockTicksThisTick>,
    /// Entities spawned by ticking entities, with their sequential order.
    pub tick_spawns: Mutex<Vec<(u64, i32)>>,
    pub spawn_state: ArcSwap<SpawnState>,
    pub(super) island_schedule: Mutex<entity_islands::Schedule>,
    natural_spawn_chunks: Mutex<NaturalSpawnChunkCache>,
    /// Start of the current second and the entities that left through portals in it.
    pub(super) portal_transfers: Mutex<Option<(Instant, u32)>>,
    /// Chunk packets the region's players share during one tick.
    pub encoded_chunks: DashMap<Vector2<i32>, EncodedChunk>,
    /// Odd while the block changes go out to the players.
    pub flushes: AtomicU64,
    /// Entities that rested in the last tick because no player was near, see
    /// [`super::activation`].
    pub resting_entities: AtomicUsize,
    /// Average tick time in nanoseconds, weighted towards the last second.
    average_tick: AtomicU64,
    phases: phase::PhaseTimes,
    tick: Mutex<TickState>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RegionState {
    fn new(id: u64, clock: i64, world_age: i64) -> Self {
        Self {
            id,
            view: ArcSwap::default(),
            refreshing: Mutex::default(),
            view_revision: AtomicI64::new(-1),
            active_changed: AtomicBool::new(true),
            mailbox: Mutex::new(Some(Mailbox::default())),
            clock: AtomicI64::new(clock),
            world_age: AtomicI64::new(world_age),
            previous_world_age: AtomicI64::new(world_age - 1),
            counted_ticks: AtomicI64::new(0),
            handling_tick: AtomicBool::new(false),
            block_ticks_this_tick: Mutex::default(),
            tick_spawns: Mutex::default(),
            spawn_state: ArcSwap::new(Arc::new(SpawnState::empty())),
            island_schedule: Mutex::default(),
            natural_spawn_chunks: Mutex::default(),
            portal_transfers: Mutex::default(),
            encoded_chunks: DashMap::new(),
            flushes: AtomicU64::new(0),
            resting_entities: AtomicUsize::new(0),
            average_tick: AtomicU64::new(0),
            phases: phase::PhaseTimes::default(),
            tick: Mutex::default(),
        }
    }

    #[must_use]
    pub const fn is_root(&self) -> bool {
        self.id == ROOT_REGION
    }

    #[must_use]
    pub fn view(&self) -> Arc<RegionView> {
        self.view.load_full()
    }

    /// The view without a race against a tick that starts: chunks that stopped being active
    /// before this call are only in it if the region may still tick them.
    #[must_use]
    pub fn settled_view(&self) -> Arc<RegionView> {
        let _refreshing = lock(&self.refreshing);
        self.view()
    }

    /// Takes the tick buffers. Hand them back with [`Self::put_tick_state`], so their capacity is
    /// reused.
    #[must_use]
    pub fn take_tick_state(&self) -> TickState {
        std::mem::take(&mut *lock(&self.tick))
    }

    pub fn put_tick_state(&self, state: TickState) {
        *lock(&self.tick) = state;
    }

    /// Runs `post` on the mailbox. `false` when the region merged into another one.
    fn try_post(&self, post: impl FnOnce(&mut Mailbox)) -> bool {
        lock(&self.mailbox).as_mut().map(post).is_some()
    }

    /// Takes something out of the mailbox.
    pub fn take<T: Default>(&self, take: impl FnOnce(&mut Mailbox) -> T) -> T {
        lock(&self.mailbox).as_mut().map(take).unwrap_or_default()
    }

    /// Starts the next tick on the region's own clock.
    pub fn advance_clock(&self) -> TickClock {
        TickClock {
            id: self.id,
            now: self.clock.fetch_add(1, Ordering::Relaxed) + 1,
        }
    }

    pub(super) fn lock_block_ticks(&self) -> MutexGuard<'_, BlockTicksThisTick> {
        lock(&self.block_ticks_this_tick)
    }

    pub fn count_natural_spawn_chunks(&self, player_chunks: Vec<Vector2<i32>>) -> i32 {
        lock(&self.natural_spawn_chunks).count(player_chunks)
    }

    pub fn record_tick(&self, duration: Duration) {
        phase::add_sample(&self.average_tick, duration);
    }

    #[must_use]
    pub fn average_tick(&self) -> Duration {
        Duration::from_nanos(self.average_tick.load(Ordering::Relaxed))
    }

    /// The middle of the region's chunks.
    #[must_use]
    pub fn center(&self) -> Vector2<i32> {
        let view = self.view.load();
        let chunks = &view.active_chunks;
        let count = chunks.len().max(1) as i64;
        let sum = chunks.iter().fold((0, 0), |(x, z), chunk| {
            (x + i64::from(chunk.x), z + i64::from(chunk.y))
        });
        Vector2::new((sum.0 / count) as i32, (sum.1 / count) as i32)
    }

    /// Closes the mailbox of a dead region and hands its mail to `heir`.
    fn close_into(&self, heir: &Self) {
        let mail = lock(&self.mailbox).take();
        if let Some(mail) = mail {
            heir.try_post(|mailbox| mailbox.append(mail));
        }
    }

    fn clock(&self) -> TickClock {
        TickClock {
            id: self.id,
            now: self.clock.load(Ordering::Relaxed),
        }
    }

    /// Fixes the world age for one tick. It never stands still between two ticks of the game,
    /// which block entities rely on. A region that is behind the world catches up tick by tick,
    /// and only jumps when the scheduler drops the ticks it missed.
    pub(super) fn start_world_age(&self, turn: RegionTurn, world_age: i64) {
        let previous = self.world_age.load(Ordering::Relaxed);
        let next = previous + 1;
        let age = match turn {
            RegionTurn::Frozen => previous,
            RegionTurn::Free if world_age - next > i64::from(MAX_CATCH_UP_TICKS) => world_age,
            _ => next,
        };
        self.previous_world_age.store(previous, Ordering::Relaxed);
        self.world_age.store(age, Ordering::Relaxed);
    }
}

/// The region data the regionizer stores. An `Arc`, so other threads can keep using it.
pub struct RegionCell(pub Arc<RegionState>);

pub type WorldRegion = Region<RegionCell>;

impl RegionData for RegionCell {
    fn merge(&self, from: &Self) {
        let (into, from) = (&self.0, &from.0);
        from.close_into(into);
        lock(&into.tick)
            .viewers
            .extend(lock(&from.tick).viewers.iter());
        // No chunk runs a counted tick twice. Otherwise the world age stays, even when `from` is
        // ahead: `into` still runs the ticks it is behind.
        let counted = from.counted_ticks.load(Ordering::Relaxed);
        let missed = counted - into.counted_ticks.fetch_max(counted, Ordering::Relaxed);
        into.world_age.fetch_add(missed.max(0), Ordering::Relaxed);
        into.active_changed.store(true, Ordering::Release);
    }

    fn split(&self, _sections: &SectionMap, parts: &[Arc<WorldRegion>]) {
        // The mail stays here. The next tick hands on what belongs to a new region.
        for part in parts {
            let part = &part.data.0;
            for (into, from) in [
                (&part.clock, &self.0.clock),
                (&part.world_age, &self.0.world_age),
                (&part.previous_world_age, &self.0.previous_world_age),
                (&part.counted_ticks, &self.0.counted_ticks),
            ] {
                into.store(from.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            lock(&part.tick)
                .viewers
                .clone_from(&lock(&self.0.tick).viewers);
        }
        self.0.active_changed.store(true, Ordering::Release);
    }
}

/// The regions of one world.
pub struct WorldRegions {
    pub root: Arc<RegionState>,
    /// Set once region threading runs for this world.
    threaded: OnceLock<Regionizer<RegionCell>>,
    /// The world is never split, and its root region ticks on a thread of its own.
    whole: AtomicBool,
    /// Plugins still prepare the new world, so its own thread does not tick it yet.
    pub(crate) initializing: AtomicBool,
    /// The active chunks of every section, one bit per chunk. Only kept for region threading.
    active: DashMap<Section, u64, FxBuildHasher>,
    /// The world unloads and must not get new regions.
    closed: AtomicBool,
    /// Ticks the server tick dropped since its last one, while the regions went on.
    pub dropped_ticks: AtomicI64,
}

/// The chunks of a section whose bit is set.
fn chunks_of((x, z): Section, mut chunks: u64) -> impl Iterator<Item = Vector2<i32>> {
    std::iter::from_fn(move || {
        if chunks == 0 {
            return None;
        }
        let bit = chunks.trailing_zeros() as i32;
        chunks &= chunks - 1;
        Some(Vector2::new((x << 3) | (bit & 7), (z << 3) | (bit >> 3)))
    })
}

impl WorldRegions {
    pub fn new(world_age: i64) -> Self {
        Self {
            root: Arc::new(RegionState::new(ROOT_REGION, 0, world_age)),
            threaded: OnceLock::new(),
            whole: AtomicBool::new(false),
            initializing: AtomicBool::new(false),
            active: DashMap::default(),
            closed: AtomicBool::new(false),
            dropped_ticks: AtomicI64::new(0),
        }
    }

    #[must_use]
    pub fn regionizer(&self) -> Option<&Regionizer<RegionCell>> {
        self.threaded.get()
    }

    /// Whether the active chunks of the world belong to regions of their own.
    #[must_use]
    pub fn is_split(&self) -> bool {
        self.regionizer().is_some()
    }

    /// Whether the root region owns the whole world and has a thread of its own, which the server
    /// tick must leave alone.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.whole.load(Ordering::Acquire)
    }

    /// Whether something else than the server tick ticks the world or parts of it.
    #[must_use]
    pub fn is_threaded(&self) -> bool {
        self.is_split() || self.is_whole()
    }

    pub fn for_each_mailbox(&self, mut visit: impl FnMut(&mut Mailbox)) {
        self.root.try_post(&mut visit);
        if let Some(regionizer) = self.regionizer() {
            for region in regionizer.regions() {
                region.data.0.try_post(&mut visit);
            }
        }
    }

    /// Gives all chunks back to the root region, for good.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(regionizer) = self.regionizer() else {
            return;
        };
        let active: Vec<_> = self
            .active
            .iter()
            .flat_map(|section| chunks_of(*section.key(), *section.value()))
            .map(|chunk| (chunk.x, chunk.y))
            .collect();
        self.active.clear();
        regionizer.update_tickets([], active);
    }

    /// Whether every chunk of the section is active. Only known with region threading.
    #[must_use]
    pub fn is_fully_active(&self, section: Section) -> bool {
        self.active
            .get(&section)
            .is_some_and(|chunks| *chunks == u64::MAX)
    }

    /// Applies changes of the world's active chunks.
    pub fn update_active(&self, added: &[Vector2<i32>], removed: &[Vector2<i32>]) {
        let Some(regionizer) = self.regionizer() else {
            return;
        };
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        // One player can leave a chunk that another one enters.
        let mut changes: FxHashMap<Vector2<i32>, i32> = FxHashMap::default();
        for &pos in added {
            *changes.entry(pos).or_default() += 1;
        }
        for &pos in removed {
            *changes.entry(pos).or_default() -= 1;
        }
        changes.retain(|_, change| *change != 0);
        if changes.is_empty() {
            return;
        }
        let (added, removed): (Vec<_>, Vec<_>) =
            changes.into_iter().partition(|(_, change)| *change > 0);
        let bit = |pos: Vector2<i32>| 1u64 << ((pos.x & 7) | ((pos.y & 7) << 3));
        let mut changed = FxHashSet::default();
        for &(pos, _) in &added {
            let section = section_of(pos.x, pos.y);
            *self.active.entry(section).or_default() |= bit(pos);
            changed.insert(section);
        }
        for &(pos, _) in &removed {
            let section = section_of(pos.x, pos.y);
            if let Some(mut chunks) = self.active.get_mut(&section) {
                *chunks &= !bit(pos);
            }
            self.active.remove_if(&section, |_, chunks| *chunks == 0);
            changed.insert(section);
        }
        let chunk = |(pos, _): &(Vector2<i32>, i32)| (pos.x, pos.y);
        regionizer.update_tickets(added.iter().map(chunk), removed.iter().map(chunk));
        for (x, z) in changed {
            let shift = pumpkin_region::SECTION_SHIFT;
            if let Some(region) = regionizer.region_at(x << shift, z << shift) {
                region.data.0.active_changed.store(true, Ordering::Release);
            }
        }
    }

    /// Brings the region's view up to date and mails it the chunks that became active.
    pub fn refresh(&self, region: &WorldRegion) {
        let state = &region.data.0;
        let _refreshing = lock(&state.refreshing);
        let old = state.view();
        let revision = region.revision() as i64;
        let new_sections = state.view_revision.swap(revision, Ordering::Relaxed) != revision;
        if !state.active_changed.swap(false, Ordering::AcqRel) && !new_sections {
            return;
        }
        let sections = match (&old.sections, self.regionizer()) {
            (Some(sections), _) if !new_sections => sections.clone(),
            (_, Some(regionizer)) => Arc::new(regionizer.sections_of(region).into_iter().collect()),
            (_, None) => Arc::default(),
        };
        let mut active_chunks =
            FxHashSet::with_capacity_and_hasher(old.active_chunks.len(), FxBuildHasher);
        for &section in sections.iter() {
            let chunks = self.active.get(&section).map_or(0, |chunks| *chunks);
            active_chunks.extend(chunks_of(section, chunks));
        }
        state.try_post(|mail| {
            mail.loaded_chunks
                .extend(active_chunks.difference(&old.active_chunks));
        });
        state.view.store(Arc::new(RegionView {
            sections: Some(sections),
            active_chunks: Arc::new(active_chunks),
        }));
    }
}

struct CurrentRegion {
    world: Uuid,
    state: Arc<RegionState>,
    sections: Option<Arc<FxHashSet<Section>>>,
}

thread_local! {
    static CURRENT: RefCell<Option<CurrentRegion>> = const { RefCell::new(None) };
}

/// Marks this thread as working for a region until it is dropped.
pub struct RegionScope(Option<CurrentRegion>);

impl RegionScope {
    pub(crate) fn enter(world: &World, state: &Arc<RegionState>) -> Self {
        let current = CurrentRegion {
            world: world.uuid,
            state: state.clone(),
            sections: state.view.load().sections.clone(),
        };
        Self(CURRENT.replace(Some(current)))
    }
}

impl Drop for RegionScope {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// A chunk of another region on its way to a player.
pub struct ForeignChunk {
    pub pos: Vector2<i32>,
    region: Arc<RegionState>,
    flushes: u64,
}

impl ForeignChunk {
    /// Whether its region sent block changes since [`World::foreign_flushes`]. A new owner
    /// counts its own flushes, so it may have.
    pub fn flushed(&self, world: &World) -> bool {
        !self.flushes.is_multiple_of(2)
            || self.region.flushes.load(Ordering::SeqCst) != self.flushes
            || !Arc::ptr_eq(&world.region_at(self.pos), &self.region)
    }
}

impl World {
    /// Takes the world from the region threads and waits for their ticks. The root region ticks
    /// everything from then on. A whole world doesn't tick any more.
    pub(crate) async fn stop_regions(&self) {
        if self.regions.is_whole() {
            let server = self.server.upgrade();
            if let Some(threads) = server.as_ref().and_then(|server| server.region_threads()) {
                threads.stop_whole(self).await;
            }
            return;
        }
        // Changes of the active chunks happen under this lock.
        let tracker = self
            .active_chunk_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.regions.close();
        drop(tracker);
        while self
            .regions
            .regionizer()
            .is_some_and(|regionizer| regionizer.region_count() > 0)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The region this thread works for, or the root region.
    pub(crate) fn current_region(&self) -> Arc<RegionState> {
        if self.regions.regionizer().is_none() {
            return self.regions.root.clone();
        }
        CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .filter(|current| current.world == self.uuid)
                .map_or_else(
                    || self.regions.root.clone(),
                    |current| current.state.clone(),
                )
        })
    }

    /// Whether this thread may do a part of the current region's tick ahead of time. In a whole
    /// world only its own thread may, so that nothing overtakes the tick.
    pub(crate) fn may_help_region(&self) -> bool {
        !self.regions.is_whole()
            || CURRENT.with_borrow(|current| {
                current
                    .as_ref()
                    .is_some_and(|current| current.world == self.uuid)
            })
    }

    /// Whether the region this thread works for owns the chunk.
    pub(crate) fn is_ours(&self, chunk: Vector2<i32>) -> bool {
        self.may_help_region() && self.owns(&self.current_region(), chunk)
    }

    /// Reads the region this thread works for, if it owns the chunk.
    fn local_owner<T>(
        &self,
        chunk: Vector2<i32>,
        read: impl FnOnce(&Arc<RegionState>) -> T,
    ) -> Option<T> {
        CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .filter(|current| {
                    current.world == self.uuid
                        && current.sections.as_ref().is_some_and(|sections| {
                            sections.contains(&section_of(chunk.x, chunk.y))
                        })
                })
                .map(|current| read(&current.state))
        })
    }

    /// The region that owns the chunk right now.
    pub(crate) fn region_at(&self, chunk: Vector2<i32>) -> Arc<RegionState> {
        let Some(regionizer) = self.regions.regionizer() else {
            return self.regions.root.clone();
        };
        self.local_owner(chunk, Arc::clone).unwrap_or_else(|| {
            regionizer
                .region_at(chunk.x, chunk.y)
                .map_or_else(|| self.regions.root.clone(), |region| region.data.0.clone())
        })
    }

    /// Leaves something for the next tick of the region that owns the chunk.
    pub(crate) fn post(&self, chunk: Vector2<i32>, mut post: impl FnMut(&mut Mailbox)) {
        while !self.region_at(chunk).try_post(&mut post) {
            // The region merged a moment ago. The next lookup finds its successor.
            std::thread::yield_now();
        }
    }

    /// The chunks that don't belong to `region`. Call it before reading them.
    pub(crate) fn foreign_flushes(
        &self,
        region: &RegionState,
        chunks: &[PreparedChunk],
    ) -> Vec<ForeignChunk> {
        if self.regions.regionizer().is_none() {
            return Vec::new();
        }
        chunks
            .iter()
            .map(|chunk| (chunk.position, self.region_at(chunk.position)))
            .filter(|(_, owner)| owner.id != region.id)
            .map(|(pos, owner)| ForeignChunk {
                pos,
                flushes: owner.flushes.load(Ordering::SeqCst),
                region: owner,
            })
            .collect()
    }

    /// Whether the tick that this thread works for is the one that ticks the chunk. Then nobody
    /// else changes it right now. `None` asks for the settings of the world, like its weather.
    pub fn is_ticked_here(&self, chunk: Option<Vector2<i32>>) -> bool {
        let Some(chunk) = chunk else {
            return self.regions.regionizer().is_none()
                && self.is_ticked_here(Some(Vector2::new(0, 0)));
        };
        let owner = self.region_at(chunk);
        match ThreadOrigin::of_this_thread() {
            ThreadOrigin::Region { world, region } => world == self.uuid && region == owner.id,
            ThreadOrigin::ServerTick => owner.is_root() && !self.regions.is_whole(),
            ThreadOrigin::Loose => false,
        }
    }

    /// Makes this thread work for the region of the chunk, or for the root region, until the
    /// guard is dropped. Only while no other tick runs, see
    /// [`Server::stop_others`](crate::server::Server::stop_others).
    pub fn enter_region_at(&self, chunk: Option<Vector2<i32>>) -> RegionScope {
        let region = chunk.map_or_else(|| self.regions.root.clone(), |chunk| self.region_at(chunk));
        RegionScope::enter(self, &region)
    }

    /// Whether `region` owns the chunk right now.
    pub(crate) fn owns(&self, region: &RegionState, chunk: Vector2<i32>) -> bool {
        let Some(regionizer) = self.regions.regionizer() else {
            return true;
        };
        let owner = self
            .local_owner(chunk, |state| state.id)
            .or_else(|| regionizer.owner_id(chunk.x, chunk.y));
        owner.unwrap_or(ROOT_REGION) == region.id
    }

    /// Whether the world age passed a multiple of `interval` since the last tick of this region.
    /// Use this instead of `get_world_age() % interval == 0`: a slow region does not see every
    /// world age.
    pub fn world_age_passed(&self, interval: i64) -> bool {
        self.world_age_passed_with(0, interval)
    }

    /// [`Self::world_age_passed`] for `offset` plus the world age.
    pub fn world_age_passed_with(&self, offset: i64, interval: i64) -> bool {
        let region = self.current_region();
        if region.is_root() {
            return offset.wrapping_add(self.get_world_age()) % interval == 0;
        }
        let age = |age: &AtomicI64| {
            offset
                .wrapping_add(age.load(Ordering::Relaxed))
                .div_euclid(interval)
        };
        age(&region.world_age) != age(&region.previous_world_age)
    }

    /// Counts the ticks of the current region. Unlike the world age it never skips one.
    pub(super) fn region_ticks(&self) -> i64 {
        let region = self.current_region();
        if region.is_root() {
            self.get_world_age()
        } else {
            region.clock.load(Ordering::Relaxed)
        }
    }

    /// The world age the running region tick works with.
    pub(super) fn region_world_age(&self) -> Option<i64> {
        self.regions.regionizer()?;
        CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .filter(|current| current.world == self.uuid && !current.state.is_root())
                .map(|current| current.state.world_age.load(Ordering::Relaxed))
        })
    }
}
