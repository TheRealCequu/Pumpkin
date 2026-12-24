use crate::block::PathComputationType;
use crate::entity::EntityBase;
use crate::entity::mob::spawn::{EntitySpawnReason, SpawnRuleLevel, finalize_spawn};
use crate::entity::r#type::{check_spawn_rules, from_type};
use crate::plugin::api::events::entity::creature_spawn::CreatureSpawnReason;
use crate::world::World;
use crate::world::environment::spawners_of;
use pumpkin_data::biome::Spawner;
use pumpkin_data::block_properties::CampfireLikeProperties;
use pumpkin_data::chunk::Biome;
use pumpkin_data::entity::{EntityType, MobCategory, SpawnLocation};
use pumpkin_data::fluid::Fluid;
use pumpkin_data::tag::Block::{
    MINECRAFT_CAMPFIRES, MINECRAFT_FIRE, MINECRAFT_PREVENT_MOB_SPAWNING_INSIDE,
};
use pumpkin_data::tag::Fluid::{MINECRAFT_LAVA, MINECRAFT_WATER};
use pumpkin_data::tag::Taggable;
use pumpkin_data::tag::WorldgenBiome::MINECRAFT_REDUCE_WATER_AMBIENT_SPAWNS;
use pumpkin_data::{Block, BlockDirection, BlockState, SpawnFloorPredicate};
use pumpkin_util::Difficulty;
use pumpkin_util::math::get_section_cord;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_world::chunk::{ChunkData, ChunkHeightmapType, Version};
use pumpkin_world::generation::generator::WorldGenerator;
use pumpkin_world::generation::proto_chunk::GenerationCache;
use pumpkin_world::world::BlockAccessor;
use rand::seq::IndexedRandom;
use rand::{RngExt, rng};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use uuid::Uuid;

const MAGIC_NUMBER: i32 = 17 * 17;

pub(crate) const SPAWN_DISTANCE_CHUNK: u8 = 8;

pub struct MobCounts([AtomicI32; 8]);

impl Default for MobCounts {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicI32::new(0)))
    }
}

impl fmt::Debug for MobCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|a| a.load(Relaxed)))
            .finish()
    }
}

impl Clone for MobCounts {
    fn clone(&self) -> Self {
        Self(std::array::from_fn(|i| {
            AtomicI32::new(self.0[i].load(Relaxed))
        }))
    }
}

impl MobCounts {
    #[inline]
    pub fn add(&self, category: &'static MobCategory) {
        self.0[category.id].fetch_add(1, Relaxed);
    }

    #[inline]
    pub fn remove(&self, category: &'static MobCategory) {
        self.0[category.id].fetch_sub(1, Relaxed);
    }

    #[inline]
    pub fn is_below(&self, category: &'static MobCategory, limit: i32) -> bool {
        self.0[category.id].load(Relaxed) < limit
    }
}

/// Cells of 128 blocks, vanilla's `SPAWN_DISTANCE_BLOCK`.
const PLAYER_CELL_SHIFT: i32 = 7;
const PLAYER_CELL_SQUARED: f64 = (1u32 << (2 * PLAYER_CELL_SHIFT)) as f64;

#[derive(Debug, Clone)]
struct ActiveSpawnPlayer {
    pos: Vector3<f64>,
    mob_counts: MobCounts,
}

/// The players that aren't spectators, by cell, and the mobs around each of them.
#[derive(Debug, Clone, Default)]
pub struct LocalMobCapCalculator(FxHashMap<Vector2<i32>, Vec<ActiveSpawnPlayer>>);

impl LocalMobCapCalculator {
    fn new(players: impl Iterator<Item = Vector3<f64>>) -> Self {
        let mut cells = FxHashMap::<_, Vec<_>>::default();
        for pos in players {
            cells
                .entry(Self::cell(pos.x, pos.z))
                .or_default()
                .push(ActiveSpawnPlayer {
                    pos,
                    mob_counts: MobCounts::default(),
                });
        }
        Self(cells)
    }

    fn for_world(world: &World) -> Self {
        let players = world.players.load();
        Self::new(
            players
                .iter()
                .filter(|player| !player.is_spectator())
                .map(|player| player.position()),
        )
    }

    const fn cell(x: f64, z: f64) -> Vector2<i32> {
        Vector2::new(
            (x.floor() as i32) >> PLAYER_CELL_SHIFT,
            (z.floor() as i32) >> PLAYER_CELL_SHIFT,
        )
    }

    /// At least all players that are less than a cell away.
    fn players_around(&self, x: f64, z: f64) -> impl Iterator<Item = &ActiveSpawnPlayer> {
        let cell = Self::cell(x, z);
        (cell.x - 1..=cell.x + 1)
            .flat_map(move |x| (cell.y - 1..=cell.y + 1).map(move |z| Vector2::new(x, z)))
            .filter_map(|cell| self.0.get(&cell))
            .flatten()
    }

    /// Infinite when all players are more than a cell away, which is the greatest distance that
    /// makes a difference: the `despawn_distance` of every category is at most that.
    fn nearest_player_distance_sq(&self, pos: Vector3<f64>) -> f64 {
        self.players_around(pos.x, pos.z)
            .map(|player| player.pos.squared_distance_to_vec(&pos))
            .filter(|distance| *distance <= PLAYER_CELL_SQUARED)
            .fold(f64::INFINITY, f64::min)
    }

    fn players_near(&self, chunk_pos: Vector2<i32>) -> impl Iterator<Item = &ActiveSpawnPlayer> {
        let x = f64::from((chunk_pos.x << 4) + 8);
        let z = f64::from((chunk_pos.y << 4) + 8);
        self.players_around(x, z).filter(move |player| {
            let (dx, dz) = (x - player.pos.x, z - player.pos.z);
            dx * dx + dz * dz < PLAYER_CELL_SQUARED
        })
    }

    fn add_mob(&self, chunk_pos: Vector2<i32>, category: &'static MobCategory) {
        for player in self.players_near(chunk_pos) {
            player.mob_counts.add(category);
        }
    }

    fn remove_mob(&self, chunk_pos: Vector2<i32>, category: &'static MobCategory) {
        for player in self.players_near(chunk_pos) {
            player.mob_counts.remove(category);
        }
    }

    fn can_spawn(
        &self,
        category: &'static MobCategory,
        world: &World,
        chunk_pos: Vector2<i32>,
    ) -> bool {
        let limit = world.spawn_limit(category);
        self.players_near(chunk_pos)
            .any(|player| player.mob_counts.is_below(category, limit))
    }
}

#[derive(Debug, Clone)]
struct PointCharge(BlockPos, f64);

impl PointCharge {
    /// Change in spawn potential this charge adds at `pos`.
    ///
    /// Widen before subtracting, like vanilla's `Vec3i.distSqr` does with `i2d`;
    /// multiplying in `i32` overflows past ~46341 blocks before any cast runs.
    fn get_potential_change(&self, pos: &BlockPos) -> f64 {
        let dx = self.0.0.x as f64 - pos.0.x as f64;
        let dy = self.0.0.y as f64 - pos.0.y as f64;
        let dz = self.0.0.z as f64 - pos.0.z as f64;
        let dist_sq = dx * dx + dy * dy + dz * dz;
        if dist_sq == 0.0 {
            f64::INFINITY
        } else {
            self.1 / dist_sq.sqrt()
        }
    }
}

#[derive(Default, Debug)]
struct PotentialCalculator(std::sync::Mutex<Vec<PointCharge>>);

impl Clone for PotentialCalculator {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        ))
    }
}

impl PotentialCalculator {
    pub fn add_charge(&self, pos: &BlockPos, charge: f64) {
        if charge != 0.0 {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(PointCharge(*pos, charge));
        }
    }

    pub fn remove_charge(&self, pos: &BlockPos, charge: f64) {
        if charge != 0.0 {
            let mut charges = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(idx) = charges.iter().position(|c| c.0 == *pos && c.1 == charge) {
                charges.swap_remove(idx);
            }
        }
    }

    pub fn get_potential_energy_change(&self, pos: &BlockPos, charge: f64) -> f64 {
        if charge == 0.0 {
            return 0.0;
        }
        let mut sum: f64 = 0.0;
        let charges = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for i in charges.iter() {
            sum += i.get_potential_change(pos);
        }
        sum * charge
    }
}

pub struct SpawnState {
    spawnable_chunk_count: i32,
    pub mob_category_counts: MobCounts,
    spawn_potential: PotentialCalculator,
    local_mob_cap_calculator: LocalMobCapCalculator,
}

impl Clone for SpawnState {
    fn clone(&self) -> Self {
        Self {
            spawnable_chunk_count: self.spawnable_chunk_count,
            mob_category_counts: self.mob_category_counts.clone(),
            spawn_potential: self.spawn_potential.clone(),
            local_mob_cap_calculator: self.local_mob_cap_calculator.clone(),
        }
    }
}

impl fmt::Debug for SpawnState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpawnState")
            .field("spawnable_chunk_count", &self.spawnable_chunk_count)
            .field("mob_category_counts", &self.mob_category_counts)
            .field("spawn_potential", &self.spawn_potential)
            .field("local_mob_cap_calculator", &self.local_mob_cap_calculator)
            .finish()
    }
}

impl SpawnState {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            spawnable_chunk_count: 0,
            mob_category_counts: MobCounts::default(),
            spawn_potential: PotentialCalculator::default(),
            local_mob_cap_calculator: LocalMobCapCalculator::default(),
        }
    }

    pub const fn set_spawnable_chunk_count(&mut self, count: i32) {
        self.spawnable_chunk_count = count;
    }

    pub fn add_entity(&self, world: &World, entity: &dyn EntityBase) {
        if let Some(mob) = entity.get_mob()
            && (mob.get_mob_entity().persistence_required.load(Relaxed)
                || mob.requires_custom_persistence())
        {
            return;
        }
        let base_entity = entity.get_entity();
        let entity_type = base_entity.entity_type;
        if entity_type.category == &MobCategory::MISC {
            return;
        }
        let entity_pos = base_entity.block_pos.load();
        if let Some(cost) = world
            .environment_attributes()
            .get_natural_mob_spawn_cost(entity_type, &entity_pos)
        {
            self.spawn_potential.add_charge(&entity_pos, cost.charge);
        }
        if entity.get_mob().is_some() || entity_type.mob {
            self.local_mob_cap_calculator
                .add_mob(base_entity.chunk_pos.load(), entity_type.category);
        }
        self.mob_category_counts.add(entity_type.category);
    }

    pub fn remove_entity(&self, world: &World, entity: &dyn EntityBase) {
        if let Some(mob) = entity.get_mob()
            && (mob.get_mob_entity().persistence_required.load(Relaxed)
                || mob.requires_custom_persistence())
        {
            return;
        }
        let base_entity = entity.get_entity();
        let entity_type = base_entity.entity_type;
        if entity_type.category == &MobCategory::MISC {
            return;
        }
        let entity_pos = base_entity.block_pos.load();
        if let Some(cost) = world
            .environment_attributes()
            .get_natural_mob_spawn_cost(entity_type, &entity_pos)
        {
            self.spawn_potential.remove_charge(&entity_pos, cost.charge);
        }
        if entity.get_mob().is_some() || entity_type.mob {
            self.local_mob_cap_calculator
                .remove_mob(base_entity.chunk_pos.load(), entity_type.category);
        }
        self.mob_category_counts.remove(entity_type.category);
    }

    pub fn new(chunk_count: i32, entities: &[Arc<dyn EntityBase>], world: &World) -> Self {
        let potential = PotentialCalculator::default();
        let local_mob_cap = LocalMobCapCalculator::for_world(world);
        let counter = MobCounts::default();
        for entity in entities {
            if let Some(mob) = entity.get_mob()
                && (mob.get_mob_entity().persistence_required.load(Relaxed)
                    || mob.requires_custom_persistence())
            {
                continue;
            }
            let base_entity = entity.get_entity();
            let entity_type = base_entity.entity_type;
            if entity_type.category == &MobCategory::MISC {
                continue;
            }
            let chunk_pos = base_entity.chunk_pos.load();
            let entity_pos = base_entity.block_pos.load();
            if let Some(cost) = world
                .environment_attributes()
                .get_natural_mob_spawn_cost(entity_type, &entity_pos)
            {
                potential.add_charge(&entity_pos, cost.charge);
            }
            if entity.get_mob().is_some() || entity_type.mob {
                local_mob_cap.add_mob(chunk_pos, entity_type.category);
            }
            counter.add(entity_type.category);
        }
        Self {
            spawnable_chunk_count: chunk_count,
            mob_category_counts: counter,
            spawn_potential: potential,
            local_mob_cap_calculator: local_mob_cap,
        }
    }

    #[inline]
    pub fn can_spawn_for_category_global(
        &self,
        category: &'static MobCategory,
        world: &World,
    ) -> bool {
        let limit = i64::from(world.spawn_limit(category)) * i64::from(self.spawnable_chunk_count)
            / i64::from(MAGIC_NUMBER);
        i64::from(self.mob_category_counts.0[category.id].load(Relaxed)) < limit
    }

    pub fn can_spawn_for_category_local(
        &self,
        category: &'static MobCategory,
        world: &World,
        chunk_pos: Vector2<i32>,
    ) -> bool {
        self.local_mob_cap_calculator
            .can_spawn(category, world, chunk_pos)
    }

    pub fn can_spawn(
        &self,
        entity_type: &'static EntityType,
        pos: &BlockPos,
        world: &Arc<World>,
    ) -> bool {
        world
            .environment_attributes()
            .get_natural_mob_spawn_cost(entity_type, pos)
            .is_none_or(|cost| {
                self.spawn_potential
                    .get_potential_energy_change(pos, cost.charge)
                    <= cost.energy_budget
            })
    }
}

#[must_use]
pub fn get_filtered_spawning_categories(
    state: &SpawnState,
    world: &World,
    spawn_friendlies: bool,
    spawn_enemies: bool,
    spawn_passives: bool,
) -> Vec<&'static MobCategory> {
    let mut ret = Vec::with_capacity(MobCategory::SPAWNING_CATEGORIES.len());
    for category in MobCategory::SPAWNING_CATEGORIES {
        let is_type_allowed = if category.is_friendly {
            spawn_friendlies
        } else {
            spawn_enemies
        };

        if !is_type_allowed {
            continue;
        }

        if category.is_persistent && !spawn_passives {
            continue;
        }

        if state.can_spawn_for_category_global(category, world) {
            ret.push(category);
        }
    }
    ret
}

/// Mob categories by id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CategorySet(u8);

impl CategorySet {
    pub const ALL: Self = Self(u8::MAX);

    const fn contains(self, category: &MobCategory) -> bool {
        self.0 & (1 << category.id) != 0
    }

    /// The categories that a biome of the chunk has mobs for. All of them near structures, which
    /// have their own lists.
    fn of_chunk(world: &World, pos: Vector2<i32>, chunk: &ChunkData) -> Self {
        let corner = BlockPos::new(pos.x << 4, world.min_y, pos.y << 4);
        let has_structures = world
            .level
            .with_structure_spawn_bounds(&corner, |bounds| !bounds.is_empty());
        // A lookup that failed isn't kept.
        if has_structures != Some(false) || chunk.structure_spawn_bounds.load().is_none() {
            return Self::ALL;
        }
        let mut biomes = [false; 256];
        let sections = chunk
            .section
            .biome_sections
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for section in sections.iter() {
            let _ = section.contains_matching(|biome| {
                biomes[usize::from(biome)] = true;
                false
            });
        }
        (0..=u8::MAX)
            .filter(|id| biomes[usize::from(*id)])
            .map(|id| Biome::from_id(id).map_or(Self::ALL, Self::of_biome))
            .fold(Self::default(), Self::union)
    }

    fn of_biome(biome: &'static Biome) -> Self {
        MobCategory::SPAWNING_CATEGORIES
            .into_iter()
            .filter(|category| {
                spawners_of(biome, category)
                    .iter()
                    .any(|spawner| spawner.weight > 0)
            })
            .fold(Self::default(), |set, category| {
                Self(set.0 | 1 << category.id)
            })
    }

    const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// How many chunks away from its own a spawn attempt can still pick a mob: up to four steps of
/// five blocks, and biomes reach a few blocks further.
const SPAWN_ATTEMPT_CHUNKS: i32 = 2;

/// The chunks from which a spawn attempt can get to `pos`, and the other way around.
fn around(pos: Vector2<i32>) -> impl Iterator<Item = Vector2<i32>> {
    let near = -SPAWN_ATTEMPT_CHUNKS..=SPAWN_ATTEMPT_CHUNKS;
    near.clone().flat_map(move |x| {
        near.clone()
            .map(move |z| Vector2::new(pos.x + x, pos.y + z))
    })
}

struct ChunkCategories {
    biomes: Version,
    own: CategorySet,
    in_reach: CategorySet,
    /// The last update that had the chunk.
    seen: u64,
}

/// Which categories can spawn from each chunk of a region at all. Most land has no water mobs
/// for example, and their caps never fill up there.
#[derive(Default)]
pub struct SpawnableCategories {
    chunks: FxHashMap<Vector2<i32>, ChunkCategories>,
    generator: Weak<WorldGenerator>,
    updates: u64,
}

impl SpawnableCategories {
    pub fn update(&mut self, world: &World, chunks: &[(Vector2<i32>, Arc<ChunkData>)]) {
        let generator = world.level.world_gen.load();
        if !std::ptr::eq(self.generator.as_ptr(), Arc::as_ptr(&generator)) {
            self.chunks.clear();
            self.generator = Arc::downgrade(&generator);
        }
        self.updates += 1;
        let mut changed = Vec::new();
        for (pos, chunk) in chunks {
            let biomes = chunk.section.biome_sections.version();
            if let Some(known) = self.chunks.get_mut(pos)
                && known.biomes == biomes
            {
                known.seen = self.updates;
                continue;
            }
            let new = ChunkCategories {
                biomes,
                own: CategorySet::of_chunk(world, *pos, chunk),
                in_reach: CategorySet::ALL,
                seen: self.updates,
            };
            self.chunks.insert(*pos, new);
            changed.push(*pos);
        }
        if self.chunks.len() != chunks.len() {
            self.chunks.retain(|pos, chunk| {
                let is_there = chunk.seen == self.updates;
                if !is_there {
                    changed.push(*pos);
                }
                is_there
            });
        }

        let affected: FxHashSet<_> = changed.into_iter().flat_map(around).collect();
        for pos in affected {
            // Mobs can come from the biomes of a neighbour that doesn't tick, too.
            let in_reach = around(pos)
                .map(|pos| self.chunks.get(&pos).map_or(CategorySet::ALL, |it| it.own))
                .fold(CategorySet::default(), CategorySet::union);
            if let Some(chunk) = self.chunks.get_mut(&pos) {
                chunk.in_reach = in_reach;
            }
        }
    }

    #[must_use]
    pub fn in_reach(&self, pos: Vector2<i32>) -> CategorySet {
        self.chunks
            .get(&pos)
            .map_or(CategorySet::ALL, |chunk| chunk.in_reach)
    }
}

pub fn spawn_for_chunk(
    world: &Arc<World>,
    chunk_pos: Vector2<i32>,
    chunk: &Arc<ChunkData>,
    spawn_state: &SpawnState,
    spawn_list: &Vec<&'static MobCategory>,
    in_reach: CategorySet,
    is_thundering: bool,
) {
    for category in spawn_list {
        if in_reach.contains(category)
            && spawn_state.can_spawn_for_category_local(category, world, chunk_pos)
        {
            let random_pos = get_random_pos_within(world.min_y, &chunk_pos, chunk);
            if random_pos.0.y > world.min_y {
                spawn_category_for_position(
                    category,
                    world,
                    random_pos,
                    &chunk_pos,
                    spawn_state,
                    is_thundering,
                );
            }
        }
    }
}

pub fn get_random_pos_within(
    min_y: i32,
    chunk_pos: &Vector2<i32>,
    chunk: &Arc<ChunkData>,
) -> BlockPos {
    let mut rng = rng();

    let x = (chunk_pos.x << 4) + rng.random_range(0..16);
    let z = (chunk_pos.y << 4) + rng.random_range(0..16);
    let temp_y = chunk
        .heightmap
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(ChunkHeightmapType::WorldSurface, x, z, chunk.section.min_y)
        + 1;
    let y = rng.random_range(min_y..=temp_y.max(min_y));
    BlockPos::new(x, y, z)
}

struct SpawnRegion<'a> {
    world: &'a World,
    cache: &'a dyn GenerationCache,
}

impl BlockAccessor for SpawnRegion<'_> {
    fn get_block(&self, position: &BlockPos) -> &'static Block {
        BlockAccessor::get_block(self.cache, position)
    }

    fn get_block_state(&self, position: &BlockPos) -> &'static BlockState {
        BlockAccessor::get_block_state(self.cache, position)
    }

    fn get_block_state_id(&self, position: &BlockPos) -> pumpkin_data::BlockStateId {
        BlockAccessor::get_block_state_id(self.cache, position)
    }

    fn get_block_and_state(&self, position: &BlockPos) -> (&'static Block, &'static BlockState) {
        BlockAccessor::get_block_and_state(self.cache, position)
    }
}

impl SpawnRuleLevel for SpawnRegion<'_> {
    fn world(&self) -> &World {
        self.world
    }

    fn get_sky_light_level(&self, pos: &BlockPos) -> u8 {
        self.cache.get_sky_light_level(pos)
    }

    fn get_block_light_level(&self, pos: &BlockPos) -> u8 {
        self.cache.get_block_light_level(pos)
    }

    fn get_sky_darken(&self) -> u8 {
        0
    }

    fn get_biome(&self, pos: &BlockPos) -> &'static Biome {
        self.cache
            .get_biome_for_terrain_gen(pos.0.x, pos.0.y, pos.0.z)
    }
}

/// Spawns the initial passive creatures for a newly generated chunk, like vanilla
/// `NaturalSpawner::spawnMobsForChunkGeneration`.
pub fn spawn_mobs_for_chunk_generation(
    world: &Arc<World>,
    cache: &mut dyn GenerationCache,
    biome: &'static Biome,
    chunk_x: i32,
    chunk_z: i32,
) {
    let mob_settings = &biome.spawners;
    let creatures = &mob_settings.creature;

    if !creatures.iter().any(|s| s.weight > 0) || !world.level_info.load().game_rules.spawn_mobs {
        return;
    }

    let xo = chunk_x << 4;
    let zo = chunk_z << 4;
    let cache: &dyn GenerationCache = cache;
    let region = SpawnRegion { world, cache };
    let mut rng = rng();

    while rng.random::<f32>() < biome.creature_spawn_probability {
        let Some(spawner_data) = choose_spawner(creatures, &mut rng) else {
            continue;
        };

        let count = spawner_data.min_count
            + rng.random_range(0..=(spawner_data.max_count - spawner_data.min_count).max(0));
        let name = spawner_data
            .r#type
            .strip_prefix("minecraft:")
            .unwrap_or(spawner_data.r#type);
        let Some(entity_type) = EntityType::from_name(name) else {
            continue;
        };
        if !entity_type.allowed_in_peaceful
            && world.level_info.load().difficulty == Difficulty::Peaceful
        {
            continue;
        }

        let mut x = xo + rng.random_range(0..16);
        let mut z = zo + rng.random_range(0..16);
        let start_x = x;
        let start_z = z;

        let mut group_data = None;
        for _ in 0..count {
            let mut success = false;

            for _ in 0..4 {
                if success {
                    break;
                }

                let pos = get_top_non_colliding_pos(world, cache, entity_type, x, z);

                if entity_type.summonable
                    && is_spawn_position_ok_cache(world, cache, &pos, entity_type)
                {
                    let width = f64::from(entity_type.dimension[0]);
                    let fx =
                        (f64::from(x)).clamp(f64::from(xo) + width, f64::from(xo) + 16.0 - width);
                    let fz =
                        (f64::from(z)).clamp(f64::from(zo) + width, f64::from(zo) + 16.0 - width);
                    let spawn_pos_f64 = Vector3::new(fx, f64::from(pos.0.y), fz);
                    let check_pos = BlockPos::new(fx.floor() as i32, pos.0.y, fz.floor() as i32);

                    let spawn_bb = entity_type.get_spawn_bounding_box(fx, f64::from(pos.0.y), fz);
                    let reason = EntitySpawnReason::ChunkGeneration(region.get_biome(&check_pos));
                    // WorldGenRegion has no live entities in its collision query.
                    if !region.is_space_empty(spawn_bb)
                        || !check_spawn_rules(entity_type, &region, &check_pos, false, reason)
                    {
                        continue;
                    }

                    let entity = from_type(entity_type, spawn_pos_f64, world, Uuid::new_v4());
                    entity
                        .get_entity()
                        .set_rotation(rng.random::<f32>() * 360.0, 0.0);
                    if entity.get_mob().is_some_and(|mob| {
                        mob.check_spawn_rules(&region) && mob.check_spawn_obstruction(&region)
                    }) {
                        group_data = finalize_spawn(&entity, world, reason, group_data);
                        entity.init_data_tracker();
                        world.spawn_entity_non_save(entity);
                        success = true;
                    }
                }

                x += rng.random_range(0..5) - rng.random_range(0..5);
                z += rng.random_range(0..5) - rng.random_range(0..5);
                while x < xo || x >= xo + 16 || z < zo || z >= zo + 16 {
                    x = start_x + rng.random_range(0..5) - rng.random_range(0..5);
                    z = start_z + rng.random_range(0..5) - rng.random_range(0..5);
                }
            }
        }
    }
}

pub fn get_top_non_colliding_pos(
    world: &World,
    cache: &dyn GenerationCache,
    entity_type: &'static EntityType,
    x: i32,
    z: i32,
) -> BlockPos {
    let mut y = cache.get_top_y(&entity_type.spawn_restriction.heightmap, x, z);
    let mut pos_vec = Vector3::new(x, y, z);
    let min_y = world.min_y;

    if world.dimension.has_ceiling {
        loop {
            y -= 1;
            pos_vec.y = y;
            if GenerationCache::get_block_state(cache, &pos_vec)
                .to_state()
                .is_air()
                || y <= min_y
            {
                break;
            }
        }

        loop {
            y -= 1;
            pos_vec.y = y;
            if !GenerationCache::get_block_state(cache, &pos_vec)
                .to_state()
                .is_air()
                || y <= min_y
            {
                break;
            }
        }
    }

    let pos = BlockPos::new(x, y, z);

    adjust_spawn_position_cache(world, cache, pos, entity_type)
}

pub fn adjust_spawn_position_cache(
    world: &World,
    cache: &dyn GenerationCache,
    pos: BlockPos,
    entity_type: &'static EntityType,
) -> BlockPos {
    if matches!(
        entity_type.spawn_restriction.location,
        SpawnLocation::OnGround
    ) {
        let below = pos.down();
        let state = GenerationCache::get_block_state(cache, &below.0).to_state();

        if world.block_registry.is_pathfindable(
            Block::from_state_id(state.id),
            state,
            PathComputationType::Land,
        ) {
            return below;
        }
    }
    pos
}

pub fn adjust_spawn_position(
    world: &World,
    pos: BlockPos,
    entity_type: &'static EntityType,
) -> BlockPos {
    if matches!(
        entity_type.spawn_restriction.location,
        SpawnLocation::OnGround
    ) {
        let below = pos.down();
        let (block, state) = world.get_block_and_state(&below);
        if world
            .block_registry
            .is_pathfindable(block, state, PathComputationType::Land)
        {
            return below;
        }
    }
    pos
}

#[allow(clippy::too_many_lines)]
pub fn spawn_category_for_position(
    category: &'static MobCategory,
    world: &Arc<World>,
    pos: BlockPos,
    chunk_pos: &Vector2<i32>,
    spawn_state: &SpawnState,
    is_thundering: bool,
) {
    let y_start = pos.0.y;
    let state = world.get_block_state(&pos);
    if state.is_solid_block() {
        return;
    }

    let mut rng = rng();
    let mut cluster_size = 0;

    for _ in 0..3 {
        let mut x = pos.0.x;
        let mut z = pos.0.z;
        let mut current_spawner: Option<(&'static Spawner, &'static EntityType)> = None;
        let mut max = (rng.random::<f32>() * 4.0).ceil() as i32;
        let mut group_size = 0;
        let mut group_data = None;
        let mut ll = 0;

        while ll < max {
            x += rng.random_range(0..6) - rng.random_range(0..6);
            z += rng.random_range(0..6) - rng.random_range(0..6);
            let check_pos = BlockPos::new(x, y_start, z);
            let xx = f64::from(x) + 0.5;
            let zz = f64::from(z) + 0.5;

            let player_distance_sq = spawn_state
                .local_mob_cap_calculator
                .nearest_player_distance_sq(Vector3::new(xx, f64::from(y_start), zz));

            if is_right_distance_to_player_and_spawn_point(
                world,
                &check_pos,
                chunk_pos,
                player_distance_sq,
            ) {
                let (spawner, entity_type) = if let Some(pair) = current_spawner {
                    pair
                } else {
                    let Some(spawner) =
                        get_random_spawn_mob_at_with_rng(world, category, &check_pos, &mut rng)
                    else {
                        break;
                    };
                    let name = spawner
                        .r#type
                        .strip_prefix("minecraft:")
                        .unwrap_or(spawner.r#type);
                    let Some(entity_type) = EntityType::from_name(name) else {
                        break;
                    };
                    max = spawner.min_count
                        + rng.random_range(0..=(spawner.max_count - spawner.min_count).max(0));
                    current_spawner = Some((spawner, entity_type));
                    (spawner, entity_type)
                };

                if is_valid_spawn_position_for_type(
                    world,
                    &check_pos,
                    category,
                    entity_type,
                    spawner,
                    player_distance_sq,
                    is_thundering,
                ) && spawn_state.can_spawn(entity_type, &check_pos, world)
                {
                    let spawn_pos_f64 = Vector3::new(xx, f64::from(y_start), zz);
                    let entity = from_type(entity_type, spawn_pos_f64, world, Uuid::new_v4());
                    entity
                        .get_entity()
                        .set_rotation(rng.random::<f32>() * 360.0, 0.0);

                    let is_valid_for_mob = entity.get_mob().is_none_or(|mob| {
                        let despawn_dist = f64::from(entity_type.category.despawn_distance);
                        !(player_distance_sq > despawn_dist * despawn_dist
                            && mob.remove_when_far_away(player_distance_sq))
                            && mob.check_spawn_rules(world.as_ref())
                            && mob.check_spawn_obstruction(world.as_ref())
                    });

                    if is_valid_for_mob {
                        if !world.admits_spawn(entity.as_ref()) {
                            return;
                        }
                        group_data =
                            finalize_spawn(&entity, world, EntitySpawnReason::Natural, group_data);
                        let max_group_size_reached = entity
                            .get_mob()
                            .is_some_and(|mob| mob.is_max_group_size_reached(group_size + 1));
                        entity.init_data_tracker();
                        if !world.approves_spawn(&entity, CreatureSpawnReason::Natural) {
                            ll += 1;
                            continue;
                        }
                        cluster_size += 1;
                        group_size += 1;
                        world.spawn_entity_non_save(entity);
                        if cluster_size >= entity_type.limit_per_chunk {
                            return;
                        }

                        if max_group_size_reached {
                            break;
                        }
                    }
                }
            }

            ll += 1;
        }
    }
}

#[must_use]
pub fn get_nearest_player(pos: &Vector3<f64>, player_positions: &[Vector3<f64>]) -> f64 {
    let mut min_dst_sq = f64::MAX;

    for player_pos in player_positions {
        let cur_dst_sq = player_pos.squared_distance_to_vec(pos);
        if cur_dst_sq < min_dst_sq {
            min_dst_sq = cur_dst_sq;
        }
    }
    min_dst_sq
}

#[must_use]
pub fn is_right_distance_to_player_and_spawn_point(
    world: &World,
    pos: &BlockPos,
    chunk_pos: &Vector2<i32>,
    nearest_player_distance_sq: f64,
) -> bool {
    if nearest_player_distance_sq <= 576.0 {
        return false;
    }

    let level_info = world.folder_info.load();
    if level_info.spawn_dimension == world.dimension.minecraft_name {
        let dx = f64::from(level_info.spawn_x - pos.0.x);
        let dy = (f64::from(level_info.spawn_y) + 0.5) - f64::from(pos.0.y);
        let dz = f64::from(level_info.spawn_z - pos.0.z);
        if dx * dx + dy * dy + dz * dz < 576.0 {
            return false;
        }
    }

    let chunk_x = get_section_cord(pos.0.x);
    let chunk_z = get_section_cord(pos.0.z);
    let target_chunk = Vector2::new(chunk_x, chunk_z);
    target_chunk == *chunk_pos
        || (world
            .active_chunks
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&target_chunk)
            && world
                .worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_chunk(chunk_x, chunk_z))
}

fn structure_spawn_override_at(
    bounds: &[pumpkin_world::chunk::ChunkStructureBounds],
    category: &'static MobCategory,
    pos: &BlockPos,
    below_is_nether_bricks: bool,
) -> Option<&'static [Spawner]> {
    use pumpkin_data::structures::{BoundingBoxType, Structure, StructureKeys};

    if category == &MobCategory::MONSTER
        && below_is_nether_bricks
        && bounds
            .iter()
            .any(|b| b.structure == StructureKeys::Fortress && b.bounding_box.contains_pos(&pos.0))
    {
        return Structure::FORTRESS
            .spawn_overrides
            .iter()
            .find(|o| o.category == &MobCategory::MONSTER)
            .map(|o| o.spawns);
    }

    for entry in bounds {
        let Some(override_entry) = Structure::get(&entry.structure)
            .spawn_overrides
            .iter()
            .find(|o| o.category == category)
        else {
            continue;
        };
        let in_bounds = match override_entry.bounding_box {
            BoundingBoxType::Full => entry.bounding_box.contains_pos(&pos.0),
            BoundingBoxType::Piece => entry.pieces.iter().any(|p| p.contains_pos(&pos.0)),
        };
        if in_bounds {
            return Some(override_entry.spawns);
        }
    }
    None
}

fn mobs_at(world: &World, category: &'static MobCategory, pos: &BlockPos) -> &'static [Spawner] {
    if let Some(Some(spawns)) = world.level.with_structure_spawn_bounds(pos, |bounds| {
        if bounds.is_empty() {
            return None;
        }
        let below_is_nether_bricks = category.id == MobCategory::MONSTER.id
            && bounds
                .iter()
                .any(|b| b.structure == pumpkin_data::structures::StructureKeys::Fortress)
            && world.get_block(&pos.down()).id == Block::NETHER_BRICKS.id;
        structure_spawn_override_at(bounds, category, pos, below_is_nether_bricks)
    }) {
        return spawns;
    }

    world
        .environment_attributes()
        .get_natural_mob_spawners(category, pos)
}

#[must_use]
pub fn can_spawn_mob_at(
    world: &World,
    category: &'static MobCategory,
    spawner: &Spawner,
    pos: &BlockPos,
) -> bool {
    let spawners = mobs_at(world, category, pos);
    let target = spawner
        .r#type
        .strip_prefix("minecraft:")
        .unwrap_or(spawner.r#type);
    spawners.iter().any(|s| {
        let name = s.r#type.strip_prefix("minecraft:").unwrap_or(s.r#type);
        name == target && s.min_count == spawner.min_count && s.max_count == spawner.max_count
    })
}

/// Picks a weighted random spawner for `category` at `block_pos`, checking structure spawn
/// overrides before falling back to the biome spawners.
#[must_use]
pub fn get_random_spawn_mob_at(
    world: &Arc<World>,
    category: &'static MobCategory,
    block_pos: &BlockPos,
) -> Option<&'static Spawner> {
    get_random_spawn_mob_at_with_rng(world, category, block_pos, &mut rng())
}

fn get_random_spawn_mob_at_with_rng<R: rand::Rng + ?Sized>(
    world: &Arc<World>,
    category: &'static MobCategory,
    block_pos: &BlockPos,
    rng: &mut R,
) -> Option<&'static Spawner> {
    if category == &MobCategory::WATER_AMBIENT
        && world
            .get_biome(block_pos)
            .has_tag(&MINECRAFT_REDUCE_WATER_AMBIENT_SPAWNS)
        && rng.random::<f32>() < 0.98f32
    {
        None
    } else {
        choose_spawner(mobs_at(world, category, block_pos), rng)
    }
}

/// Picks a spawner in proportion to its weight, like vanilla `WeightedList::getRandom`.
/// Returns `None` for an empty list or when every weight is zero.
fn choose_spawner<'a, R: rand::Rng + ?Sized>(
    spawners: &'a [Spawner],
    rng: &mut R,
) -> Option<&'a Spawner> {
    spawners.choose_weighted(rng, |s| s.weight).ok()
}

#[must_use]
pub fn is_valid_spawn_position_for_type(
    world: &Arc<World>,
    block_pos: &BlockPos,
    category: &'static MobCategory,
    entity_type: &'static EntityType,
    spawner: &Spawner,
    distance: f64,
    is_thundering: bool,
) -> bool {
    if category == &MobCategory::MISC || entity_type.category == &MobCategory::MISC {
        return false;
    }
    if !entity_type.can_spawn_far_from_player
        && distance
            > f64::from(entity_type.category.despawn_distance)
                * f64::from(entity_type.category.despawn_distance)
    {
        return false;
    }
    if !entity_type.summonable || !can_spawn_mob_at(world, category, spawner, block_pos) {
        return false;
    }
    if !is_spawn_position_ok(world, block_pos, entity_type) {
        return false;
    }
    if !check_spawn_rules(
        entity_type,
        world.as_ref(),
        block_pos,
        is_thundering,
        EntitySpawnReason::Natural,
    ) {
        return false;
    }
    let spawn_bb = entity_type.get_spawn_bounding_box(
        f64::from(block_pos.0.x) + 0.5,
        f64::from(block_pos.0.y),
        f64::from(block_pos.0.z) + 0.5,
    );
    world.is_space_empty(spawn_bb) && world.no_entity_collision(None, spawn_bb)
}

#[must_use]
pub fn is_spawn_position_ok(
    world: &Arc<World>,
    block_pos: &BlockPos,
    entity_type: &'static EntityType,
) -> bool {
    let within_bounds = world
        .worldborder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_block(block_pos.0.x, block_pos.0.z);

    match entity_type.spawn_restriction.location {
        SpawnLocation::InLava => {
            within_bounds && world.get_fluid(block_pos).has_tag(&MINECRAFT_LAVA)
        }
        SpawnLocation::InWater => {
            if !within_bounds {
                return false;
            }
            let above_state = world.get_block_state(&block_pos.up());
            world.get_fluid(block_pos).has_tag(&MINECRAFT_WATER) && !above_state.is_solid_block()
        }
        SpawnLocation::OnGround => {
            if !within_bounds {
                return false;
            }
            let down = world.get_block_state(&block_pos.down());
            let up = world.get_block_state(&block_pos.up());
            let cur = world.get_block_state(block_pos);
            let is_valid_spawn_below = is_valid_spawn_floor(down, entity_type);

            if is_valid_spawn_below {
                is_valid_empty_spawn_block(
                    world.as_ref(),
                    cur,
                    Fluid::of_block_state(cur.id),
                    entity_type,
                ) && is_valid_empty_spawn_block(
                    world.as_ref(),
                    up,
                    Fluid::of_block_state(up.id),
                    entity_type,
                )
            } else {
                false
            }
        }
        SpawnLocation::Unrestricted => true,
    }
}

#[must_use]
pub fn is_spawn_position_ok_cache(
    world: &World,
    cache: &dyn GenerationCache,
    block_pos: &BlockPos,
    entity_type: &'static EntityType,
) -> bool {
    let pos_vec = block_pos.0;
    let state = GenerationCache::get_block_state(cache, &pos_vec).to_state();
    let within_bounds = world
        .worldborder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_block(block_pos.0.x, block_pos.0.z);

    match entity_type.spawn_restriction.location {
        SpawnLocation::InLava => {
            within_bounds && Fluid::of_block_state(state.id).has_tag(&MINECRAFT_LAVA)
        }
        SpawnLocation::InWater => {
            if !within_bounds {
                return false;
            }
            let above_pos = block_pos.up().0;
            let above_state = GenerationCache::get_block_state(cache, &above_pos).to_state();

            Fluid::of_block_state(state.id).has_tag(&MINECRAFT_WATER)
                && !above_state.is_solid_block()
        }
        SpawnLocation::OnGround => {
            if !within_bounds {
                return false;
            }
            let down_pos = block_pos.down().0;
            let up_pos = block_pos.up().0;

            let down = GenerationCache::get_block_state(cache, &down_pos).to_state();
            let up = GenerationCache::get_block_state(cache, &up_pos).to_state();

            let is_valid_spawn_below = is_valid_spawn_floor(down, entity_type);

            if is_valid_spawn_below {
                is_valid_empty_spawn_block(
                    world,
                    state,
                    Fluid::of_block_state(state.id),
                    entity_type,
                ) && is_valid_empty_spawn_block(
                    world,
                    up,
                    Fluid::of_block_state(up.id),
                    entity_type,
                )
            } else {
                false
            }
        }
        SpawnLocation::Unrestricted => true,
    }
}

#[must_use]
pub fn is_valid_empty_spawn_block(
    level: &dyn SpawnRuleLevel,
    state: &'static BlockState,
    fluid: &'static Fluid,
    entity_type: &'static EntityType,
) -> bool {
    if state.is_full_cube() {
        return false;
    }
    let block = Block::from_state_id(state.id);
    if level.world().block_registry.is_signal_source(block, state) {
        return false;
    }
    if fluid.id != Fluid::EMPTY.id {
        return false;
    }
    if block.has_tag(&MINECRAFT_PREVENT_MOB_SPAWNING_INSIDE) {
        return false;
    }
    !is_block_dangerous(entity_type, state)
}

#[must_use]
pub(crate) fn is_valid_spawn_floor(
    state: &'static BlockState,
    entity_type: &'static EntityType,
) -> bool {
    match Block::from_state_id(state.id).spawn_floor_predicate() {
        SpawnFloorPredicate::Default => {
            state.is_side_solid(BlockDirection::Up) && state.luminance < 14
        }
        SpawnFloorPredicate::Never => false,
        SpawnFloorPredicate::Always => true,
        SpawnFloorPredicate::OcelotOrParrot => {
            entity_type == &EntityType::OCELOT || entity_type == &EntityType::PARROT
        }
        SpawnFloorPredicate::PolarBear => entity_type == &EntityType::POLAR_BEAR,
        SpawnFloorPredicate::FireImmune => entity_type.fire_immune,
    }
}

#[must_use]
pub(crate) fn is_block_dangerous(entity_type: &'static EntityType, state: &BlockState) -> bool {
    let block = Block::from_state_id(state.id);
    if block.has_tag(entity_type.immune_to) {
        return false;
    }
    if !entity_type.fire_immune && is_burning_block(block, state) {
        return true;
    }
    block.id == Block::WITHER_ROSE.id
        || block.id == Block::SWEET_BERRY_BUSH.id
        || block.id == Block::CACTUS.id
        || block.id == Block::POWDER_SNOW.id
}

fn is_burning_block(block: &Block, state: &BlockState) -> bool {
    block.has_tag(&MINECRAFT_FIRE)
        || block.id == Block::LAVA.id
        || block.id == Block::MAGMA_BLOCK.id
        || block.id == Block::LAVA_CAULDRON.id
        || (block.has_tag(&MINECRAFT_CAMPFIRES)
            && CampfireLikeProperties::from_state_id(state.id).lit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_world::chunk::palette::BiomePalette;

    #[test]
    fn spawning_finds_the_same_players_as_a_look_at_all_of_them() {
        let players: Vec<_> = (0..300)
            .map(|i| {
                Vector3::new(
                    f64::from(i * 137 % 1201 - 600) + 0.3,
                    f64::from(i * 31 % 300 - 60),
                    f64::from(i * 211 % 1009 - 500) - 0.7,
                )
            })
            .collect();
        let calculator = LocalMobCapCalculator::new(players.iter().copied());
        for x in (-900..900).step_by(37) {
            for z in (-900..900).step_by(41) {
                let pos = Vector3::new(f64::from(x), 64.0, f64::from(z));
                let nearest = players
                    .iter()
                    .map(|player| player.squared_distance_to_vec(&pos))
                    .fold(f64::MAX, f64::min);
                let nearest = Some(nearest).filter(|nearest| *nearest <= PLAYER_CELL_SQUARED);
                assert_eq!(
                    calculator.nearest_player_distance_sq(pos),
                    nearest.unwrap_or(f64::INFINITY)
                );

                let chunk = Vector2::new(x >> 4, z >> 4);
                let center = Vector3::new(
                    f64::from(chunk.x * 16 + 8),
                    0.0,
                    f64::from(chunk.y * 16 + 8),
                );
                let near = players
                    .iter()
                    .filter(|player| (player.x - center.x).hypot(player.z - center.z) < 128.0)
                    .count();
                assert_eq!(calculator.players_near(chunk).count(), near, "{chunk:?}");
            }
        }
    }

    #[tokio::test]
    async fn wolf_pack_uses_first_spawn_biome_before_chunk_load()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::{ai::test_support::world, mob::spawn::SpawnGroupData};
        use pumpkin_data::wolf_variant::WolfVariant;

        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let mut group = None;
        for (x, biome) in [(4.0, &Biome::GROVE), (8.0, &Biome::FOREST)] {
            let wolf = from_type(
                &EntityType::WOLF,
                Vector3::new(x, 64.0, 4.0),
                &world,
                Uuid::new_v4(),
            );
            group = finalize_spawn(
                &wolf,
                &world,
                EntitySpawnReason::ChunkGeneration(biome),
                group,
            );
            assert!(matches!(
                group,
                Some(SpawnGroupData::WolfPack(WolfVariant::Snowy))
            ));
        }
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn spawn_state_counts_entities_outside_active_chunks()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::{ai::test_support::world, r#type::from_type};

        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        // Nothing has been marked active, so the entity's chunk is outside the
        // simulation-distance set. Vanilla still counts it through `getFullChunk`.
        assert!(
            world
                .active_chunks
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
        let entity: Arc<dyn EntityBase> = from_type(
            &EntityType::ZOMBIE,
            Vector3::new(8.0, 64.0, 8.0),
            &world,
            Uuid::new_v4(),
        );
        let entities = [entity];

        let state = SpawnState::new(289, &entities, &world);

        assert_eq!(
            state.mob_category_counts.0[MobCategory::MONSTER.id].load(Relaxed),
            1
        );
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn pack_crossing_into_a_neighbor_requires_the_whole_chunk_inside_the_border()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = crate::entity::ai::test_support::world(&folder);
        let pos = BlockPos::new(96, 64, 0);
        *world.active_chunks.write().map_err(|_| "active chunks")? =
            Arc::new(std::iter::once(pos.chunk_position()).collect());
        let allowed = || {
            is_right_distance_to_player_and_spawn_point(&world, &pos, &Vector2::new(5, 0), 625.0)
        };

        world.worldborder.lock().map_err(|_| "border")?.new_diameter = 200.0;
        assert!(!allowed());
        world.worldborder.lock().map_err(|_| "border")?.new_diameter = 224.0;
        assert!(allowed());
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn spawn_distance_uses_the_configured_respawn_dimension()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support::world_in_dimension;
        use pumpkin_data::dimension::Dimension;

        let folder = tempfile::tempdir()?;
        let world = world_in_dimension(&folder, Dimension::THE_NETHER.clone());
        let mut info = (**world.folder_info.load()).clone();
        let pos = BlockPos::new(info.spawn_x, info.spawn_y, info.spawn_z);
        let allowed = || {
            is_right_distance_to_player_and_spawn_point(&world, &pos, &pos.chunk_position(), 625.0)
        };
        assert!(allowed());
        info.spawn_dimension = world.dimension.minecraft_name.to_owned();
        world.folder_info.store(Arc::new(info));
        assert!(!allowed());
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn stationary_mob_uses_spawn_cost_from_newly_loaded_neighbor()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::{ai::test_support::world, r#type::from_type};
        use pumpkin_world::chunk::ChunkData;

        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        world
            .level
            .loaded_chunks
            .insert(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
        let pos = BlockPos::new(0, 64, 5);
        let mob: Arc<dyn EntityBase> = from_type(
            &EntityType::ENDERMAN,
            Vector3::new(0.5, 64.0, 5.5),
            &world,
            Uuid::new_v4(),
        );
        let entities = [mob];
        // Vanilla 26.4 BiomeManager with seed 0 selects quart (-1, 16, 0).
        let chunk = ChunkData::empty_sync(-1, 0);
        chunk
            .section
            .biome_sections
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[8]
            .set(3, 0, 0, Biome::WARPED_FOREST.id);
        world.level.loaded_chunks.insert(Vector2::new(-1, 0), chunk);
        let state = SpawnState::new(289, &entities, &world);
        assert!(!state.can_spawn(&EntityType::ENDERMAN, &pos, &world));
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn spawn_attempts_are_only_skipped_far_from_a_fitting_biome()
    -> Result<(), Box<dyn std::error::Error>> {
        // The world has no structure there, its seed is always the same.
        const Z: i32 = 40;

        let folder = tempfile::tempdir()?;
        let world = crate::entity::ai::test_support::world(&folder);
        let chunks: Vec<_> = (0..12)
            .flat_map(|x| (Z - 2..=Z + 2).map(move |z| (x, z)))
            .map(|(x, z)| (Vector2::new(x, z), ChunkData::empty_sync(x, z)))
            .collect();
        let set_biome = |x: usize, section: usize, biome: &Biome| {
            let mut sections = chunks[x * 5 + 2].1.section.biome_sections.write().unwrap();
            sections[section].set(3, 1, 2, biome.id);
        };
        for (pos, chunk) in &chunks {
            world.level.loaded_chunks.insert(*pos, chunk.clone());
            for section in chunk.section.biome_sections.write().unwrap().iter_mut() {
                *section = BiomePalette::Homogeneous(Biome::DESERT.id);
            }
        }
        let mut spawnable = SpawnableCategories::default();
        // The chunks in the middle, the others have neighbours that don't tick.
        let mut with = |category| {
            spawnable.update(&world, &chunks);
            chunks
                .iter()
                .filter(|(pos, _)| pos.y == Z && (2..10).contains(&pos.x))
                .filter(|(pos, _)| spawnable.in_reach(*pos).contains(category))
                .map(|(pos, _)| pos.x)
                .collect::<Vec<_>>()
        };

        assert_eq!(with(&MobCategory::MONSTER), (2..10).collect::<Vec<_>>());
        assert!(with(&MobCategory::AXOLOTLS).is_empty());
        set_biome(5, 2, &Biome::LUSH_CAVES);
        assert_eq!(with(&MobCategory::AXOLOTLS), [3, 4, 5, 6, 7]);
        set_biome(5, 2, &Biome::DESERT);
        assert!(with(&MobCategory::AXOLOTLS).is_empty());

        // Without the last three rows, two more are at the edge.
        spawnable.update(&world, &chunks[..9 * 5]);
        let axolotls = |x| {
            let in_reach = spawnable.in_reach(Vector2::new(x, Z));
            in_reach.contains(&MobCategory::AXOLOTLS)
        };
        assert_eq!([6, 7, 8].map(axolotls), [false, true, true]);
        world.level.shutdown().await;
        Ok(())
    }

    #[test]
    fn potential_change_is_finite_beyond_i32_range() {
        let origin = BlockPos::new(0, 64, 0);
        for (far, distance) in [
            (BlockPos::new(46_342, 64, 0), 46_342.0),
            (
                BlockPos::new(40_000, 64, 40_000),
                40_000f64.hypot(40_000f64),
            ),
        ] {
            let change = PointCharge(far, 1.0).get_potential_change(&origin);

            assert_eq!(change, 1.0 / distance, "wrong potential for {far:?}");
        }
    }

    #[test]
    fn vanilla_spawn_floor_predicates_are_preserved() {
        for (block, entity_type, expected) in [
            (&Block::BEDROCK, &EntityType::CREEPER, false),
            (&Block::STONE, &EntityType::CREEPER, true),
            (&Block::GLASS, &EntityType::CREEPER, false),
            (&Block::OAK_LEAVES, &EntityType::OCELOT, true),
            (&Block::OAK_LEAVES, &EntityType::CREEPER, false),
            (&Block::ICE, &EntityType::POLAR_BEAR, true),
            (&Block::ICE, &EntityType::CREEPER, false),
            (&Block::MAGMA_BLOCK, &EntityType::BLAZE, true),
            (&Block::MAGMA_BLOCK, &EntityType::CREEPER, false),
            (&Block::JACK_O_LANTERN, &EntityType::CREEPER, true),
        ] {
            assert_eq!(
                is_valid_spawn_floor(block.default_state, entity_type),
                expected,
                "{}",
                block.name
            );
        }
    }

    #[test]
    fn spawners_are_picked_by_weight() {
        use rand::{SeedableRng, rngs::StdRng};

        let spawner = |r#type, weight| Spawner {
            r#type,
            min_count: 1,
            max_count: 1,
            weight,
        };
        let mut rng = StdRng::seed_from_u64(0);

        let spawners = [
            spawner("minecraft:common", 99),
            spawner("minecraft:rare", 1),
        ];
        let rare = (0..10_000)
            .filter(|_| {
                choose_spawner(&spawners, &mut rng).map(|s| s.r#type) == Some("minecraft:rare")
            })
            .count();
        // Expect about 100; a uniform pick would give about 5000.
        assert!(
            (50..=150).contains(&rare),
            "rare spawner picked {rare} times"
        );

        let spawners = [
            spawner("minecraft:never", 0),
            spawner("minecraft:always", 1),
        ];
        for _ in 0..1_000 {
            assert_eq!(
                choose_spawner(&spawners, &mut rng).map(|s| s.r#type),
                Some("minecraft:always")
            );
        }
        assert!(choose_spawner(&spawners[..1], &mut rng).is_none());
        assert!(choose_spawner(&[], &mut rng).is_none());
    }

    #[test]
    fn structure_spawn_overrides_match_piece_and_full_bounds() {
        use pumpkin_data::structures::StructureKeys;
        use pumpkin_util::math::block_box::BlockBox;
        use pumpkin_world::chunk::ChunkStructureBounds;

        let fortress = [ChunkStructureBounds {
            structure: StructureKeys::Fortress,
            bounding_box: BlockBox::new(0, 40, 0, 31, 80, 31),
            pieces: Box::new([BlockBox::new(4, 50, 4, 12, 60, 12)]),
        }];

        // Inside a fortress piece: returns fortress monster overrides with 26.3 counts.
        let in_piece = structure_spawn_override_at(
            &fortress,
            &MobCategory::MONSTER,
            &BlockPos::new(8, 55, 8),
            false,
        )
        .expect("fortress piece override");
        let wither = in_piece
            .iter()
            .find(|s| s.r#type == "minecraft:wither_skeleton")
            .expect("wither skeleton");
        assert_eq!(
            (wither.weight, wither.min_count, wither.max_count),
            (8, 5, 5)
        );
        let skeleton = in_piece
            .iter()
            .find(|s| s.r#type == "minecraft:skeleton")
            .expect("skeleton");
        assert_eq!(
            (skeleton.weight, skeleton.min_count, skeleton.max_count),
            (2, 5, 5)
        );
        let blaze = in_piece
            .iter()
            .find(|s| s.r#type == "minecraft:blaze")
            .expect("blaze");
        assert_eq!((blaze.weight, blaze.min_count, blaze.max_count), (10, 2, 3));

        // Outside pieces but inside outer fortress bounds: only overrides on nether bricks.
        let outside_piece = BlockPos::new(20, 55, 20);
        assert!(
            structure_spawn_override_at(&fortress, &MobCategory::MONSTER, &outside_piece, false)
                .is_none()
        );
        assert!(
            structure_spawn_override_at(&fortress, &MobCategory::MONSTER, &outside_piece, true)
                .is_some()
        );

        // Ancient City full bounds suppresses monster spawning with an empty slice (not None).
        let ancient_city = [ChunkStructureBounds {
            structure: StructureKeys::AncientCity,
            bounding_box: BlockBox::new(0, -50, 0, 15, -20, 15),
            pieces: Box::new([]),
        }];
        let suppressed = structure_spawn_override_at(
            &ancient_city,
            &MobCategory::MONSTER,
            &BlockPos::new(5, -35, 5),
            false,
        );
        assert!(matches!(suppressed, Some(&[])));

        // Swamp hut piece overrides both monster (witch) and creature (cat).
        let swamp_hut = [ChunkStructureBounds {
            structure: StructureKeys::SwampHut,
            bounding_box: BlockBox::new(0, 60, 0, 10, 70, 10),
            pieces: Box::new([BlockBox::new(2, 62, 2, 8, 68, 8)]),
        }];
        let hut_monsters = structure_spawn_override_at(
            &swamp_hut,
            &MobCategory::MONSTER,
            &BlockPos::new(5, 64, 5),
            false,
        )
        .expect("swamp hut monster");
        assert_eq!(hut_monsters.len(), 1);
        assert_eq!(hut_monsters[0].r#type, "minecraft:witch");
        let hut_creatures = structure_spawn_override_at(
            &swamp_hut,
            &MobCategory::CREATURE,
            &BlockPos::new(5, 64, 5),
            false,
        )
        .expect("swamp hut creature");
        assert_eq!(hut_creatures.len(), 1);
        assert_eq!(hut_creatures[0].r#type, "minecraft:cat");
    }

    #[test]
    fn unlit_campfire_is_not_dangerous_for_spawning() {
        let mut unlit = CampfireLikeProperties::default(&Block::CAMPFIRE);
        unlit.lit = false;
        let unlit_state = BlockState::from_id(unlit.to_state_id(&Block::CAMPFIRE));

        let mut lit = CampfireLikeProperties::default(&Block::CAMPFIRE);
        lit.lit = true;
        let lit_state = BlockState::from_id(lit.to_state_id(&Block::CAMPFIRE));

        assert!(!is_block_dangerous(&EntityType::ZOMBIE, unlit_state));
        assert!(is_block_dangerous(&EntityType::ZOMBIE, lit_state));
        assert!(!is_block_dangerous(&EntityType::BLAZE, lit_state));
    }
}
