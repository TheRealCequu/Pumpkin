//! Limits on how many entities of a kind may exist. They only stop new entities, nothing that
//! exists is ever removed.
//!
//! With [`EntityLimitScope::Player`] players whose simulation areas are close to each other share
//! one budget, so one player's farm doesn't use up the budget of someone far away.
//!
//! Counting every entity is too expensive for each spawn. The regions of a world share a [`Tally`],
//! which is counted anew at most once per tick, and only while a limit is reached or the last count
//! is old. In between it adds up the spawns it let through, so it can count too many but hardly ever
//! too few.

use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use arc_swap::ArcSwapOption;
use pumpkin_config::performance::{EntityLimitScope, EntityLimitsConfig};
use pumpkin_data::data_component::DataComponent;
use pumpkin_data::dimension::Dimension;
use pumpkin_data::entity::{EntityType, MobCategory};
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::tag::{self, Taggable};
use pumpkin_data::villager::VillagerProfession;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::text::TextComponent;
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::warn;
use uuid::Uuid;

use crate::entity::item::ItemEntity;
use crate::entity::passive::villager::VillagerEntity;
use crate::entity::player::TitleMode;
use crate::entity::{Entity, EntityBase};
use crate::world::World;
use crate::world::portal::{PortalProcessor, PortalType};

/// Time after which entities that were loaded, moved or removed show up in the count. Not in world
/// ages, which differ between regions.
const RECOUNT_INTERVAL: Duration = Duration::from_secs(1);
/// The same while a limit is reached. Just under a tick, as ticks don't start at exact intervals.
const FULL_RECOUNT_INTERVAL: Duration = Duration::from_millis(45);
/// Distance at which a player hears about a blocked spawn.
const WARNING_DISTANCE: f64 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Category {
    Minecarts,
    Boats,
    Projectiles,
    HostileMobs,
    Animals,
    Villagers,
    EndCrystals,
    PrimedTnt,
    FallingBlocks,
    ArmorStands,
    Items,
}

/// Index of all entities together in [`Counts`].
const GLOBAL: usize = Category::Items as usize + 1;
/// Entities of every [`Category`] and in total.
type Counts = [u32; GLOBAL + 1];

const fn count(counts: &mut Counts, category: Option<Category>) {
    counts[GLOBAL] += 1;
    if let Some(category) = category {
        counts[category as usize] += 1;
    }
}

fn add_up(sums: &mut Counts, counts: &Counts) {
    for (sum, count) in sums.iter_mut().zip(counts) {
        *sum += count;
    }
}

impl Category {
    /// `None` for entities that only count towards the global limit.
    fn of(entity: &dyn EntityBase) -> Option<Self> {
        let entity_type = entity.get_entity().entity_type;
        Some(if entity_type == &EntityType::ITEM {
            Self::Items
        } else if entity_type == &EntityType::VILLAGER
            || entity_type == &EntityType::WANDERING_TRADER
        {
            Self::Villagers
        } else if entity_type == &EntityType::ARMOR_STAND {
            Self::ArmorStands
        } else if entity.get_mob().is_some() {
            if entity_type.category == &MobCategory::MONSTER {
                Self::HostileMobs
            } else {
                Self::Animals
            }
        } else if entity.get_projectile_owner().is_some() {
            Self::Projectiles
        } else if entity_type == &EntityType::END_CRYSTAL {
            Self::EndCrystals
        } else if entity_type == &EntityType::TNT {
            Self::PrimedTnt
        } else if entity_type == &EntityType::FALLING_BLOCK {
            Self::FallingBlocks
        } else if entity_type.has_tag(&tag::EntityType::C_MINECARTS) {
            Self::Minecarts
        } else if entity_type.has_tag(&tag::EntityType::C_BOATS) {
            Self::Boats
        } else {
            return None;
        })
    }

    const fn limit(self, limits: &EntityLimitsConfig) -> Option<u32> {
        Some(match self {
            Self::Minecarts => limits.minecarts,
            Self::Boats => limits.boats,
            Self::Projectiles => limits.projectiles,
            Self::HostileMobs => limits.hostile_mobs,
            Self::Animals => limits.animals,
            Self::Villagers => limits.villagers,
            Self::EndCrystals => limits.end_crystals,
            Self::PrimedTnt => limits.primed_tnt,
            Self::FallingBlocks => limits.falling_blocks,
            Self::ArmorStands => limits.armor_stands,
            Self::Items if limits.items == 0 => return None,
            Self::Items => limits.items,
        })
    }
}

/// The square of chunks a player keeps ticking.
struct Area {
    center: Vector2<i32>,
    group: usize,
}

const fn is_within(chunk: Vector2<i32>, center: Vector2<i32>, radius: i32) -> bool {
    (chunk.x - center.x).abs() <= radius && (chunk.y - center.y).abs() <= radius
}

/// Numbers the groups of areas with at most `merge_distance` chunks between them.
fn group_areas(centers: &[Vector2<i32>], radius: i32, merge_distance: i32) -> (Vec<Area>, usize) {
    const fn root(parents: &[usize], mut index: usize) -> usize {
        while parents[index] != index {
            index = parents[index];
        }
        index
    }

    let reach = merge_distance
        .saturating_add(1)
        .saturating_add(radius.saturating_mul(2));
    let mut parents: Vec<usize> = (0..centers.len()).collect();
    for (index, center) in centers.iter().enumerate() {
        for (other, other_center) in centers.iter().enumerate().take(index) {
            if is_within(*center, *other_center, reach) {
                let (first, second) = (root(&parents, index), root(&parents, other));
                parents[first] = second;
            }
        }
    }
    let mut numbers = FxHashMap::default();
    let areas = centers
        .iter()
        .enumerate()
        .map(|(index, &center)| {
            let next = numbers.len();
            let group = *numbers.entry(root(&parents, index)).or_insert(next);
            Area { center, group }
        })
        .collect();
    (areas, numbers.len())
}

/// What a spawn counts towards.
#[derive(Clone, Copy)]
struct Spawn {
    chunk: Vector2<i32>,
    /// Id of the region that owns the chunk.
    region: u64,
    category: Option<Category>,
}

#[derive(Default)]
struct Tally {
    counted_at: Option<Instant>,
    total: Counts,
    chunks: FxHashMap<Vector2<i32>, Counts>,
    regions: FxHashMap<u64, Counts>,
    radius: i32,
    areas: Vec<Area>,
    groups: Vec<Counts>,
    /// Let through since the last count started, which may have missed them.
    spawned: Vec<Spawn>,
}

impl Tally {
    fn new(
        entities: impl Iterator<Item = (Vector2<i32>, Option<Category>)>,
        region_of: impl Fn(Vector2<i32>) -> u64,
        players: &[Vector2<i32>],
        radius: i32,
        merge_distance: i32,
    ) -> Self {
        let (areas, group_count) = group_areas(players, radius, merge_distance);
        let mut tally = Self {
            radius,
            areas,
            ..Self::default()
        };
        for (chunk, category) in entities {
            count(tally.chunks.entry(chunk).or_default(), category);
        }
        let mut groups = vec![Counts::default(); group_count];
        for (chunk, counts) in &tally.chunks {
            add_up(&mut tally.total, counts);
            add_up(tally.regions.entry(region_of(*chunk)).or_default(), counts);
            if let Some(group) = tally.group_at(*chunk) {
                add_up(&mut groups[group], counts);
            }
        }
        tally.groups = groups;
        tally
    }

    fn group_at(&self, chunk: Vector2<i32>) -> Option<usize> {
        self.areas
            .iter()
            .find(|area| is_within(chunk, area.center, self.radius))
            .map(|area| area.group)
    }

    fn add(&mut self, spawn: Spawn) {
        let Spawn {
            chunk,
            region,
            category,
        } = spawn;
        count(&mut self.total, category);
        count(self.chunks.entry(chunk).or_default(), category);
        count(self.regions.entry(region).or_default(), category);
        if let Some(group) = self.group_at(chunk) {
            count(&mut self.groups[group], category);
        }
        self.spawned.push(spawn);
    }

    /// Puts a new count in place of this one.
    fn replace(&mut self, counted: Self) {
        let old = std::mem::replace(self, counted);
        self.counted_at = Some(Instant::now());
        for spawn in old.spawned {
            self.add(spawn);
        }
    }

    /// Entities of `category` in the area around `chunk`. Where no player is near, the area is
    /// the one a player standing there would have.
    fn count_around(&self, chunk: Vector2<i32>, category: Category) -> u32 {
        self.group_at(chunk).map_or_else(
            || {
                self.chunks
                    .iter()
                    .filter(|(other, _)| is_within(**other, chunk, self.radius))
                    .map(|(_, counts)| counts[category as usize])
                    .sum()
            },
            |group| self.groups[group][category as usize],
        )
    }

    fn is_full(&self, limits: &EntityLimitsConfig, spawn: Spawn) -> bool {
        let in_region = self.regions.get(&spawn.region).copied().unwrap_or_default();
        if in_region[GLOBAL] >= limits.global {
            return true;
        }
        let Some((category, limit)) = spawn
            .category
            .and_then(|category| Some((category, category.limit(limits)?)))
        else {
            return false;
        };
        self.total[category as usize] >= limit
            && match limits.scope {
                EntityLimitScope::Player => self.count_around(spawn.chunk, category),
                EntityLimitScope::Region => in_region[category as usize],
            } >= limit
    }

    fn is_outdated(&self, limits: &EntityLimitsConfig, spawn: Spawn, now: Instant) -> bool {
        self.counted_at.is_none_or(|counted_at| {
            let age = now.saturating_duration_since(counted_at);
            age >= RECOUNT_INTERVAL || (age >= FULL_RECOUNT_INTERVAL && self.is_full(limits, spawn))
        })
    }
}

struct ExemptTypes {
    /// The address of the limits they are from. New settings are at another one, and the old ones
    /// stay where they are.
    limits: usize,
    entities: FxHashSet<u16>,
    items: FxHashSet<u16>,
}

impl ExemptTypes {
    fn new(limits: &EntityLimitsConfig) -> Self {
        let name = |id: &String| {
            let id = id.trim();
            id.strip_prefix("minecraft:").unwrap_or(id).to_string()
        };
        let unknown = |list: &str, id: &String| {
            warn!("performance.entities.limits.{list}: there is nothing called {id:?}");
        };
        Self {
            limits: std::ptr::from_ref(limits).addr(),
            entities: limits
                .exempt_entity_types
                .iter()
                .filter_map(|id| {
                    let entity_type = EntityType::from_name(&name(id));
                    if entity_type.is_none() {
                        unknown("exempt_entity_types", id);
                    }
                    entity_type
                })
                .map(|entity_type| entity_type.id)
                .collect(),
            items: limits
                .exempt_items
                .iter()
                .filter_map(|id| {
                    let item = Item::from_registry_key(&name(id));
                    if item.is_none() {
                        unknown("exempt_items", id);
                    }
                    item
                })
                .map(|item| item.id)
                .collect(),
        }
    }
}

#[derive(Default)]
pub struct EntityLimiter {
    tally: Mutex<Tally>,
    exempt: ArcSwapOption<ExemptTypes>,
    /// Time of the last warning to a player.
    warned: Mutex<FxHashMap<Uuid, Instant>>,
}

impl EntityLimiter {
    fn exempt_types(&self, limits: &EntityLimitsConfig) -> Arc<ExemptTypes> {
        self.exempt
            .load_full()
            .filter(|types| types.limits == std::ptr::from_ref(limits).addr())
            .unwrap_or_else(|| {
                let types = Arc::new(ExemptTypes::new(limits));
                self.exempt.store(Some(types.clone()));
                types
            })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What an [`ExemptionScope`] lets through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exemption {
    /// Items that belong to someone: a player's own drops, container contents, mob equipment.
    Items,
    /// Entities that replace another one or that something else depends on.
    All,
}

thread_local! {
    static EXEMPTIONS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// The open scopes of this thread.
pub fn exemptions() -> (u32, u32) {
    EXEMPTIONS.get()
}

/// Exchanges the open scopes of this thread with `exemptions`.
pub fn swap_exemptions(exemptions: &mut (u32, u32)) {
    *exemptions = EXEMPTIONS.replace(*exemptions);
}

/// Spawns on this thread ignore the limits until this is dropped.
#[must_use]
pub struct ExemptionScope {
    outer: (u32, u32),
    _not_send: std::marker::PhantomData<*const ()>,
}

impl ExemptionScope {
    pub fn enter(exemption: Exemption) -> Self {
        let (items, all) = EXEMPTIONS.get();
        Self::replace(match exemption {
            Exemption::Items => (items + 1, all),
            Exemption::All => (items, all + 1),
        })
    }

    /// The limits count again until this is dropped.
    pub fn suspend() -> Self {
        Self::replace((0, 0))
    }

    fn replace(exemptions: (u32, u32)) -> Self {
        Self {
            outer: EXEMPTIONS.replace(exemptions),
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for ExemptionScope {
    fn drop(&mut self) {
        EXEMPTIONS.set(self.outer);
    }
}

/// Components that make a stack worth more than its item.
const VALUABLE_COMPONENTS: [DataComponent; 11] = [
    DataComponent::Container,
    DataComponent::BundleContents,
    DataComponent::CustomName,
    DataComponent::Lore,
    DataComponent::Enchantments,
    DataComponent::StoredEnchantments,
    DataComponent::WrittenBookContent,
    DataComponent::WritableBookContent,
    DataComponent::BannerPatterns,
    DataComponent::PotDecorations,
    DataComponent::Profile,
];

fn is_valuable(stack: &ItemStack) -> bool {
    stack
        .patch
        .iter()
        .any(|(component, value)| value.is_some() && VALUABLE_COMPONENTS.contains(component))
}

fn is_exempt(entity: &dyn EntityBase, exempt: &ExemptTypes, world: &World) -> bool {
    let base = entity.get_entity();
    let (exempt_items, exempt_all) = EXEMPTIONS.get();
    if exempt_all > 0
        || base.entity_type == &EntityType::PLAYER
        || base.entity_type == &EntityType::EXPERIENCE_ORB
        || base.custom_name.load().is_some()
    {
        return true;
    }
    if let Some(item) = entity.get_item_entity() {
        return exempt_items > 0 || is_exempt_item(item, exempt);
    }
    if entity
        .get_projectile_owner()
        .is_some_and(|owner| owner.get_player(world).is_some())
    {
        return true;
    }
    if exempt.entities.contains(&base.entity_type.id) {
        return true;
    }
    entity
        .cast_any()
        .downcast_ref::<VillagerEntity>()
        .is_some_and(|villager| {
            let profession = lock(&villager.villager_data).profession.0;
            ![VillagerProfession::None, VillagerProfession::Nitwit]
                .map(|unemployed| unemployed as i32)
                .contains(&profession)
        })
}

fn is_exempt_item(item: &ItemEntity, exempt: &ExemptTypes) -> bool {
    if item.get_thrower().is_some() {
        return true;
    }
    let stack = lock(item.get_item_stack());
    exempt.items.contains(&stack.item.id) || is_valuable(&stack)
}

fn any_passenger(entity: &Entity, test: &mut impl FnMut(&dyn EntityBase) -> bool) -> bool {
    let passengers = lock(&entity.passengers).clone();
    passengers
        .iter()
        .any(|passenger| test(passenger.as_ref()) || any_passenger(passenger.get_entity(), test))
}

impl World {
    /// Runs `spawn` with the limit for items off, for drops that must not get lost.
    pub fn without_item_limit<T>(spawn: impl FnOnce() -> T) -> T {
        let _exempt = ExemptionScope::enter(Exemption::Items);
        spawn()
    }

    /// Whether the limits leave room for `entity`, which then counts as spawned. A player nearby
    /// is told if they don't.
    pub(crate) fn admits_spawn(&self, entity: &dyn EntityBase) -> bool {
        let base = entity.get_entity();
        let admitted = self.admits(entity, base.chunk_pos.load(), true);
        if !admitted {
            self.warn_about_entity_limit(base);
        }
        admitted
    }

    /// Like [`Self::admits_spawn`] for checking before something is used up for the entity.
    pub(crate) fn has_room_for(&self, entity: &dyn EntityBase) -> bool {
        let base = entity.get_entity();
        let admitted = self.admits(entity, base.chunk_pos.load(), false);
        if !admitted {
            self.warn_about_entity_limit(base);
        }
        admitted
    }

    fn admits(&self, entity: &dyn EntityBase, chunk: Vector2<i32>, spawns: bool) -> bool {
        let Some(server) = self.server.upgrade() else {
            return true;
        };
        let limits = &server.advanced_config.performance.entities.limits;
        if !limits.enabled {
            return true;
        }
        let spawn = Spawn {
            chunk,
            region: self.region_at(chunk).id,
            category: Category::of(entity),
        };
        let now = Instant::now();
        let mut tally = lock(&self.entity_limiter.tally);
        if tally.is_outdated(limits, spawn, now) {
            // The other regions go on with the old count meanwhile.
            tally.counted_at = Some(now);
            tally.spawned.clear();
            drop(tally);
            let simulation_distance = self.simulation_distance().get();
            let counted = self.count_entities(limits, i32::from(simulation_distance));
            tally = lock(&self.entity_limiter.tally);
            tally.replace(counted);
        }
        let mut full = tally.is_full(limits, spawn);
        if full {
            // Looking at the entity takes locks of its own.
            drop(tally);
            let exempt = self.entity_limiter.exempt_types(limits);
            full = !is_exempt(entity, &exempt, self);
            tally = lock(&self.entity_limiter.tally);
        }
        if spawns && !full {
            tally.add(spawn);
        }
        !full
    }

    fn count_entities(&self, limits: &EntityLimitsConfig, simulation_distance: i32) -> Tally {
        let players: Vec<_> = self
            .players
            .load()
            .iter()
            .map(|player| player.get_entity().chunk_pos.load())
            .collect();
        Tally::new(
            self.entities.load().iter().map(|entity| {
                (
                    entity.get_entity().chunk_pos.load(),
                    Category::of(entity.as_ref()),
                )
            }),
            |chunk| self.region_at(chunk).id,
            &players,
            simulation_distance,
            i32::try_from(limits.merge_distance).unwrap_or(i32::MAX),
        )
    }

    /// Whether `entity` may use the portal now: a region only sends off so many entities per
    /// second, and none into a full area. Checked before the expensive search for the exit.
    pub(crate) fn admits_transfer(
        &self,
        entity: &dyn EntityBase,
        portal: &PortalProcessor,
    ) -> bool {
        let Some(server) = self.server.upgrade() else {
            return true;
        };
        let limits = &server.advanced_config.performance.entities.limits;
        let base = entity.get_entity();
        let carries_player =
            || any_passenger(base, &mut |passenger| passenger.get_player().is_some());
        if !limits.enabled
            || entity.get_player().is_some()
            || entity
                .get_projectile_owner()
                .is_some_and(|owner| owner.get_player(self).is_some())
            || carries_player()
        {
            return true;
        }
        let region = self.current_region();
        let rate = limits.portal_transfers_per_second;
        let rate_reached = || {
            let mut transfers = lock(&region.portal_transfers);
            transfers.take_if(|(start, _)| start.elapsed() >= Duration::from_secs(1));
            transfers.is_some_and(|(_, count)| count >= rate)
        };
        // A gateway stays in the same world, so it doesn't add to the counts there.
        let has_room = |entity: &dyn EntityBase| {
            portal.portal_type == PortalType::EndGateway
                || portal.destination_world.admits(
                    entity,
                    self.transfer_target(portal).chunk_position(),
                    false,
                )
        };
        if (rate > 0 && rate_reached())
            || !has_room(entity)
            || any_passenger(base, &mut |passenger| !has_room(passenger))
        {
            self.warn_about_entity_limit(base);
            return false;
        }
        lock(&region.portal_transfers)
            .get_or_insert_with(|| (Instant::now(), 0))
            .1 += 1;
        true
    }

    /// Roughly where the portal leads to.
    fn transfer_target(&self, portal: &PortalProcessor) -> BlockPos {
        let destination = &portal.destination_world;
        if portal.portal_type == PortalType::End {
            if destination.dimension == Dimension::THE_END {
                crate::world::portal::end::EndPortal::END_SPAWN_POINT
            } else {
                destination.get_spawn_location().0
            }
        } else {
            let scale = self.dimension.coordinate_scale / destination.dimension.coordinate_scale;
            let entry = portal.entry_position.0;
            BlockPos::floored(
                f64::from(entry.x) * scale,
                f64::from(entry.y),
                f64::from(entry.z) * scale,
            )
        }
    }

    fn warn_about_entity_limit(&self, entity: &Entity) {
        let Some(server) = self.server.upgrade() else {
            return;
        };
        let limits = &server.advanced_config.performance.entities.limits;
        let cooldown = Duration::from_millis(50) * limits.warning_cooldown_ticks;
        let now = Instant::now();
        let position = entity.pos.load();
        let player = {
            let mut warned = lock(&self.entity_limiter.warned);
            warned.retain(|_, then| now.saturating_duration_since(*then) < cooldown);
            self.players.load().iter().find_map(|player| {
                let is_near = player.position().squared_distance_to_vec(&position)
                    <= WARNING_DISTANCE * WARNING_DISTANCE;
                if !is_near || warned.contains_key(&player.gameprofile.id) {
                    return None;
                }
                warned.insert(player.gameprofile.id, now);
                Some(player.clone())
            })
        };
        if let Some(player) = player {
            player.show_title(
                &TextComponent::text("Entity limit reached in this area").flame(),
                &TitleMode::ActionBar,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        block::{
            BlockHitResult, OnScheduledTickArgs,
            blocks::composter::ComposterBlock,
            entities::{
                brewing_stand::BrewingStandBlockEntity, campfire::CampfireBlockEntity,
                jukebox::JukeboxBlockEntity,
            },
        },
        command::CommandSender,
        entity::{
            ai::test_support,
            decoration::{item_frame::ItemFrameEntity, leash_knot::LeashKnotEntity},
            mob::enderman::EndermanEntity,
            r#type::from_type,
        },
    };
    use pumpkin_data::{
        Block, BlockDirection, BlockStateId,
        block_properties::DriedGhastLikeProperties,
        damage::DamageType,
        data_component_impl::{EquipmentSlot, PotionContentsImpl},
        potion::Potion,
    };
    use pumpkin_nbt::compound::NbtCompound;
    use pumpkin_util::math::vector3::Vector3;
    use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
    use std::sync::atomic::Ordering;

    impl World {
        /// Keeps the entities from being counted, so only what the limits let through counts.
        pub(crate) fn hold_entity_count(&self) {
            let later = Instant::now() + Duration::from_hours(1);
            lock(&self.entity_limiter.tally).counted_at = Some(later);
        }
    }

    fn spawn(x: i32, category: Category) -> Spawn {
        Spawn {
            chunk: Vector2::new(x, 0),
            region: 0,
            category: Some(category),
        }
    }

    #[test]
    fn a_new_count_includes_what_spawned_meanwhile() {
        let limits = EntityLimitsConfig {
            animals: 1,
            ..EntityLimitsConfig::default()
        };
        let cow = spawn(0, Category::Animals);
        let mut tally = Tally::default();
        tally.add(cow);
        tally.replace(Tally::default());
        assert!(tally.is_full(&limits, cow));
    }

    #[test]
    fn players_share_a_budget_only_with_areas_nearby() {
        let limits = EntityLimitsConfig {
            animals: 10,
            merge_distance: 3,
            ..EntityLimitsConfig::default()
        };
        let chunk = |x| Vector2::new(x, 0);
        // With a radius of two there are two chunks between the first areas and four between
        // the last ones.
        let players = [chunk(0), chunk(7), chunk(16)];
        let animals = |x, count| (0..count).map(move |_| (chunk(x), Some(Category::Animals)));
        let tally = Tally::new(animals(0, 6).chain(animals(7, 4)), |_| 0, &players, 2, 3);

        assert_eq!(tally.groups.len(), 2);
        let is_full = |x, category| tally.is_full(&limits, spawn(x, category));
        assert!(is_full(2, Category::Animals));
        assert!(is_full(9, Category::Animals));
        assert!(!is_full(16, Category::Animals));
        assert!(!is_full(100, Category::Animals));
        assert!(!is_full(0, Category::Villagers));
    }

    #[tokio::test]
    async fn a_reached_limit_stops_only_replaceable_entities()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let limits = &server.advanced_config.performance.entities.limits;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        world.hold_entity_count();
        let position = Vector3::new(8.0, 64.0, 8.0);
        let cow = || from_type(&EntityType::COW, position, &world, Uuid::new_v4());
        let item = |item: &'static Item| {
            let entity = Entity::new(world.clone(), position, &EntityType::ITEM);
            ItemEntity::new(entity, ItemStack::new(1, item))
        };

        let another_cow = cow();
        let admitted = (0..1000)
            .filter(|_| world.admits_spawn(another_cow.as_ref()))
            .count();
        assert_eq!(admitted, limits.animals as usize);
        let named_cow = cow();
        named_cow.set_custom_name(TextComponent::text("Berta"));
        assert!(world.admits_spawn(named_cow.as_ref()));

        let dirt = item(&Item::DIRT);
        while world.admits_spawn(&dirt) {}
        assert!(world.admits_spawn(&item(&Item::NETHERITE_INGOT)));
        let own_drop = item(&Item::DIRT);
        own_drop.set_thrower(Uuid::new_v4());
        assert!(world.admits_spawn(&own_drop));
        let exempt = ExemptionScope::enter(Exemption::Items);
        assert!(world.admits_spawn(&dirt));
        assert!(!world.admits_spawn(another_cow.as_ref()));
        let suspended = ExemptionScope::suspend();
        assert!(!world.admits_spawn(&dirt));
        drop(suspended);
        assert!(world.admits_spawn(&dirt));
        drop(exempt);
        assert!(!world.admits_spawn(&dirt));
        Ok(())
    }

    /// Takes all entities out of the world. Items go by the name of the item.
    fn take_entities(world: &World) -> Vec<&'static str> {
        let mut names: Vec<_> = world
            .entities
            .load()
            .iter()
            .map(|entity| {
                world.remove_entity(entity.as_ref());
                entity.get_item_entity().map_or_else(
                    || entity.get_entity().entity_type.resource_name,
                    |item| lock(item.get_item_stack()).item.registry_key,
                )
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[expect(clippy::too_many_lines)]
    async fn nothing_is_used_up_for_an_entity_that_never_spawns()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server_with(&folder, |config| {
            config.performance.entities.limits.global = 0;
        })
        .await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        world
            .level
            .insert_loaded_chunk(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Limited")?;
        let pos = BlockPos::new(8, 64, 8);
        let center = Vector3::new(8.5, 64.0, 8.5);
        let set = |state: BlockStateId| {
            world.set_block_state(&pos, state, BlockFlags::NOTIFY_ALL);
        };
        let set_with_item = |block: &Block, item: &'static Item| {
            set(block.default_state.id);
            let block_entity = world.get_block_entity(&pos).ok_or("no block entity")?;
            let inventory = block_entity.get_inventory().ok_or("no inventory")?;
            inventory.set_stack(0, ItemStack::new(1, item));
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        let run_scheduled_tick = || {
            let (block, state) = world.get_block_and_state(&pos);
            if let Some(behaviour) = world.block_registry.get_pumpkin_block(block.id) {
                behaviour.on_scheduled_tick(OnScheduledTickArgs {
                    world: &world,
                    block,
                    state_id: state.id,
                    position: &pos,
                });
            }
        };
        let mut appeared = Vec::new();
        let mut note = |what| appeared.push((what, take_entities(&world)));

        world.drop_stack(&pos, ItemStack::new(1, &Item::DIRT));
        note("a dropped item");
        World::without_item_limit(|| world.drop_stack(&pos, ItemStack::new(1, &Item::DIRT)));
        note("an item dropped by a plugin");

        set_with_item(&Block::CRAFTER, &Item::OAK_LOG)?;
        run_scheduled_tick();
        note("crafter");
        set_with_item(&Block::JUKEBOX, &Item::MUSIC_DISC_CAT)?;
        set(BlockStateId::AIR);
        note("jukebox");
        set_with_item(&Block::JUKEBOX, &Item::MUSIC_DISC_CAT)?;
        world
            .get_block_entity(&pos)
            .ok_or("no block entity")?
            .as_any()
            .downcast_ref::<JukeboxBlockEntity>()
            .ok_or("no jukebox")?
            .pop_out_the_item(&world);
        note("disc taken by hand");
        set(Block::CAMPFIRE.default_state.id);
        let campfire = world.get_block_entity(&pos).ok_or("no block entity")?;
        let slots = campfire
            .as_any()
            .downcast_ref::<CampfireBlockEntity>()
            .ok_or("no campfire")?;
        *lock(&slots.items[0]) = ItemStack::new(1, &Item::BEEF);
        *lock(&slots.cooking_total_times[0]) = 1;
        campfire.tick(&world);
        note("campfire");
        set(Block::COMPOSTER.default_state.id);
        let enderman = from_type(&EntityType::ENDERMAN, center, &world, Uuid::new_v4());
        ComposterBlock::extract_produce(
            enderman.as_ref(),
            world.get_block_state_id(&pos),
            &world,
            &pos,
        );
        note("composter");

        enderman
            .cast_any()
            .downcast_ref::<EndermanEntity>()
            .ok_or("no enderman")?
            .set_carried_block(Some(Block::DIRT.default_state.id));
        enderman.get_mob().ok_or("no mob")?.drop_inventory();
        note("enderman");
        let zombie = from_type(&EntityType::ZOMBIE, center, &world, Uuid::new_v4());
        let zombie = zombie.get_mob().ok_or("no mob")?.get_mob_entity();
        zombie.set_item_slot(&EquipmentSlot::MAIN_HAND, ItemStack::new(1, &Item::STICK));
        zombie.set_guaranteed_drop(&EquipmentSlot::MAIN_HAND);
        zombie.drop_preserved_equipment();
        note("equipment of a converted mob");
        let frame = Entity::new(world.clone(), center, &EntityType::ITEM_FRAME);
        let frame = ItemFrameEntity::new(frame);
        frame.set_item(ItemStack::new(1, &Item::DIAMOND), false);
        frame.drop_item(None, true);
        note("item frame");

        let mut ghast = DriedGhastLikeProperties::default(&Block::DRIED_GHAST);
        ghast.hydration = 3;
        ghast.waterlogged = true;
        set(ghast.to_state_id(&Block::DRIED_GHAST));
        run_scheduled_tick();
        note("dried ghast");
        world.set_block_state(
            &pos.down(),
            Block::WATER.default_state.id,
            BlockFlags::NOTIFY_LISTENERS,
        );
        set(Block::FROGSPAWN.default_state.id);
        run_scheduled_tick();
        note("frogspawn");
        set(Block::COPPER_GOLEM_STATUE.default_state.id);
        world.block_registry.use_with_item(
            &Block::COPPER_GOLEM_STATUE,
            &player,
            &pos,
            &BlockHitResult {
                face: &BlockDirection::Up,
                cursor_pos: &Vector3::default(),
            },
            &mut ItemStack::new(1, &Item::IRON_AXE),
            &EquipmentSlot::MAIN_HAND,
            &server,
            &world,
        );
        note("copper golem statue");
        let mut vindicator = NbtCompound::new();
        vindicator.put_string("id", "minecraft:vindicator".to_string());
        world.spawn_structure_entity(vindicator, None, false);
        note("mob of a structure");

        LeashKnotEntity::create_knot(&world, pos);
        note("leash knot");
        let boat = from_type(&EntityType::OAK_BOAT, center, &world, Uuid::new_v4());
        boat.damage_with_context(boat.as_ref(), 10.0, DamageType::GENERIC, None, None, None);
        note("boat");
        let cart = from_type(&EntityType::MINECART, center, &world, Uuid::new_v4());
        cart.damage_with_context(cart.as_ref(), 10.0, DamageType::GENERIC, None, None, None);
        note("minecart");
        let cow = from_type(&EntityType::COW, center, &world, Uuid::new_v4());
        cow.get_entity().attach_leash(&boat);
        assert!(cow.get_entity().drop_leash(
            crate::plugin::api::events::entity::entity_unleash::UnleashReason::Unknown
        ));
        note("lead");
        server.command_dispatcher.load().handle_command(
            &CommandSender::Dummy.into_source(&server),
            "summon item 8 64 8 {Item:{id:\"minecraft:dirt\",count:1}}",
        );
        note("summoned item");
        set(Block::BREWING_STAND.default_state.id);
        let stand = world.get_block_entity(&pos).ok_or("no block entity")?;
        let inventory = stand.clone().get_inventory().ok_or("no inventory")?;
        let mut potion = ItemStack::new(1, &Item::SPLASH_POTION);
        potion.set_data_component(PotionContentsImpl {
            potion_id: Some(i32::from(Potion::AWKWARD.id)),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        });
        inventory.set_stack(0, potion);
        inventory.set_stack(3, ItemStack::new(2, &Item::DRAGON_BREATH));
        stand
            .as_any()
            .downcast_ref::<BrewingStandBlockEntity>()
            .ok_or("no brewing stand")?
            .brew_time
            .store(1, Ordering::Relaxed);
        stand.tick(&world);
        note("brewing stand");

        let expected: Vec<(&str, Vec<&str>)> = vec![
            ("a dropped item", vec![]),
            ("an item dropped by a plugin", vec!["dirt"]),
            ("crafter", vec!["oak_planks"]),
            ("jukebox", vec!["music_disc_cat"]),
            ("disc taken by hand", vec!["music_disc_cat"]),
            ("campfire", vec!["cooked_beef"]),
            ("composter", vec!["bone_meal"]),
            ("enderman", vec!["dirt"]),
            ("equipment of a converted mob", vec!["stick"]),
            ("item frame", vec!["diamond", "item_frame"]),
            ("dried ghast", vec!["happy_ghast"]),
            ("frogspawn", vec!["tadpole"]),
            ("copper golem statue", vec!["copper_golem"]),
            ("mob of a structure", vec!["vindicator"]),
            ("leash knot", vec!["leash_knot"]),
            ("boat", vec!["oak_boat"]),
            ("minecart", vec!["minecart"]),
            ("lead", vec!["lead"]),
            ("summoned item", vec!["dirt"]),
            ("brewing stand", vec!["glass_bottle"]),
        ];
        assert_eq!(appeared, expected);
        Ok(())
    }
}
