//! Groups active chunks into regions.
//!
//! # Terms
//! - Section: a square of `2^section_shift` chunks per side, the unit regions are made of.
//! - Ticket: a reason for a chunk to be simulated. A section with tickets is *occupied*.
//! - Claim: every occupied section claims itself and the sections within `padding` around it.
//!   A region owns all sections its occupied sections claim, so simulation near the edge of a
//!   region still stays inside it.
//!
//! # Rules
//! - A section has at most one owner.
//! - When a new claim touches sections of several regions, those regions have to merge. A region
//!   that is ticking right now cannot be changed, so the merge waits until neither side ticks,
//!   and a region with a waiting merge does not start another tick.
//! - A region is only split between its ticks, and only after some of its sections died.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use dashmap::DashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

/// Section coordinates (x, z).
pub type Section = (i32, i32);

/// Sections are `2^SECTION_SHIFT` chunks wide unless configured otherwise.
pub const SECTION_SHIFT: u32 = 3;

/// The section of a chunk for the default section size.
#[must_use]
pub const fn section_of(chunk_x: i32, chunk_z: i32) -> Section {
    (chunk_x >> SECTION_SHIFT, chunk_z >> SECTION_SHIFT)
}

/// Maps a section to the index of the region that takes it over in a split.
pub type SectionMap = FxHashMap<Section, usize>;

#[derive(Clone, Copy, Debug)]
pub struct RegionizerConfig {
    /// Sections are `2^section_shift` chunks wide.
    pub section_shift: u32,
    /// How many sections around an occupied section belong to its region.
    pub padding: i32,
    /// How many ticks a region keeps abandoned sections before it drops them and maybe splits.
    pub split_interval: u64,
}

impl Default for RegionizerConfig {
    fn default() -> Self {
        Self {
            section_shift: SECTION_SHIFT,
            padding: 1,
            split_interval: 40,
        }
    }
}

/// What a region stores. Merges and splits happen while none of the regions involved ticks.
pub trait RegionData: Send + Sync + Sized + 'static {
    /// Moves everything out of `from`, which is dead afterwards.
    fn merge(&self, from: &Self);
    /// Hands the data of the sections in `sections` to `parts[index]`. `self` keeps the rest.
    fn split(&self, sections: &SectionMap, parts: &[Arc<Region<Self>>]);
}

/// Told about changes to the set of regions, with the regionizer locked. Implementations must
/// not call back into it.
pub trait RegionHooks<D: RegionData>: Send + Sync {
    /// `region` exists and can be scheduled.
    fn created(&self, region: &Arc<Region<D>>);
    /// `region` can start ticking again after it had to wait for a merge.
    fn ready(&self, region: &Arc<Region<D>>);
    fn removed(&self, region: &Arc<Region<D>>);
}

pub struct Region<D> {
    pub id: u64,
    pub data: D,
    alive: AtomicBool,
    /// Bumped whenever sections were added or removed.
    revision: AtomicU64,
}

impl<D> Region<D> {
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Changes whenever the region gained or lost sections.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
}

struct SectionEntry {
    tickets: u32,
    /// Occupied sections within padding, including this one.
    claims: u32,
    region: u64,
}

struct RegionEntry<D> {
    region: Arc<Region<D>>,
    sections: FxHashSet<Section>,
    /// Regions this one has to merge with. Always symmetric.
    pending: FxHashSet<u64>,
    /// Sections without claims.
    dead: usize,
    ticking: bool,
    ticks_since_cleanup: u64,
}

struct Inner<D> {
    regions: FxHashMap<u64, RegionEntry<D>>,
    sections: FxHashMap<Section, SectionEntry>,
}

type DataFactory<D> = Box<dyn Fn(u64) -> D + Send + Sync>;

pub struct Regionizer<D: RegionData> {
    config: RegionizerConfig,
    inner: Mutex<Inner<D>>,
    /// Lock-free view of `Inner::sections` for lookups from any thread.
    owners: DashMap<Section, Arc<Region<D>>, FxBuildHasher>,
    next_id: AtomicU64,
    new_data: DataFactory<D>,
    hooks: Arc<dyn RegionHooks<D>>,
}

impl<D: RegionData> Regionizer<D> {
    pub fn new(
        config: RegionizerConfig,
        hooks: Arc<dyn RegionHooks<D>>,
        new_data: impl Fn(u64) -> D + Send + Sync + 'static,
    ) -> Self {
        Self {
            config,
            inner: Mutex::new(Inner {
                regions: FxHashMap::default(),
                sections: FxHashMap::default(),
            }),
            owners: DashMap::default(),
            next_id: AtomicU64::new(1),
            new_data: Box::new(new_data),
            hooks,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<D>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[must_use]
    pub const fn section_of(&self, chunk_x: i32, chunk_z: i32) -> Section {
        (
            chunk_x >> self.config.section_shift,
            chunk_z >> self.config.section_shift,
        )
    }

    /// The region that owns the chunk. The answer can be outdated as soon as it is returned,
    /// unless the caller is ticking that region.
    #[must_use]
    pub fn region_at(&self, chunk_x: i32, chunk_z: i32) -> Option<Arc<Region<D>>> {
        self.owners
            .get(&self.section_of(chunk_x, chunk_z))
            .map(|entry| entry.value().clone())
    }

    /// The id of the region that owns the chunk, without touching the region's reference count.
    #[must_use]
    pub fn owner_id(&self, chunk_x: i32, chunk_z: i32) -> Option<u64> {
        self.owners
            .get(&self.section_of(chunk_x, chunk_z))
            .map(|owner| owner.id)
    }

    /// Whether `region` owns the chunk.
    #[must_use]
    pub fn owns(&self, region: &Region<D>, chunk_x: i32, chunk_z: i32) -> bool {
        self.owner_id(chunk_x, chunk_z) == Some(region.id)
    }

    #[must_use]
    pub fn regions(&self) -> Vec<Arc<Region<D>>> {
        self.lock()
            .regions
            .values()
            .map(|entry| entry.region.clone())
            .collect()
    }

    #[must_use]
    pub fn region_count(&self) -> usize {
        self.lock().regions.len()
    }

    /// The sections `region` owns, sorted.
    #[must_use]
    pub fn sections_of(&self, region: &Region<D>) -> Vec<Section> {
        let mut sections: Vec<_> = self
            .lock()
            .regions
            .get(&region.id)
            .map(|entry| entry.sections.iter().copied().collect())
            .unwrap_or_default();
        sections.sort_unstable();
        sections
    }

    /// Adds and removes tickets in one step. Additions go first, so a region whose tickets only
    /// move keeps its sections.
    pub fn update_tickets(
        &self,
        added: impl IntoIterator<Item = (i32, i32)>,
        removed: impl IntoIterator<Item = (i32, i32)>,
    ) {
        let mut inner = self.lock();
        for (x, z) in added {
            self.add_ticket(&mut inner, self.section_of(x, z));
        }
        for (x, z) in removed {
            let section = self.section_of(x, z);
            self.remove_ticket(&mut inner, section);
            // A region that lost its last claim while idle has no tick that cleans it up.
            if let Some(id) = inner.sections.get(&section).map(|entry| entry.region)
                && inner.regions.get(&id).is_some_and(|entry| {
                    !entry.ticking && entry.pending.is_empty() && entry.dead == entry.sections.len()
                })
            {
                self.remove_region(&mut inner, id);
            }
        }
    }

    fn ring(&self, (x, z): Section) -> impl Iterator<Item = Section> + use<D> {
        let padding = self.config.padding;
        (-padding..=padding)
            .flat_map(move |dx| (-padding..=padding).map(move |dz| (x + dx, z + dz)))
    }

    fn add_ticket(&self, inner: &mut Inner<D>, section: Section) {
        if let Some(entry) = inner.sections.get_mut(&section)
            && entry.tickets > 0
        {
            entry.tickets += 1;
            return;
        }

        let mut touched: Vec<u64> = Vec::new();
        let mut unowned: Vec<Section> = Vec::new();
        // The owner of the section itself comes first and becomes the owner of new sections.
        if let Some(entry) = inner.sections.get(&section) {
            touched.push(entry.region);
        }
        for claimed in self.ring(section) {
            match inner.sections.get_mut(&claimed) {
                Some(entry) => {
                    entry.claims += 1;
                    if entry.claims == 1
                        && let Some(region) = inner.regions.get_mut(&entry.region)
                    {
                        region.dead -= 1;
                    }
                    if !touched.contains(&entry.region) {
                        touched.push(entry.region);
                    }
                }
                None => unowned.push(claimed),
            }
        }

        let owner = match touched.first() {
            Some(&owner) => owner,
            None => self.create_region(inner),
        };
        for claimed in unowned {
            inner.sections.insert(
                claimed,
                SectionEntry {
                    tickets: 0,
                    claims: 1,
                    region: owner,
                },
            );
            self.assign(inner, claimed, owner);
        }
        if let Some(entry) = inner.sections.get_mut(&section) {
            entry.tickets = 1;
        }

        for &other in touched.iter().skip(1) {
            Self::link(inner, owner, other);
        }
        if touched.len() > 1 {
            self.run_merges(inner, owner);
        }
    }

    fn remove_ticket(&self, inner: &mut Inner<D>, section: Section) {
        let Some(entry) = inner.sections.get_mut(&section) else {
            debug_assert!(false, "removed a ticket that was never added");
            return;
        };
        if entry.tickets == 0 {
            debug_assert!(false, "removed more tickets than were added");
            return;
        }
        entry.tickets -= 1;
        if entry.tickets > 0 {
            return;
        }
        for claimed in self.ring(section) {
            if let Some(entry) = inner.sections.get_mut(&claimed) {
                entry.claims -= 1;
                if entry.claims == 0
                    && let Some(region) = inner.regions.get_mut(&entry.region)
                {
                    region.dead += 1;
                }
            }
        }
    }

    fn create_region(&self, inner: &mut Inner<D>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let region = Arc::new(Region {
            id,
            data: (self.new_data)(id),
            alive: AtomicBool::new(true),
            revision: AtomicU64::new(0),
        });
        self.hooks.created(&region);
        inner.regions.insert(
            id,
            RegionEntry {
                region,
                sections: FxHashSet::default(),
                pending: FxHashSet::default(),
                dead: 0,
                ticking: false,
                ticks_since_cleanup: 0,
            },
        );
        id
    }

    /// Makes `id` the owner of `section`, which must already have its entry.
    fn assign(&self, inner: &mut Inner<D>, section: Section, id: u64) {
        if let Some(entry) = inner.regions.get_mut(&id) {
            entry.sections.insert(section);
            entry.region.revision.fetch_add(1, Ordering::Release);
            self.owners.insert(section, entry.region.clone());
        }
    }

    fn link(inner: &mut Inner<D>, a: u64, b: u64) {
        if a == b {
            return;
        }
        if let Some(entry) = inner.regions.get_mut(&a) {
            entry.pending.insert(b);
        }
        if let Some(entry) = inner.regions.get_mut(&b) {
            entry.pending.insert(a);
        }
    }

    /// Merges `id` with every region it waits for that is not ticking. When nothing is left to
    /// wait for, tells the hooks, or removes the region if it lost all its tickets meanwhile.
    fn run_merges(&self, inner: &mut Inner<D>, id: u64) {
        let mut current = id;
        loop {
            let Some(entry) = inner.regions.get(&current) else {
                return;
            };
            if entry.ticking {
                return;
            }
            let Some(other) = entry
                .pending
                .iter()
                .copied()
                .find(|other| inner.regions.get(other).is_some_and(|other| !other.ticking))
            else {
                break;
            };
            current = self.merge(inner, current, other);
        }
        let Some(entry) = inner.regions.get(&current) else {
            return;
        };
        if !entry.pending.is_empty() {
            return;
        }
        if entry.dead == entry.sections.len() {
            self.remove_region(inner, current);
        } else {
            self.hooks.ready(&entry.region);
        }
    }

    /// Merges the smaller region into the larger one and returns the survivor.
    fn merge(&self, inner: &mut Inner<D>, a: u64, b: u64) -> u64 {
        let size = |id: &u64| {
            inner
                .regions
                .get(id)
                .map_or(0, |entry| entry.sections.len())
        };
        let (into, from) = if size(&a) >= size(&b) { (a, b) } else { (b, a) };
        let Some(dying) = inner.regions.remove(&from) else {
            return into;
        };
        for &section in &dying.sections {
            if let Some(entry) = inner.sections.get_mut(&section) {
                entry.region = into;
            }
        }
        for &other in &dying.pending {
            if let Some(entry) = inner.regions.get_mut(&other) {
                entry.pending.remove(&from);
            }
            Self::link(inner, into, other);
        }
        if let Some(target) = inner.regions.get_mut(&into) {
            for &section in &dying.sections {
                target.sections.insert(section);
                self.owners.insert(section, target.region.clone());
            }
            target.dead += dying.dead;
            // The survivor owns the sections before the data moves, so work that arrives in
            // between and finds `from` closed looks up the owner again and reaches `into`.
            dying.region.alive.store(false, Ordering::Release);
            target.region.data.merge(&dying.region.data);
            target.region.revision.fetch_add(1, Ordering::Release);
        }
        self.hooks.removed(&dying.region);
        into
    }

    fn remove_region(&self, inner: &mut Inner<D>, id: u64) {
        let Some(entry) = inner.regions.remove(&id) else {
            return;
        };
        for section in entry.sections {
            inner.sections.remove(&section);
            self.owners.remove(&section);
        }
        entry.region.alive.store(false, Ordering::Release);
        self.hooks.removed(&entry.region);
    }

    /// Claims the region for a tick. `false` when it is dead, already ticking, or has to wait
    /// for a merge. In the last case [`RegionHooks::ready`] follows.
    #[must_use]
    pub fn try_start_tick(&self, region: &Region<D>) -> bool {
        let mut inner = self.lock();
        let Some(entry) = inner.regions.get_mut(&region.id) else {
            return false;
        };
        if entry.ticking || !entry.pending.is_empty() {
            return false;
        }
        entry.ticking = true;
        true
    }

    /// Ends the tick, then runs merges that waited for it and splits the region if it fell
    /// apart. Returns whether the region still exists and can be scheduled again right away.
    pub fn finish_tick(&self, region: &Region<D>) -> bool {
        let mut inner = self.lock();
        let Some(entry) = inner.regions.get_mut(&region.id) else {
            return false;
        };
        entry.ticking = false;
        entry.ticks_since_cleanup += 1;
        if !entry.pending.is_empty() {
            self.run_merges(&mut inner, region.id);
            // The hooks already announced the survivor if it can tick.
            return false;
        }
        if entry.dead == entry.sections.len() {
            self.remove_region(&mut inner, region.id);
            return false;
        }
        if entry.dead > 0 && entry.ticks_since_cleanup >= self.config.split_interval {
            entry.ticks_since_cleanup = 0;
            self.drop_dead_sections(&mut inner, region.id);
            self.split(&mut inner, region.id);
        }
        true
    }

    fn drop_dead_sections(&self, inner: &mut Inner<D>, id: u64) {
        let Inner { regions, sections } = inner;
        let Some(entry) = regions.get_mut(&id) else {
            return;
        };
        entry.sections.retain(|section| {
            if sections.get(section).is_some_and(|entry| entry.claims > 0) {
                return true;
            }
            sections.remove(section);
            self.owners.remove(section);
            false
        });
        entry.dead = 0;
        entry.region.revision.fetch_add(1, Ordering::Release);
    }

    /// Splits off every group of sections that no longer touches the rest.
    fn split(&self, inner: &mut Inner<D>, id: u64) {
        let Some(entry) = inner.regions.get(&id) else {
            return;
        };
        let mut groups = connected_groups(&entry.sections);
        if groups.len() < 2 {
            return;
        }
        // The largest group stays, so the least data moves.
        groups.sort_unstable_by_key(|group| std::cmp::Reverse(group.len()));
        let source = entry.region.clone();

        let mut parts = Vec::with_capacity(groups.len() - 1);
        let mut moved = SectionMap::default();
        for (index, group) in groups.iter().skip(1).enumerate() {
            let part = self.create_region(inner);
            for &section in group {
                moved.insert(section, index);
                if let Some(entry) = inner.sections.get_mut(&section) {
                    entry.region = part;
                }
                if let Some(entry) = inner.regions.get_mut(&id) {
                    entry.sections.remove(&section);
                }
                self.assign(inner, section, part);
            }
            if let Some(entry) = inner.regions.get(&part) {
                parts.push(entry.region.clone());
            }
        }
        source.revision.fetch_add(1, Ordering::Release);
        source.data.split(&moved, &parts);
    }

    /// Checks the rules in the module docs. Meant for tests.
    pub fn check_invariants(&self) -> Result<(), String> {
        let inner = self.lock();
        let mut owned = 0;
        for (id, region) in &inner.regions {
            owned += region.sections.len();
            let mut dead = 0;
            for section in &region.sections {
                let entry = inner
                    .sections
                    .get(section)
                    .ok_or_else(|| format!("region {id} owns unknown section {section:?}"))?;
                if entry.region != *id {
                    return Err(format!("section {section:?} has two owners"));
                }
                dead += usize::from(entry.claims == 0);
                if self.owners.get(section).is_none_or(|owner| owner.id != *id) {
                    return Err(format!("lookup for {section:?} is outdated"));
                }
            }
            if dead != region.dead {
                return Err(format!(
                    "region {id} counts {} dead, has {dead}",
                    region.dead
                ));
            }
            for other in &region.pending {
                let linked = inner
                    .regions
                    .get(other)
                    .is_some_and(|other| other.pending.contains(id));
                if !linked {
                    return Err(format!("region {id} waits for {other} one-sidedly"));
                }
                let both_idle =
                    !region.ticking && inner.regions.get(other).is_some_and(|other| !other.ticking);
                if both_idle {
                    return Err(format!("regions {id} and {other} should have merged"));
                }
            }
        }
        if owned != inner.sections.len() || owned != self.owners.len() {
            return Err("section count mismatch".into());
        }
        for (section, entry) in &inner.sections {
            let claims = self
                .ring(*section)
                .filter(|near| {
                    inner
                        .sections
                        .get(near)
                        .is_some_and(|near| near.tickets > 0)
                })
                .count();
            if claims as u32 != entry.claims {
                return Err(format!(
                    "section {section:?} claims {} != {claims}",
                    entry.claims
                ));
            }
            if entry.tickets == 0 {
                continue;
            }
            for claimed in self.ring(*section) {
                let owner = inner
                    .sections
                    .get(&claimed)
                    .ok_or_else(|| format!("{claimed:?} near {section:?} has no owner"))?
                    .region;
                let waiting = inner
                    .regions
                    .get(&entry.region)
                    .is_some_and(|region| region.pending.contains(&owner));
                if owner != entry.region && !waiting {
                    return Err(format!(
                        "{section:?} of region {} reaches into region {owner}",
                        entry.region
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Groups sections that touch, including diagonally.
fn connected_groups(sections: &FxHashSet<Section>) -> Vec<Vec<Section>> {
    let mut left = sections.clone();
    let mut groups = Vec::new();
    let mut queue = VecDeque::new();
    while let Some(&start) = left.iter().next() {
        left.remove(&start);
        queue.push_back(start);
        let mut group = Vec::new();
        while let Some((x, z)) = queue.pop_front() {
            group.push((x, z));
            for dx in -1..=1 {
                for dz in -1..=1 {
                    if left.remove(&(x + dx, z + dz)) {
                        queue.push_back((x + dx, z + dz));
                    }
                }
            }
        }
        groups.push(group);
    }
    groups
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use rand::{RngExt, SeedableRng, rngs::StdRng};

    use super::*;
    use crate::{Gate, RegionScheduler, TickHandle, TickOutcome, Tickable};

    /// Items at chunk positions, so lost or misplaced data shows up.
    #[derive(Default)]
    struct Items(Mutex<Vec<(i32, i32)>>);

    impl Items {
        fn lock(&self) -> MutexGuard<'_, Vec<(i32, i32)>> {
            self.0.lock().unwrap()
        }
    }

    const SHIFT: u32 = 2;

    impl RegionData for Items {
        fn merge(&self, from: &Self) {
            self.lock().append(&mut from.lock());
        }

        fn split(&self, sections: &SectionMap, parts: &[Arc<Region<Self>>]) {
            let items = std::mem::take(&mut *self.lock());
            for (x, z) in items {
                match sections.get(&(x >> SHIFT, z >> SHIFT)) {
                    Some(&part) => parts[part].data.lock().push((x, z)),
                    None => self.lock().push((x, z)),
                }
            }
        }
    }

    #[derive(Default)]
    struct Ready(Mutex<Vec<u64>>);

    impl RegionHooks<Items> for Ready {
        fn created(&self, _: &Arc<Region<Items>>) {}
        fn ready(&self, region: &Arc<Region<Items>>) {
            self.0.lock().unwrap().push(region.id);
        }
        fn removed(&self, _: &Arc<Region<Items>>) {}
    }

    fn regionizer(split_interval: u64) -> (Regionizer<Items>, Arc<Ready>) {
        let hooks = Arc::new(Ready::default());
        let config = RegionizerConfig {
            section_shift: SHIFT,
            padding: 1,
            split_interval,
        };
        let regionizer = Regionizer::new(config, hooks.clone(), |_| Items::default());
        (regionizer, hooks)
    }

    #[test]
    fn distant_tickets_make_separate_regions() {
        let (regionizer, _) = regionizer(1);
        // Occupied sections 0 and 3 claim -1..=1 and 2..=4.
        regionizer.update_tickets([(0, 0), (12, 0)], []);
        assert_eq!(regionizer.region_count(), 2);
        // Section 2 claims 1..=3 and connects them.
        regionizer.update_tickets([(8, 0)], []);
        assert_eq!(regionizer.region_count(), 1);
        regionizer.check_invariants().unwrap();
    }

    #[test]
    fn merge_waits_for_both_ticks() {
        let (regionizer, ready) = regionizer(1);
        regionizer.update_tickets([(0, 0), (12, 0)], []);
        let a = regionizer.region_at(0, 0).unwrap();
        let b = regionizer.region_at(12, 0).unwrap();
        assert!(regionizer.try_start_tick(&a));
        assert!(regionizer.try_start_tick(&b));
        regionizer.update_tickets([(8, 0)], []);
        assert_eq!(regionizer.region_count(), 2);

        assert!(!regionizer.finish_tick(&a));
        assert!(!regionizer.try_start_tick(&a), "a has to wait for b");
        assert!(ready.0.lock().unwrap().is_empty());
        assert!(!regionizer.finish_tick(&b));
        assert_eq!(regionizer.region_count(), 1);
        let survivor = regionizer.region_at(0, 0).unwrap();
        assert_eq!(*ready.0.lock().unwrap(), vec![survivor.id]);
        assert!(regionizer.try_start_tick(&survivor));
        assert_ne!(a.is_alive(), b.is_alive());
    }

    #[test]
    fn region_splits_after_the_connection_is_gone() {
        let (regionizer, _) = regionizer(3);
        regionizer.update_tickets([(0, 0), (8, 0), (16, 0)], []);
        let region = regionizer.region_at(0, 0).unwrap();
        region.data.lock().extend([(0, 0), (16, 1)]);
        regionizer.update_tickets([], [(8, 0)]);
        for tick in 0..3 {
            assert_eq!(regionizer.region_count(), 1, "split after {tick} ticks");
            assert!(regionizer.try_start_tick(&region));
            regionizer.finish_tick(&region);
        }
        // Sections 0 and 4 claim -1..=1 and 3..=5, section 2 is free.
        assert_eq!(regionizer.region_count(), 2);
        assert!(regionizer.region_at(8, 0).is_none());
        for (x, z) in [(0, 0), (16, 1)] {
            let items = regionizer.region_at(x, z).unwrap().data.lock().clone();
            assert_eq!(items, vec![(x, z)]);
        }
        regionizer.check_invariants().unwrap();
    }

    #[test]
    fn region_disappears_with_its_last_ticket() {
        let (regionizer, _) = regionizer(1);
        regionizer.update_tickets([(0, 0)], []);
        let region = regionizer.region_at(0, 0).unwrap();
        regionizer.update_tickets([], [(0, 0)]);
        assert_eq!(regionizer.region_count(), 0);
        assert!(!region.is_alive());
        assert!(!regionizer.try_start_tick(&region));
    }

    /// Nothing may depend on a further tick, which never comes once the scheduler stopped.
    #[test]
    fn region_that_lost_its_tickets_before_a_merge_disappears_with_it() {
        let (regionizer, ready) = regionizer(1);
        regionizer.update_tickets([(0, 0), (12, 0)], []);
        let ticking = regionizer.region_at(0, 0).unwrap();
        assert!(regionizer.try_start_tick(&ticking));
        regionizer.update_tickets([(8, 0)], []);
        regionizer.update_tickets([], [(0, 0), (8, 0), (12, 0)]);
        assert_eq!(regionizer.region_count(), 2);

        assert!(!regionizer.finish_tick(&ticking));
        assert_eq!(regionizer.region_count(), 0);
        assert!(ready.0.lock().unwrap().is_empty());
        regionizer.check_invariants().unwrap();
    }

    /// Random walks with overlapping ticks. Checks the rules and the data after every step.
    #[test]
    fn random_walks_keep_every_rule() {
        for seed in 0..60 {
            let mut random = StdRng::seed_from_u64(seed);
            let (regionizer, _) = regionizer(random.random_range(1..5));
            let mut walkers: Vec<(i32, i32)> = (0..random.random_range(1..12))
                .map(|_| (random.random_range(-40..40), random.random_range(-40..40)))
                .collect();
            regionizer.update_tickets(walkers.iter().copied(), []);
            for &(x, z) in &walkers {
                regionizer.region_at(x, z).unwrap().data.lock().push((x, z));
            }
            let mut ticking: Vec<Arc<Region<Items>>> = Vec::new();

            for step in 0..400 {
                if random.random_bool(0.5) {
                    let walker = random.random_range(0..walkers.len());
                    let from = walkers[walker];
                    let jump = if random.random_bool(0.02) { 40 } else { 2 };
                    let to = (
                        from.0 + random.random_range(-jump..=jump),
                        from.1 + random.random_range(-jump..=jump),
                    );
                    let source = regionizer.region_at(from.0, from.1).unwrap();
                    let position = source.data.lock().iter().position(|at| *at == from);
                    source.data.lock().swap_remove(position.unwrap());
                    regionizer.update_tickets([to], [from]);
                    regionizer
                        .region_at(to.0, to.1)
                        .unwrap()
                        .data
                        .lock()
                        .push(to);
                    walkers[walker] = to;
                } else if !ticking.is_empty() && random.random_bool(0.5) {
                    let index = random.random_range(0..ticking.len());
                    regionizer.finish_tick(&ticking.swap_remove(index));
                } else {
                    let regions = regionizer.regions();
                    let region = &regions[random.random_range(0..regions.len())];
                    if regionizer.try_start_tick(region) {
                        assert!(ticking.iter().all(|other| other.id != region.id));
                        ticking.push(region.clone());
                    }
                }

                regionizer
                    .check_invariants()
                    .unwrap_or_else(|error| panic!("seed {seed}, step {step}: {error}"));
                let mut found = Vec::new();
                for region in regionizer.regions() {
                    for &(x, z) in region.data.lock().iter() {
                        assert!(regionizer.owns(&region, x, z), "seed {seed}, step {step}");
                        found.push((x, z));
                    }
                }
                let mut expected = walkers.clone();
                expected.sort_unstable();
                found.sort_unstable();
                assert_eq!(found, expected, "seed {seed}, step {step}");
            }
        }
    }

    struct Ticking {
        regionizer: std::sync::OnceLock<Regionizer<Items>>,
        gate: Arc<Gate>,
        scheduler: RegionScheduler,
        handles: Mutex<FxHashMap<u64, TickHandle>>,
        /// Which region ticks near a section right now.
        busy: DashMap<Section, u64>,
        ticks: AtomicUsize,
        failures: Mutex<Vec<String>>,
    }

    struct Job {
        region: Arc<Region<Items>>,
        world: Arc<Ticking>,
    }

    impl Tickable for Job {
        fn tick(&self) -> TickOutcome {
            let regionizer = self.world.regionizer.get().unwrap();
            if !regionizer.try_start_tick(&self.region) {
                return TickOutcome::Blocked;
            }
            let sections = regionizer.sections_of(&self.region);
            for &section in &sections {
                if let Some(other) = self.world.busy.insert(section, self.region.id) {
                    let error = format!("{section:?} ticks in {other} and {}", self.region.id);
                    self.world.failures.lock().unwrap().push(error);
                }
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
            for section in &sections {
                self.world.busy.remove(section);
            }
            self.world.ticks.fetch_add(1, Ordering::Relaxed);
            if regionizer.finish_tick(&self.region) {
                TickOutcome::Ticked
            } else {
                TickOutcome::Parked
            }
        }

        fn period(&self) -> std::time::Duration {
            std::time::Duration::from_millis(1)
        }

        fn panicked(&self, message: &str) {
            self.world.failures.lock().unwrap().push(message.into());
        }
    }

    struct Schedule(std::sync::Weak<Ticking>);

    impl RegionHooks<Items> for Schedule {
        fn created(&self, region: &Arc<Region<Items>>) {
            let world = self.0.upgrade().unwrap();
            let job = Arc::new(Job {
                region: region.clone(),
                world: world.clone(),
            });
            let handle = world.scheduler.schedule(job);
            world.handles.lock().unwrap().insert(region.id, handle);
        }

        fn ready(&self, region: &Arc<Region<Items>>) {
            let world = self.0.upgrade().unwrap();
            let handles = world.handles.lock().unwrap();
            world.scheduler.wake(&handles[&region.id]);
        }

        fn removed(&self, region: &Arc<Region<Items>>) {
            let world = self.0.upgrade().unwrap();
            let handle = world.handles.lock().unwrap().remove(&region.id).unwrap();
            world.scheduler.cancel(&handle);
        }
    }

    /// Regions tick on real threads while their tickets move. No section may tick twice at
    /// once, no region may be forgotten after a merge or split, and none may tick while another
    /// thread has stopped them.
    #[test]
    fn concurrent_ticks_never_share_a_section() {
        let gate = Arc::new(Gate::default());
        let world = Arc::new_cyclic(|world| Ticking {
            regionizer: std::sync::OnceLock::from(Regionizer::new(
                RegionizerConfig {
                    section_shift: SHIFT,
                    padding: 1,
                    split_interval: 3,
                },
                Arc::new(Schedule(world.clone())),
                |_| Items::default(),
            )),
            scheduler: RegionScheduler::new(4, 256 * 1024, gate.clone()).unwrap(),
            gate,
            handles: Mutex::default(),
            busy: DashMap::new(),
            ticks: AtomicUsize::new(0),
            failures: Mutex::default(),
        });
        let regionizer = world.regionizer.get().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..200 {
                    let _stopped = world.gate.stop_others().unwrap();
                    assert!(world.busy.is_empty());
                    std::thread::sleep(std::time::Duration::from_micros(500));
                    assert!(world.busy.is_empty(), "a new region ticks");
                }
            });
            for thread in 0..3 {
                scope.spawn(move || {
                    let mut random = StdRng::seed_from_u64(thread);
                    let mut walkers: Vec<(i32, i32)> = (0..6)
                        .map(|_| (random.random_range(-60..60), random.random_range(-60..60)))
                        .collect();
                    regionizer.update_tickets(walkers.iter().copied(), []);
                    for _ in 0..4000 {
                        let walker = random.random_range(0..walkers.len());
                        let from = walkers[walker];
                        let to = (
                            (from.0 + random.random_range(-3..=3)).clamp(-60, 60),
                            (from.1 + random.random_range(-3..=3)).clamp(-60, 60),
                        );
                        regionizer.update_tickets([to], [from]);
                        walkers[walker] = to;
                        if random.random_bool(0.1) {
                            std::thread::sleep(std::time::Duration::from_micros(300));
                        }
                    }
                });
            }
        });

        // Every region that is left still ticks.
        for region in regionizer.regions() {
            let handle = world.handles.lock().unwrap().get(&region.id).cloned();
            let before = std::time::Instant::now();
            let ticked = || {
                !region.is_alive()
                    || handle
                        .as_ref()
                        .is_some_and(|handle| handle.stats(before.elapsed()).mspt > 0.0)
            };
            while !ticked() {
                assert!(
                    before.elapsed().as_secs() < 10,
                    "region {} is stuck",
                    region.id
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        drop(world.scheduler.pause());
        assert_eq!(*world.failures.lock().unwrap(), Vec::<String>::new());
        assert!(world.ticks.load(Ordering::Relaxed) > 500);
        regionizer.check_invariants().unwrap();
        world.scheduler.stop();
    }
}
