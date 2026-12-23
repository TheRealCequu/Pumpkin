//! The non-player entities of a world.
//!
//! The spatial index is split by section, so threads working in areas far apart take different
//! locks. Lock order, outermost first:
//!
//! 1. the entity's own lock on its index (`EntityBoundingBox`),
//! 2. `Entry::placement`, one entry at a time,
//! 3. shards in ascending index order, all shards of one operation together,
//! 4. the maps and lists, one at a time.
//!
//! `EntityStore::ordered` is only taken on its own. No lock is held while entity code runs, apart
//! from reading an entity's bounds and chunk. A caller may hold a mob's navigator.

use std::collections::{BTreeMap, hash_map::Entry as MapEntry};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak,
};

use arc_swap::{ArcSwap, ArcSwapOption};
use crossbeam::{queue::SegQueue, utils::CachePadded};
use dashmap::{DashMap, DashSet};
use pumpkin_data::entity::EntityType;
use pumpkin_util::math::{
    boundingbox::BoundingBox, position::BlockPos, vector2::Vector2, vector3::Vector3,
};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use uuid::Uuid;

use super::cell_range::{Cell, CellRange, Section};
use crate::entity::EntityBase;
use crate::entity::mob::has_game_event_listener;
use crate::entity::seq_cell::SeqCell;

type EntityList = Vec<Arc<dyn EntityBase>>;
/// A part with the entry of the entity it belongs to.
type Part = (Arc<Entry>, Weak<dyn EntityBase>);

const SHARD_SHIFT: u32 = 5;
/// Shards tile the world in squares of 32x32 sections, so sections of one square never share one.
const SHARD_COUNT: usize = 1 << (2 * SHARD_SHIFT);

/// How far away a block change can still matter to a mob: 1.5 times the length of its route. The
/// longest follow range without commands is the 98 blocks of a zombie with both spawn bonuses.
/// Mobs that tick in another region are always further away.
const ROUTE_CHANGE_RANGE: f64 = 160.0;

const fn shard_of((x, z): Section) -> usize {
    const MASK: i32 = (1 << SHARD_SHIFT) - 1;
    let in_tile = (x & MASK) | ((z & MASK) << SHARD_SHIFT);
    // Pairs tiles differently each time, so equal offsets in two tiles rarely collide.
    let tile = ((x >> SHARD_SHIFT) as u32).wrapping_mul(0x9E37_79B1)
        ^ ((z >> SHARD_SHIFT) as u32).wrapping_mul(0x85EB_CA77);
    in_tile as usize ^ (tile >> (u32::BITS - 2 * SHARD_SHIFT)) as usize
}

const fn section_of(chunk: Vector2<i32>) -> Section {
    pumpkin_region::section_of(chunk.x, chunk.y)
}

#[derive(Clone, Copy)]
struct Placement {
    /// `None` when the entity is too big for the cells and listed in `EntityStore::oversized`.
    range: Option<CellRange>,
    home: Section,
    /// Whether `SectionIndex::navigating` of `home` lists the entity too.
    navigating: bool,
}

struct Entry {
    entity: Arc<dyn EntityBase>,
    entity_id: i32,
    uuid: Uuid,
    entity_type: &'static EntityType,
    /// Rank in insertion order.
    order: AtomicU64,
    /// Copy of the entity's bounds, so exact tests skip the entity itself.
    bounds: SeqCell<BoundingBox>,
    /// Where the index lists the entity, `None` once it left.
    placement: Mutex<Option<Placement>>,
}

impl Entry {
    fn placement(&self) -> MutexGuard<'_, Option<Placement>> {
        self.placement
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn order(&self) -> u64 {
        self.order.load(Ordering::Relaxed)
    }

    fn intersects(&self, area: &BoundingBox) -> bool {
        area.intersects(&self.bounds.load())
    }
}

struct Member {
    entry: Arc<Entry>,
    /// All cells of the entity, to report it from only one of them.
    range: CellRange,
}

#[derive(Default)]
struct SectionIndex {
    /// Entities whose chunk lies in the section.
    homes: FxHashMap<i32, Arc<Entry>>,
    /// Those of `homes` whose navigator has an unfinished path or is searching one, and maybe
    /// others.
    navigating: FxHashMap<i32, Arc<Entry>>,
    /// Entities whose bounds touch each cell of the section.
    cells: FxHashMap<Cell, Vec<Member>>,
}

impl SectionIndex {
    /// Visits each entity listed in `range`, unless another section reports it.
    fn visit(&self, section: Section, range: CellRange, visit: &mut impl FnMut(&Entry)) {
        let mut visit_cell = |cell: Cell, members: &[Member]| {
            for member in members {
                if member.range.first_shared(range) == cell {
                    visit(&member.entry);
                }
            }
        };
        let local = range.in_section(section);
        if local.count() <= self.cells.len() as u64 {
            for cell in local.cells() {
                if let Some(members) = self.cells.get(&cell) {
                    visit_cell(cell, members);
                }
            }
        } else {
            for (&cell, members) in &self.cells {
                if local.contains(cell) {
                    visit_cell(cell, members);
                }
            }
        }
    }
}

type Shard = FxHashMap<Section, SectionIndex>;

/// Locked shards, ascending by index.
struct Shards<G>(Vec<(usize, G)>);

impl<G> Shards<G> {
    fn guard(&self, section: Section) -> Option<usize> {
        let shard = shard_of(section);
        self.0
            .binary_search_by_key(&shard, |(index, _)| *index)
            .ok()
    }
}

impl<G: Deref<Target = Shard>> Shards<G> {
    fn get(&self, section: Section) -> Option<&SectionIndex> {
        self.0[self.guard(section)?].1.get(&section)
    }
}

impl<G: DerefMut<Target = Shard>> Shards<G> {
    /// Edits a section and drops it when nothing is left in it.
    fn edit(&mut self, section: Section, edit: impl FnOnce(&mut SectionIndex)) {
        let Some(guard) = self.guard(section) else {
            return;
        };
        let shard = &mut self.0[guard].1;
        let index = shard.entry(section).or_default();
        edit(index);
        if index.homes.is_empty() && index.cells.is_empty() {
            shard.remove(&section);
        }
    }

    fn list(&mut self, entry: &Arc<Entry>, range: CellRange) {
        for section in range.sections().iter() {
            self.edit(section, |index| {
                for cell in range.in_section(section).cells() {
                    index.cells.entry(cell).or_default().push(Member {
                        entry: entry.clone(),
                        range,
                    });
                }
            });
        }
    }

    fn unlist(&mut self, entry: &Arc<Entry>, range: CellRange) {
        for section in range.sections().iter() {
            self.edit(section, |index| {
                for cell in range.in_section(section).cells() {
                    if let MapEntry::Occupied(mut members) = index.cells.entry(cell) {
                        members
                            .get_mut()
                            .retain(|member| !Arc::ptr_eq(&member.entry, entry));
                        if members.get().is_empty() {
                            members.remove();
                        }
                    }
                }
            });
        }
    }
}

/// A change to the entity list that the snapshot does not have yet.
struct Change {
    removed: Option<u64>,
    /// Weak, so the queue does not keep an entity alive that is already removed again.
    added: Option<(u64, Weak<dyn EntityBase>)>,
}

struct Snapshot {
    version: u64,
    entities: Arc<EntityList>,
}

/// The entity list as of the last snapshot.
#[derive(Default)]
struct Ordered {
    /// The rank of each entity, ascending.
    orders: Vec<u64>,
    entities: Arc<EntityList>,
}

impl Ordered {
    /// Applies the changes and returns the removed entities, to be dropped without the lock.
    fn apply(&mut self, changes: impl Iterator<Item = Change>) -> EntityList {
        let mut added = BTreeMap::new();
        let mut removed = FxHashSet::default();
        let mut dropped = Vec::new();
        for change in changes {
            if let Some(order) = change.removed {
                match added.remove(&order) {
                    Some(entity) => dropped.push(entity),
                    None => {
                        removed.insert(order);
                    }
                }
            }
            if let Some((order, entity)) = change.added
                && let Some(entity) = entity.upgrade()
            {
                added.insert(order, entity);
            }
        }
        if added.is_empty() && removed.is_empty() {
            return dropped;
        }

        // Copies the list only while somebody still reads the last snapshot.
        let entities = Arc::make_mut(&mut self.entities);
        if removed.len() == 1 {
            // Shifts the tail instead of looking up every rank.
            for order in removed {
                if let Ok(index) = self.orders.binary_search(&order) {
                    self.orders.remove(index);
                    dropped.push(entities.remove(index));
                }
            }
        } else if !removed.is_empty() {
            let mut orders = self.orders.iter();
            dropped.extend(entities.extract_if(.., |_| {
                orders.next().is_some_and(|order| removed.contains(order))
            }));
            self.orders.retain(|order| !removed.contains(order));
        }
        for (order, entity) in added {
            // Almost always the end: only a concurrent spawn can still have a lower rank.
            let index = self.orders.partition_point(|other| *other < order);
            self.orders.insert(index, order);
            entities.insert(index, entity);
        }
        dropped
    }
}

/// Releases a reserved entity UUID when `World::add_entity_silent` finishes or unwinds.
pub struct PendingUuidGuard<'a> {
    pending_uuids: &'a DashSet<Uuid, FxBuildHasher>,
    uuid: Uuid,
}

impl Drop for PendingUuidGuard<'_> {
    fn drop(&mut self) {
        self.pending_uuids.remove(&self.uuid);
    }
}

/// Owns a world's non-player entities and answers queries about them.
///
/// All results are in insertion order. An entity must only be inserted into the store of its own
/// world, because its bounds and chunk report their changes there.
pub struct EntityStore {
    entries: DashMap<i32, Arc<Entry>, FxBuildHasher>,
    uuids: DashMap<Uuid, Vec<Arc<Entry>>, FxBuildHasher>,
    pending_uuids: DashSet<Uuid, FxBuildHasher>,
    shards: Box<[CachePadded<RwLock<Shard>>]>,
    /// Written with the shards of the cells an entity leaves or enters locked.
    oversized: ArcSwap<Vec<Arc<Entry>>>,
    /// Mobs with game event listeners.
    listeners: ArcSwap<Vec<Arc<Entry>>>,
    // Parts can extend beyond the parent box. Keep them out of ticking and saving.
    parts: ArcSwap<Vec<Part>>,
    next_order: AtomicU64,
    changes: SegQueue<Change>,
    /// Counts the entries ever pushed to `changes`, after the push.
    version: AtomicU64,
    ordered: Mutex<Ordered>,
    snapshot: ArcSwapOption<Snapshot>,
}

impl Default for EntityStore {
    fn default() -> Self {
        Self {
            entries: DashMap::default(),
            uuids: DashMap::default(),
            pending_uuids: DashSet::default(),
            shards: (0..SHARD_COUNT).map(|_| CachePadded::default()).collect(),
            oversized: ArcSwap::default(),
            listeners: ArcSwap::default(),
            parts: ArcSwap::default(),
            next_order: AtomicU64::new(0),
            changes: SegQueue::new(),
            version: AtomicU64::new(0),
            ordered: Mutex::default(),
            snapshot: ArcSwapOption::empty(),
        }
    }
}

fn push<T: Clone>(list: &ArcSwap<Vec<T>>, item: &T) {
    list.rcu(|current| {
        let mut next = Vec::clone(current);
        next.push(item.clone());
        next
    });
}

fn remove<T: Clone>(list: &ArcSwap<Vec<T>>, matches: impl Fn(&T) -> bool) {
    if !list.load().iter().any(&matches) {
        return;
    }
    list.rcu(|current| {
        let mut next = Vec::clone(current);
        next.retain(|item| !matches(item));
        next
    });
}

/// Entities found by a query with their ranks, which it reads only once.
#[derive(Default)]
struct Found(Vec<(u64, Arc<dyn EntityBase>)>);

impl Found {
    fn push(&mut self, entry: &Entry) {
        self.0.push((entry.order(), entry.entity.clone()));
    }

    fn into_list(mut self) -> EntityList {
        self.0.sort_unstable_by_key(|(order, _)| *order);
        self.0.into_iter().map(|(_, entity)| entity).collect()
    }
}

impl EntityStore {
    /// All entities. The list is shared until the next spawn or removal.
    #[must_use]
    pub fn load(&self) -> Arc<EntityList> {
        let version = self.version.load(Ordering::Acquire);
        if let Some(snapshot) = &*self.snapshot.load()
            && snapshot.version >= version
        {
            return snapshot.entities.clone();
        }
        self.refresh_snapshot()
    }

    #[must_use]
    pub fn load_full(&self) -> Arc<EntityList> {
        self.load()
    }

    fn refresh_snapshot(&self) -> Arc<EntityList> {
        let mut ordered = self.ordered.lock().unwrap_or_else(PoisonError::into_inner);
        // Every change up to this version is already queued.
        let version = self.version.load(Ordering::Acquire);
        if let Some(snapshot) = &*self.snapshot.load()
            && snapshot.version >= version
        {
            return snapshot.entities.clone();
        }
        // Gives up the shared reference, so the list can be edited in place.
        self.snapshot.store(None);
        let dropped = ordered.apply(std::iter::from_fn(|| self.changes.pop()));
        let entities = ordered.entities.clone();
        self.snapshot.store(Some(Arc::new(Snapshot {
            version,
            entities: entities.clone(),
        })));
        drop(ordered);
        drop(dropped);
        entities
    }

    fn record(&self, change: Change) {
        self.changes.push(change);
        self.version.fetch_add(1, Ordering::Release);
    }

    fn next_order(&self) -> u64 {
        self.next_order.fetch_add(1, Ordering::Relaxed)
    }

    /// Replaces all entities.
    #[cfg(test)]
    #[expect(clippy::needless_pass_by_value, reason = "signature of ArcSwap::store")]
    pub fn store(&self, entities: Arc<EntityList>) {
        self.remove_where(|_| true);
        for entity in entities.iter() {
            self.insert(entity.clone());
        }
        // The snapshot keeps the replaced entities alive until then.
        drop(self.load());
    }

    /// Adds an entity after all others. Returns `false` if its id is already present.
    pub fn insert(&self, entity: Arc<dyn EntityBase>) -> bool {
        let base = entity.get_entity();
        let entry = Arc::new(Entry {
            entity_id: base.entity_id,
            uuid: base.entity_uuid,
            entity_type: base.entity_type,
            order: AtomicU64::new(self.next_order()),
            bounds: SeqCell::new(base.bounding_box.load()),
            placement: Mutex::new(None),
            entity,
        });
        let base = entry.entity.get_entity();
        let mob = entry.entity.get_mob();
        let listens = mob.is_some_and(has_game_event_listener);
        let mut parts = Vec::new();
        if let Some(mob) = mob {
            mob.collect_sub_entities(&mut parts);
        }

        // Moves and removals wait here until the entity is completely registered.
        let mut placement = entry.placement();
        match self.entries.entry(entry.entity_id) {
            dashmap::Entry::Occupied(_) => return false,
            dashmap::Entry::Vacant(slot) => {
                slot.insert(entry.clone());
            }
        }
        // Read after publishing the entry, see `Self::update`.
        let bounds = base.bounding_box.load();
        entry.bounds.store(bounds);
        let range = CellRange::of_entity(&bounds);
        let home = section_of(base.chunk_pos.load());
        // It may have searched a path before it joined the world.
        let navigating = mob.is_some();
        *placement = Some(Placement {
            range,
            home,
            navigating,
        });
        let mut shards = self.write_shards(
            range
                .into_iter()
                .flat_map(|range| range.sections().iter())
                .chain([home]),
        );
        shards.edit(home, |index| {
            index.homes.insert(entry.entity_id, entry.clone());
            if navigating {
                index.navigating.insert(entry.entity_id, entry.clone());
            }
        });
        match range {
            Some(range) => shards.list(&entry, range),
            None => push(&self.oversized, &entry),
        }
        drop(shards);
        self.uuids
            .entry(entry.uuid)
            .or_default()
            .push(entry.clone());
        if listens {
            push(&self.listeners, &entry);
        }
        for part in parts {
            push(&self.parts, &(entry.clone(), part));
        }
        self.record(Change {
            removed: None,
            added: Some((entry.order(), Arc::downgrade(&entry.entity))),
        });
        drop(placement);
        true
    }

    /// Removes an entity. The last snapshot keeps it alive until the next [`Self::load`].
    pub fn remove(&self, entity_id: i32) -> Option<Arc<dyn EntityBase>> {
        let (_, entry) = self.entries.remove(&entity_id)?;
        let mut placement = entry.placement();
        let Placement { range, home, .. } = placement.take()?;
        let mut shards = self.write_shards(
            range
                .into_iter()
                .flat_map(|range| range.sections().iter())
                .chain([home]),
        );
        shards.edit(home, |index| {
            index.homes.remove(&entity_id);
            index.navigating.remove(&entity_id);
        });
        match range {
            Some(range) => shards.unlist(&entry, range),
            None => remove(&self.oversized, |other| Arc::ptr_eq(other, &entry)),
        }
        drop(shards);
        if let dashmap::Entry::Occupied(mut same) = self.uuids.entry(entry.uuid) {
            same.get_mut().retain(|other| !Arc::ptr_eq(other, &entry));
            if same.get().is_empty() {
                same.remove();
            }
        }
        remove(&self.listeners, |other| Arc::ptr_eq(other, &entry));
        remove(&self.parts, |(owner, _)| Arc::ptr_eq(owner, &entry));
        self.record(Change {
            removed: Some(entry.order()),
            added: None,
        });
        drop(placement);
        Some(entry.entity.clone())
    }

    /// Removes the entities that pass `matches` and returns them.
    #[cfg(test)]
    pub fn remove_where(&self, matches: impl Fn(&dyn EntityBase) -> bool) -> EntityList {
        self.load()
            .iter()
            .filter(|entity| matches(entity.as_ref()))
            .filter_map(|entity| self.remove(entity.get_entity().entity_id))
            .collect()
    }

    /// Moves the given entities behind all others, in the given order.
    pub fn move_to_end(&self, entity_ids: impl IntoIterator<Item = i32>) {
        for entity_id in entity_ids {
            let Some(entry) = self.entry(entity_id) else {
                continue;
            };
            let placement = entry.placement();
            if placement.is_none() {
                continue;
            }
            let order = self.next_order();
            let previous = entry.order.swap(order, Ordering::Relaxed);
            self.record(Change {
                removed: Some(previous),
                added: Some((order, Arc::downgrade(&entry.entity))),
            });
        }
    }

    /// Atomically reserves `uuid` if no entity, no pending registration and no player owns it.
    pub fn try_claim_uuid(
        &self,
        uuid: Uuid,
        is_player: impl FnOnce() -> bool,
    ) -> Option<PendingUuidGuard<'_>> {
        if !self.pending_uuids.insert(uuid) {
            return None;
        }
        let claim = PendingUuidGuard {
            pending_uuids: &self.pending_uuids,
            uuid,
        };
        (!self.uuids.contains_key(&uuid) && !is_player()).then_some(claim)
    }

    fn entry(&self, entity_id: i32) -> Option<Arc<Entry>> {
        self.entries.get(&entity_id).map(|entry| entry.clone())
    }

    #[must_use]
    pub fn by_id(&self, id: i32) -> Option<Arc<dyn EntityBase>> {
        self.entries.get(&id).map(|entry| entry.entity.clone())
    }

    /// The first entity with `uuid` in insertion order.
    #[must_use]
    pub fn by_uuid(&self, uuid: Uuid) -> Option<Arc<dyn EntityBase>> {
        self.uuids
            .get(&uuid)?
            .iter()
            .min_by_key(|entry| entry.order())
            .map(|entry| entry.entity.clone())
    }

    pub(in crate::world) fn part_by_id(&self, id: i32) -> Option<Arc<dyn EntityBase>> {
        self.parts
            .load()
            .iter()
            .filter_map(|(_, part)| part.upgrade())
            .find(|part| part.get_entity().entity_id == id)
    }

    /// Lists a mob for [`Self::navigating_near`], or takes it off the list. Called with its
    /// navigator locked: before the path search reads the first block, and while the mob has no
    /// unfinished path.
    pub(crate) fn set_navigating(&self, entity_id: i32, navigating: bool) {
        let Some(entry) = self.entry(entity_id) else {
            return;
        };
        if let Some(placement) = entry.placement().as_mut()
            && placement.navigating != navigating
        {
            placement.navigating = navigating;
            let mut shards = self.write_shards(std::iter::once(placement.home));
            shards.edit(placement.home, |index| {
                if navigating {
                    index.navigating.insert(entity_id, entry.clone());
                } else {
                    index.navigating.remove(&entity_id);
                }
            });
        }
    }

    /// The mobs whose route a change of the block at `position` can affect, and maybe others.
    pub(in crate::world) fn navigating_near(&self, position: &BlockPos) -> EntityList {
        let center = position.to_centered_f64();
        let area = BoundingBox::new(center, center).expand_all(ROUTE_CHANGE_RANGE);
        let sections: Vec<Section> = CellRange::of(&area)
            .into_iter()
            .flat_map(|range| range.sections().iter())
            .collect();
        self.listed(&sections, |index| &index.navigating)
    }

    fn write_shards(
        &self,
        sections: impl Iterator<Item = Section>,
    ) -> Shards<RwLockWriteGuard<'_, Shard>> {
        self.lock_shards(sections, |shard| {
            shard.write().unwrap_or_else(PoisonError::into_inner)
        })
    }

    fn read_shards(
        &self,
        sections: impl Iterator<Item = Section>,
    ) -> Shards<RwLockReadGuard<'_, Shard>> {
        self.lock_shards(sections, |shard| {
            shard.read().unwrap_or_else(PoisonError::into_inner)
        })
    }

    fn lock_shards<'a, G>(
        &'a self,
        sections: impl Iterator<Item = Section>,
        lock: impl Fn(&'a RwLock<Shard>) -> G,
    ) -> Shards<G> {
        let mut shards: Vec<usize> = sections.map(shard_of).collect();
        shards.sort_unstable();
        shards.dedup();
        Shards(
            shards
                .into_iter()
                .map(|index| (index, lock(&self.shards[index])))
                .collect(),
        )
    }

    /// Calls `visit` once for each entity that can intersect `area`.
    fn visit_candidates(&self, area: &BoundingBox, mut visit: impl FnMut(&Entry)) {
        let range = CellRange::of(area);
        let sections = range.map(CellRange::sections);
        // All shards stay locked together: a moving entity is either here or there.
        let shards = if let Some(sections) =
            sections.filter(|sections| sections.count() <= SHARD_COUNT as u64)
        {
            let shards = self.read_shards(sections.iter());
            for section in sections.iter() {
                if let (Some(range), Some(index)) = (range, shards.get(section)) {
                    index.visit(section, range, &mut visit);
                }
            }
            shards
        } else {
            let shards = self.lock_all_shards();
            for (&section, index) in shards.0.iter().flat_map(|(_, shard)| shard.iter()) {
                match (range, sections) {
                    (Some(range), Some(sections)) => {
                        if sections.contains(section) {
                            index.visit(section, range, &mut visit);
                        }
                    }
                    _ => index.homes.values().for_each(|entry| visit(entry)),
                }
            }
            shards
        };
        let oversized = self.oversized.load();
        if range.is_some() {
            oversized.iter().for_each(|entry| visit(entry));
        }
        drop(shards);
        drop(oversized);
    }

    fn lock_all_shards(&self) -> Shards<RwLockReadGuard<'_, Shard>> {
        Shards(
            self.shards
                .iter()
                .map(|shard| shard.read().unwrap_or_else(PoisonError::into_inner))
                .enumerate()
                .collect(),
        )
    }

    /// Entities and their parts whose bounds overlap `area`, parts last.
    pub fn query(&self, area: BoundingBox) -> impl Iterator<Item = Arc<dyn EntityBase>> + use<> {
        let mut parts: Vec<_> = self
            .parts
            .load()
            .iter()
            .filter_map(|(owner, part)| Some((owner.order(), part.upgrade()?)))
            .filter(|(_, part)| part.get_entity().bounding_box.load().intersects(&area))
            .collect();
        parts.sort_by_key(|(order, _)| *order);
        self.query_types(area, |_| true)
            .chain(parts.into_iter().map(|(_, part)| part))
    }

    /// Entities without parts whose type passes `matches` and whose bounds overlap `area`.
    ///
    /// `matches` runs with the index locked, so it must only look at the type.
    pub fn query_types<F: Fn(&'static EntityType) -> bool>(
        &self,
        area: BoundingBox,
        matches: F,
    ) -> impl Iterator<Item = Arc<dyn EntityBase>> + use<F> {
        let mut found = Found::default();
        self.visit_candidates(&area, |entry| {
            if matches(entry.entity_type) && entry.intersects(&area) {
                found.push(entry);
            }
        });
        found.into_list().into_iter()
    }

    /// Mobs with game event listeners whose body overlaps `area`.
    pub fn listeners(
        &self,
        area: BoundingBox,
    ) -> impl Iterator<Item = Arc<dyn EntityBase>> + use<> {
        let mut found = Found::default();
        for entry in self.listeners.load().iter() {
            if entry.intersects(&area) {
                found.push(entry);
            }
        }
        found.into_list().into_iter()
    }

    /// All entities whose `chunk_pos` lies in one of the given sections.
    ///
    /// See [`pumpkin_region::section_of`].
    #[must_use]
    pub fn in_sections(&self, sections: &[(i32, i32)]) -> EntityList {
        let mut sections = sections.to_vec();
        sections.sort_unstable();
        sections.dedup();
        self.listed(&sections, |index| &index.homes)
    }

    /// The chunks that entities are in, without those in the sections to `skip`.
    pub fn occupied_chunks(&self, skip: impl Fn(Section) -> bool) -> FxHashSet<Vector2<i32>> {
        let mut chunks = FxHashSet::default();
        for shard in &self.shards {
            let shard = shard.read().unwrap_or_else(PoisonError::into_inner);
            for (section, index) in shard.iter() {
                if !index.homes.is_empty() && !skip(*section) {
                    let homes = index.homes.values();
                    chunks.extend(homes.map(|entry| entry.entity.get_entity().chunk_pos.load()));
                }
            }
        }
        chunks
    }

    /// All entities whose `chunk_pos` is `chunk`.
    #[must_use]
    pub fn in_chunk(&self, chunk: Vector2<i32>) -> EntityList {
        let mut found = self.listed(&[section_of(chunk)], |index| &index.homes);
        found.retain(|entity| entity.get_entity().chunk_pos.load() == chunk);
        found
    }

    /// At least the entities whose `pos` is within `radius` of `center`, for an exact test.
    #[must_use]
    pub fn near(&self, center: &Vector3<f64>, radius: f64) -> EntityList {
        // The margin covers rounding in the caller's distance.
        let area = BoundingBox::new(*center, *center).expand_all(radius.abs() + 1.0);
        match CellRange::of(&area).map(CellRange::sections) {
            Some(sections) if sections.count() <= SHARD_COUNT as u64 => {
                self.listed(&sections.iter().collect::<Vec<_>>(), |index| &index.homes)
            }
            _ => self.load().to_vec(),
        }
    }

    fn listed(
        &self,
        sections: &[Section],
        list: impl Fn(&SectionIndex) -> &FxHashMap<i32, Arc<Entry>>,
    ) -> EntityList {
        let mut found = Found::default();
        let shards = self.read_shards(sections.iter().copied());
        for &section in sections {
            if let Some(index) = shards.get(section) {
                for entry in list(index).values() {
                    found.push(entry);
                }
            }
        }
        drop(shards);
        found.into_list()
    }

    /// Changes a value the index depends on: `write` stores it, `place` updates the index.
    fn update(
        &self,
        entity_id: i32,
        write: impl Fn(),
        place: impl Fn(&Arc<Entry>, &mut Placement),
    ) {
        loop {
            let Some(entry) = self.entry(entity_id) else {
                write();
                // An entry published since then may have been filled from the old value.
                if self.entries.contains_key(&entity_id) {
                    continue;
                }
                return;
            };
            if let Some(placement) = entry.placement().as_mut() {
                place(&entry, placement);
                write();
                return;
            }
            // Removed since the lookup.
        }
    }

    /// Stores an entity's bounds in `bounds` and in the index.
    pub fn set_bounds(&self, entity_id: i32, bounds: &SeqCell<BoundingBox>, area: BoundingBox) {
        let next = CellRange::of_entity(&area);
        self.update(
            entity_id,
            || bounds.store(area),
            |entry, placement| {
                let previous = placement.range;
                if previous == next {
                    entry.bounds.store(area);
                    return;
                }
                let mut shards = self.write_shards(
                    [previous, next]
                        .into_iter()
                        .flatten()
                        .flat_map(|range| range.sections().iter()),
                );
                if next.is_none() {
                    push(&self.oversized, entry);
                }
                if let Some(previous) = previous {
                    shards.unlist(entry, previous);
                }
                if let Some(next) = next {
                    shards.list(entry, next);
                }
                entry.bounds.store(area);
                if previous.is_none() {
                    remove(&self.oversized, |other| Arc::ptr_eq(other, entry));
                }
                placement.range = next;
            },
        );
    }

    /// Stores an entity's chunk in `chunk_pos` and its section in the index.
    pub fn set_chunk_pos(
        &self,
        entity_id: i32,
        chunk_pos: &SeqCell<Vector2<i32>>,
        chunk: Vector2<i32>,
    ) {
        let home = section_of(chunk);
        self.update(
            entity_id,
            || chunk_pos.store(chunk),
            |entry, placement| {
                let previous = std::mem::replace(&mut placement.home, home);
                if previous == home {
                    return;
                }
                let mut shards = self.write_shards([previous, home].into_iter());
                shards.edit(previous, |index| {
                    index.homes.remove(&entity_id);
                    index.navigating.remove(&entity_id);
                });
                shards.edit(home, |index| {
                    index.homes.insert(entity_id, entry.clone());
                    if placement.navigating {
                        index.navigating.insert(entity_id, entry.clone());
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entity::{
            Entity, ai::test_support::world, interaction::InteractionEntity,
            passive::cow::CowEntity,
        },
        world::World,
    };
    use rand::{RngExt, SeedableRng, rngs::StdRng, seq::SliceRandom};
    use std::thread::ScopedJoinHandle;

    fn ids(world: &World, area: &BoundingBox) -> Vec<i32> {
        world
            .get_entities_at_box(area)
            .iter()
            .map(|entity| entity.get_entity().entity_id)
            .collect()
    }

    #[tokio::test]
    async fn queries_follow_moves_resizes_and_registry_replacement()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let body = CowEntity::new(Entity::new(
            world.clone(),
            Vector3::new(-4.7, 64.0, 0.0),
            &EntityType::COW,
        ));
        world.entities.store(Arc::new(vec![body.clone()]));
        let area = BoundingBox::new(
            Vector3::new(-4.2, 64.0, -0.1),
            Vector3::new(-4.1, 65.0, 0.1),
        );
        assert!(ids(&world, &area).is_empty());
        assert!(
            world
                .get_entity_by_uuid(body.get_entity().entity_uuid)
                .is_some()
        );
        // A bound change within the same grid cells still changes exact membership.
        body.get_entity().set_pos(Vector3::new(-4.6, 64.0, 0.0));
        assert_eq!(ids(&world, &area), [body.get_entity().entity_id]);
        body.get_entity().set_pos(Vector3::new(8.0, 64.0, 0.0));
        assert!(ids(&world, &area).is_empty());
        body.get_entity().bounding_box.store(BoundingBox::new(
            Vector3::new(-5.0, 64.0, -13.0),
            Vector3::new(21.0, 65.0, 13.0),
        ));
        assert_eq!(ids(&world, &area), [body.get_entity().entity_id]);
        body.get_entity()
            .set_pose(pumpkin_data::entity::EntityPose::Dying);
        assert!(ids(&world, &area).is_empty());
        let replacement = InteractionEntity::new(Entity::new(
            world.clone(),
            Vector3::new(-4.0, 64.0, 0.0),
            &EntityType::INTERACTION,
        ));
        world.entities.store(Arc::new(vec![replacement.clone()]));
        assert_eq!(ids(&world, &area), [replacement.entity.entity_id]);
        assert!(
            world
                .get_entity_by_id(body.get_entity().entity_id)
                .is_none()
        );
        assert!(
            world
                .get_entity_by_uuid(body.get_entity().entity_uuid)
                .is_none()
        );
        assert!(
            world
                .get_entity_by_uuid(replacement.entity.entity_uuid)
                .is_some()
        );
        world.entities.store(Arc::new(Vec::new()));
        let removed = Arc::downgrade(&replacement);
        assert!(ids(&world, &area).is_empty());
        drop(replacement);
        assert!(removed.upgrade().is_none());
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_block_change_only_visits_the_navigating_mobs_around_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let store = &world.entities;
        let cows = [0.0, 1000.0].map(|x| {
            CowEntity::new(Entity::new(
                world.clone(),
                Vector3::new(x, 64.0, 0.0),
                &EntityType::COW,
            ))
        });
        let [near, far] = [0, 1].map(|index| cows[index].get_entity());
        store.store(Arc::new(vec![cows[0].clone(), cows[1].clone()]));
        let visited = || list_ids(store.navigating_near(&BlockPos::new(0, 64, 0)));
        assert_eq!(visited(), [near.entity_id]);

        // Still near enough for the longest routes.
        far.set_pos(Vector3::new(-150.0, 64.0, 100.0));
        assert_eq!(visited(), [near.entity_id, far.entity_id]);
        store.set_navigating(near.entity_id, false);
        assert_eq!(visited(), [far.entity_id]);
        near.set_pos(Vector3::new(200.0, 64.0, 0.0));
        assert_eq!(visited(), [far.entity_id]);
        store.set_navigating(near.entity_id, true);
        assert_eq!(visited(), [near.entity_id, far.entity_id]);
        near.set_pos(Vector3::new(300.0, 64.0, 0.0));
        store.remove(far.entity_id);
        assert!(visited().is_empty());
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn queries_keep_order_and_coverage_across_cells_and_oversized_bounds()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let near = InteractionEntity::new(Entity::new(
            world.clone(),
            Vector3::new(-0.1, 64.0, 0.0),
            &EntityType::INTERACTION,
        ));
        let wide = InteractionEntity::new(Entity::new(
            world.clone(),
            Vector3::new(100.0, 64.0, 0.0),
            &EntityType::INTERACTION,
        ));
        wide.set_width(220.0);
        world
            .entities
            .store(Arc::new(vec![wide.clone(), near.clone()]));
        let area = BoundingBox::new(Vector3::new(-1.0, 63.0, -1.0), Vector3::new(1.0, 66.0, 1.0));
        assert_eq!(
            ids(&world, &area),
            [wide.entity.entity_id, near.entity.entity_id]
        );
        let huge = BoundingBox::new(
            Vector3::new(-1e20, -1e20, -1e20),
            Vector3::new(1e20, 1e20, 1e20),
        );
        assert_eq!(
            ids(&world, &huge),
            [wide.entity.entity_id, near.entity.entity_id]
        );
        // Registry order can change independently of bounds, including island spawn ordering.
        world
            .entities
            .store(Arc::new(vec![near.clone(), wide.clone()]));
        assert_eq!(
            ids(&world, &area),
            [near.entity.entity_id, wide.entity.entity_id]
        );
        wide.set_width(1.0);
        assert_eq!(ids(&world, &area), [near.entity.entity_id]);
        let mut found = Vec::new();
        world.extend_entities_in_box_where(&mut found, usize::MAX, area, |_| true);
        assert_eq!(
            found
                .iter()
                .map(|entity| entity.get_entity().entity_id)
                .collect::<Vec<_>>(),
            [near.entity.entity_id]
        );
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn transferred_bounds_update_the_destination_index()
    -> Result<(), Box<dyn std::error::Error>> {
        let source_folder = tempfile::tempdir()?;
        let destination_folder = tempfile::tempdir()?;
        let source = world(&source_folder);
        let destination = world(&destination_folder);
        let body = CowEntity::new(Entity::new(
            source.clone(),
            Vector3::new(1.0, 64.0, 0.0),
            &EntityType::COW,
        ));
        let area = BoundingBox::new(Vector3::new(0.0, 63.0, -1.0), Vector3::new(2.0, 66.0, 1.0));
        source.entities.store(Arc::new(vec![body.clone()]));
        assert_eq!(ids(&source, &area), [body.get_entity().entity_id]);
        source.entities.store(Arc::new(Vec::new()));
        body.get_entity().set_world(destination.clone());
        destination.entities.store(Arc::new(vec![body.clone()]));
        assert_eq!(ids(&destination, &area), [body.get_entity().entity_id]);
        body.get_entity().set_pos(Vector3::new(20.0, 64.0, 0.0));
        assert!(ids(&source, &area).is_empty());
        assert!(ids(&destination, &area).is_empty());
        assert_eq!(
            ids(&destination, &area.expand(20.0, 0.0, 0.0)),
            [body.get_entity().entity_id]
        );
        source.level.shutdown().await;
        destination.level.shutdown().await;
        Ok(())
    }

    /// A bit more than two sections in each direction from the origin.
    const SPREAD: f64 = 300.0;

    fn interaction(world: &Arc<World>, pos: Vector3<f64>) -> Arc<dyn EntityBase> {
        InteractionEntity::new(Entity::new(world.clone(), pos, &EntityType::INTERACTION))
    }

    fn position(random: &mut StdRng, center: Vector3<f64>, spread: f64) -> Vector3<f64> {
        center
            + Vector3::new(
                random.random_range(-spread..spread),
                random.random_range(0.0..80.0),
                random.random_range(-spread..spread),
            )
    }

    /// Mostly a nearby step, sometimes a teleport, sometimes new bounds too big for the cells.
    fn change(random: &mut StdRng, entity: &Entity, center: Vector3<f64>, spread: f64) {
        match random.random_range(0..10) {
            0..6 => entity.set_pos(entity.pos.load() + position(random, Vector3::default(), 3.0)),
            6..9 => entity.set_pos(position(random, center, spread)),
            _ => {
                let size = [1.0, 40.0][random.random_range(0..2)];
                let bounds = BoundingBox::new(entity.pos.load(), entity.pos.load());
                entity.bounding_box.store(bounds.expand_all(size));
            }
        }
    }

    fn list_ids(entities: impl IntoIterator<Item = Arc<dyn EntityBase>>) -> Vec<i32> {
        entities
            .into_iter()
            .map(|entity| entity.get_entity().entity_id)
            .collect()
    }

    /// Compares every kind of query with a linear scan of `expected`.
    fn assert_matches_scan(
        store: &EntityStore,
        expected: &[Arc<dyn EntityBase>],
        random: &mut StdRng,
        center: Vector3<f64>,
        spread: f64,
    ) {
        let scan = |matches: &dyn Fn(&Entity) -> bool| {
            list_ids(
                expected
                    .iter()
                    .filter(|entity| matches(entity.get_entity()))
                    .cloned(),
            )
        };
        assert_eq!(list_ids(store.load().to_vec()), scan(&|_| true));
        for size in [0.5, 12.0, 150.0, 1e4, 1e20, f64::INFINITY] {
            let corner = position(random, center, spread);
            let area = BoundingBox::new(corner, corner).expand_all(size);
            assert_eq!(
                list_ids(store.query(area)),
                scan(&|entity| entity.bounding_box.load().intersects(&area)),
                "{size}"
            );
        }
        let first = section_of(center.to_block_pos().chunk_position());
        let sections: Vec<_> = (-3..=3)
            .flat_map(|x| (-3..=3).map(move |z| (first.0 + x, first.1 + z)))
            .filter(|_| random.random_bool(0.4))
            .collect();
        assert_eq!(
            list_ids(store.in_sections(&sections)),
            scan(&|entity| sections.contains(&section_of(entity.chunk_pos.load())))
        );
        for entity in expected {
            let base = entity.get_entity();
            let found = |entity: Option<Arc<dyn EntityBase>>| {
                entity.map(|entity| entity.get_entity().entity_id)
            };
            assert_eq!(found(store.by_id(base.entity_id)), Some(base.entity_id));
            assert_eq!(found(store.by_uuid(base.entity_uuid)), Some(base.entity_id));
        }
    }

    #[tokio::test]
    async fn random_changes_match_a_plain_list() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let store = &world.entities;
        let mut random = StdRng::seed_from_u64(7);
        let mut expected: Vec<Arc<dyn EntityBase>> = Vec::new();
        let center = Vector3::default();
        for round in 0..150 {
            for _ in 0..20 {
                match random.random_range(0..10) {
                    0..4 => {
                        let entity = interaction(&world, position(&mut random, center, SPREAD));
                        expected.push(entity.clone());
                        assert!(store.insert(entity));
                    }
                    4..6 if !expected.is_empty() => {
                        let entity = expected.remove(random.random_range(0..expected.len()));
                        let id = entity.get_entity().entity_id;
                        assert!(store.remove(id).is_some());
                        assert!(store.remove(id).is_none());
                        assert!(store.by_id(id).is_none());
                        assert!(store.by_uuid(entity.get_entity().entity_uuid).is_none());
                    }
                    6 if round % 10 == 0 => {
                        let gone = section_of(
                            position(&mut random, center, SPREAD)
                                .to_block_pos()
                                .chunk_position(),
                        );
                        let leaves = |entity: &dyn EntityBase| {
                            section_of(entity.get_entity().chunk_pos.load()) == gone
                        };
                        let removed = store.remove_where(leaves);
                        let kept = expected.extract_if(.., |entity| leaves(entity.as_ref()));
                        assert_eq!(list_ids(removed), list_ids(kept));
                    }
                    7 => {
                        let mut moved: Vec<_> = expected
                            .extract_if(.., |_| random.random_bool(0.1))
                            .collect();
                        moved.shuffle(&mut random);
                        store.move_to_end(list_ids(moved.clone()));
                        expected.append(&mut moved);
                    }
                    _ => {
                        for _ in 0..5 {
                            if let Some(entity) = expected.get(random.random_range(0..200)) {
                                change(&mut random, entity.get_entity(), center, SPREAD);
                            }
                        }
                    }
                }
            }
            assert_matches_scan(store, &expected, &mut random, center, SPREAD);
            for radius in [3.0, 100.0, 1e6, -5.0] {
                let corner = position(&mut random, center, SPREAD);
                let in_radius = |entity: &Arc<dyn EntityBase>| {
                    let pos = entity.get_entity().pos.load();
                    pos.squared_distance_to_vec(&corner) <= radius * radius
                };
                let mut near = store.near(&corner, radius);
                near.retain(in_radius);
                let scan = expected.iter().filter(|entity| in_radius(entity)).cloned();
                assert_eq!(list_ids(near), list_ids(scan), "{radius}");
            }
        }
        assert!(expected.len() > 100, "{}", expected.len());
        for entity in expected {
            store.remove(entity.get_entity().entity_id);
        }
        assert!(store.load().is_empty());
        assert!(store.oversized.load().is_empty());
        assert!(store.shards.iter().all(|shard| {
            shard
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        }));
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_move_that_races_the_insertion_reaches_the_index()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let store = &world.entities;
        let entity = interaction(&world, Vector3::default());
        let id = entity.get_entity().entity_id;
        let placed = std::cell::Cell::new(false);
        // The entity becomes known between the lookup and the write.
        let write = || {
            store.insert(entity.clone());
        };
        store.update(id, write, |_, _| placed.set(true));
        assert!(placed.get());
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn moves_during_insertion_and_removal_are_not_lost()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let store = &world.entities;
        let entity = interaction(&world, Vector3::default());
        let base = entity.get_entity();
        let start = std::sync::Barrier::new(2);
        for round in 0..3000 {
            let target = Vector3::new(f64::from(round % 7 - 3) * 200.0, 64.0, 0.0);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    base.set_pos(target);
                });
                start.wait();
                if store.remove(base.entity_id).is_none() {
                    store.insert(entity.clone());
                }
            });
            let present = store.by_id(base.entity_id).is_some();
            let area = base.bounding_box.load();
            assert_eq!(area.min.y, 64.0);
            assert_eq!(store.query(area).count(), usize::from(present), "{round}");
            let home = section_of(base.chunk_pos.load());
            assert_eq!(home, section_of(target.to_block_pos().chunk_position()));
            assert_eq!(
                store.in_sections(&[home]).len(),
                usize::from(present),
                "{round}"
            );
        }
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    #[expect(
        clippy::too_many_lines,
        reason = "one scenario with several kinds of threads"
    )]
    #[expect(
        clippy::needless_collect,
        reason = "all threads end before the flag is cleared"
    )]
    async fn threads_never_lose_an_entity() -> Result<(), Box<dyn std::error::Error>> {
        const THREADS: i32 = 6;

        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let store = &world.entities;
        // Walks across a section border, so its cells and its home change all the time.
        let walker = interaction(&world, Vector3::new(127.0, 64.0, 0.5));
        let walker_id = walker.get_entity().entity_id;
        assert!(store.insert(walker.clone()));
        // Two threads push these around.
        let shared: Vec<_> = (0..20)
            .map(|x| interaction(&world, Vector3::new(f64::from(x) * 16.0, 64.0, 0.0)))
            .collect();
        for entity in &shared {
            assert!(store.insert(entity.clone()));
        }
        let running = std::sync::atomic::AtomicBool::new(true);
        let kept: Vec<Vec<Arc<dyn EntityBase>>> = std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut step = 0;
                while running.load(Ordering::Relaxed) {
                    step += 1;
                    let x = 128.0 + f64::from(step % 9 - 4);
                    walker.get_entity().set_pos(Vector3::new(x, 64.0, 0.5));
                }
            });
            scope.spawn(|| {
                let area = BoundingBox::new(
                    Vector3::new(120.0, 60.0, -4.0),
                    Vector3::new(136.0, 70.0, 4.0),
                );
                let seen = |entities: Vec<i32>| {
                    assert_eq!(entities.iter().filter(|id| **id == walker_id).count(), 1);
                };
                while running.load(Ordering::Relaxed) {
                    seen(list_ids(store.query(area)));
                    seen(list_ids(store.in_sections(&[(0, 0), (1, 0)])));
                    let all = store.load();
                    seen(list_ids(all.to_vec()));
                }
            });
            let workers: Vec<_> = (0..THREADS)
                .map(|thread| {
                    let world = world.clone();
                    scope.spawn(move || {
                        let store = &world.entities;
                        let mut random = StdRng::seed_from_u64(thread as u64);
                        // Half of the threads share an area.
                        let center = Vector3::new(f64::from(thread / 2) * 2.0 * SPREAD, 0.0, 0.0);
                        let mut own: Vec<Arc<dyn EntityBase>> = Vec::new();
                        for _ in 0..3000 {
                            match random.random_range(0..8) {
                                0..2 => {
                                    let entity =
                                        interaction(&world, position(&mut random, center, SPREAD));
                                    own.push(entity.clone());
                                    assert!(store.insert(entity.clone()));
                                    let bounds = entity.get_entity().bounding_box.load();
                                    assert!(
                                        list_ids(store.query(bounds))
                                            .contains(&entity.get_entity().entity_id)
                                    );
                                }
                                2 if own.len() > 50 => {
                                    let entity = own.swap_remove(random.random_range(0..own.len()));
                                    let id = entity.get_entity().entity_id;
                                    assert!(store.remove(id).is_some());
                                    let bounds = entity.get_entity().bounding_box.load();
                                    assert!(!list_ids(store.query(bounds)).contains(&id));
                                }
                                3 => {
                                    let moved: Vec<_> = own
                                        .iter()
                                        .filter(|_| random.random_bool(0.05))
                                        .cloned()
                                        .collect();
                                    store.move_to_end(list_ids(moved));
                                }
                                _ => {
                                    if let Some(entity) = own.get(random.random_range(0..200)) {
                                        change(&mut random, entity.get_entity(), center, SPREAD);
                                    }
                                }
                            }
                        }
                        own
                    })
                })
                .collect();
            let pushers: Vec<_> = (0..2)
                .map(|seed| {
                    let shared = &shared;
                    scope.spawn(move || {
                        let mut random = StdRng::seed_from_u64(100 + seed);
                        for _ in 0..5000 {
                            let entity = shared[random.random_range(0..shared.len())].get_entity();
                            change(&mut random, entity, Vector3::default(), SPREAD);
                        }
                    })
                })
                .collect();
            let kept: Vec<_> = workers.into_iter().map(ScopedJoinHandle::join).collect();
            let pushed: Vec<_> = pushers.into_iter().map(ScopedJoinHandle::join).collect();
            // Before a failed thread panics here, or the others would run forever.
            running.store(false, Ordering::Relaxed);
            for pushed in pushed {
                pushed.unwrap();
            }
            kept.into_iter().map(|kept| kept.unwrap()).collect()
        });

        // The order across threads is up to them, so it comes from the store.
        let entities = store.load();
        let mut present = list_ids(entities.to_vec());
        present.sort_unstable();
        let mut expected = list_ids(kept.into_iter().flatten().chain(shared).chain([walker]));
        expected.sort_unstable();
        assert_eq!(present, expected);
        let mut random = StdRng::seed_from_u64(99);
        for thread in 0..THREADS / 2 {
            let center = Vector3::new(f64::from(thread) * 2.0 * SPREAD, 0.0, 0.0);
            assert_matches_scan(store, &entities, &mut random, center, SPREAD);
        }
        world.level.shutdown().await;
        Ok(())
    }
}
