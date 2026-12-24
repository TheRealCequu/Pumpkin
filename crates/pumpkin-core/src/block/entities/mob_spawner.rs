use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

use arc_swap::ArcSwap;
use pumpkin_data::data_component_impl::{EquipmentSlot, EquipmentType, EquippableImpl};
use pumpkin_data::{Block, entity::EntityType, world::WorldEvent};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::Difficulty;
use pumpkin_util::math::{boundingbox::BoundingBox, position::BlockPos, vector3::Vector3};
use rand::RngExt;
use rand::seq::IndexedRandom;

use crate::entity::r#type::{check_spawn_rules, from_type, load_entity, self_and_passengers};
use crate::plugin::api::events::entity::creature_spawn::CreatureSpawnReason;
use crate::{
    block::entities::BlockEntity,
    entity::EntityBase,
    entity::mob::spawn::{EntitySpawnReason, finalize_spawn},
    world::World,
    world::loot::LootContextParameters,
};

const DELAY_TAG: &str = "Delay";
const SPAWN_DATA_TAG: &str = "SpawnData";
const SPAWN_POTENTIALS_TAG: &str = "SpawnPotentials";

pub(crate) struct SpawnerParams {
    pub delay: i32,
    pub min_delay: i32,
    pub max_delay: i32,
    pub spawn_count: i32,
    pub spawn_range: i32,
    pub max_nearby_entities: i32,
    pub required_player_range: i32,
    pub mobs: Arc<SpawnerMobs>,
}

/// Vanilla `SpawnData`, and the `SpawnPotentials` that the next one comes from.
#[derive(Default)]
pub(crate) struct SpawnerMobs {
    entity_type: Option<&'static EntityType>,
    /// What the entity has besides its type.
    entity_nbt: Option<NbtCompound>,
    data: NbtCompound,
    potentials: Option<Arc<NbtTag>>,
}

impl SpawnerMobs {
    pub fn of_type(entity_type: &'static EntityType) -> Self {
        Self {
            entity_type: Some(entity_type),
            ..Default::default()
        }
    }

    fn new(data: NbtCompound, potentials: Option<Arc<NbtTag>>) -> Self {
        // Old spawners have the entity itself here.
        let entity = data.get_compound("entity").unwrap_or(&data);
        let id = entity.get_string("id");
        let has_more = id.is_some() && entity.child_tags.len() > 1;
        Self {
            entity_type: id.and_then(EntityType::from_name),
            entity_nbt: has_more.then(|| entity.clone()),
            data,
            potentials,
        }
    }

    fn from_nbt(nbt: &NbtCompound) -> Self {
        let potentials = nbt.get(SPAWN_POTENTIALS_TAG).cloned().map(Arc::new);
        let old_type = || {
            let mut entity = NbtCompound::new();
            entity.put_string("id", nbt.get_string("EntityId")?.to_owned());
            Some(entity)
        };
        let data = nbt.get_compound(SPAWN_DATA_TAG).cloned();
        let data = data
            .or_else(|| pick_spawn_data(potentials.as_deref()?))
            .or_else(old_type);
        Self::new(data.unwrap_or_default(), potentials)
    }

    fn write_nbt(&self, nbt: &mut NbtCompound) {
        if let Some(potentials) = &self.potentials {
            nbt.put(SPAWN_POTENTIALS_TAG, (**potentials).clone());
        }
        let mut data = self.data.clone();
        if let Some(entity_type) = self.entity_type {
            if !data.has("entity") {
                data = NbtCompound::new();
            }
            let mut entity = self.entity_nbt.clone().unwrap_or_default();
            entity.put_string("id", format!("minecraft:{}", entity_type.resource_name));
            data.put_compound("entity", entity);
        }
        if !data.is_empty() {
            nbt.put_compound(SPAWN_DATA_TAG, data);
        }
    }

    /// What comes after this, if there is a choice.
    fn next(&self) -> Option<Self> {
        let potentials = self.potentials.as_ref()?;
        let data = pick_spawn_data(potentials)?;
        Some(Self::new(data, Some(potentials.clone())))
    }
}

/// Vanilla `WeightedList.getRandom`
fn pick_spawn_data(potentials: &NbtTag) -> Option<NbtCompound> {
    let entries: Vec<_> = potentials
        .extract_list()?
        .iter()
        .filter_map(NbtTag::extract_compound)
        .map(|entry| (entry, entry.get_numeric_int("weight").unwrap_or(1).max(0)))
        .collect();
    let (entry, _) = entries
        .choose_weighted(&mut rand::rng(), |(_, weight)| *weight)
        .ok()?;
    let data = entry.get_compound("data").unwrap_or(entry);
    Some(data.clone())
}

/// Vanilla `SpawnData.CustomSpawnRules`, or the usual rules if there are none.
fn allows_spawn(
    world: &Arc<World>,
    entity_type: &'static EntityType,
    pos: &BlockPos,
    rules: Option<&NbtCompound>,
) -> bool {
    let Some(rules) = rules else {
        return check_spawn_rules(
            entity_type,
            world.as_ref(),
            pos,
            world.is_thundering(),
            EntitySpawnReason::Spawner,
        );
    };
    if !entity_type.category.is_friendly
        && world.level_info.load().difficulty == Difficulty::Peaceful
    {
        return false;
    }
    is_valid_position(world, pos, rules)
}

/// Vanilla `SpawnData.CustomSpawnRules.isValidPosition`
pub(super) fn is_valid_position(world: &World, pos: &BlockPos, rules: &NbtCompound) -> bool {
    let block_light = world.get_block_light_level(pos).unwrap_or(0);
    is_in_light_limit(rules.get("block_light_limit"), i32::from(block_light))
        && is_in_light_limit(
            rules.get("sky_light_limit"),
            world.get_effective_sky_brightness(pos),
        )
}

/// Vanilla `InclusiveRange`: one number, two in a list, or a compound of both.
fn is_in_light_limit(limit: Option<&NbtTag>, light: i32) -> bool {
    const ANY: (i32, i32) = (0, 15);
    let range = |limit: &NbtTag| {
        if let Some(compound) = limit.extract_compound() {
            let min = compound.get_numeric_int("min_inclusive")?;
            return Some((min, compound.get_numeric_int("max_inclusive")?));
        }
        let numbers: Vec<i32> = match limit {
            NbtTag::IntArray(numbers) => numbers.clone(),
            NbtTag::List(list) => list.iter().filter_map(NbtTag::as_numeric_int).collect(),
            number => vec![number.as_numeric_int()?; 2],
        };
        let [min, max] = numbers[..] else {
            return None;
        };
        Some((min, max))
    };
    let (min, max) = limit.and_then(range).unwrap_or(ANY);
    (min..=max).contains(&light)
}

/// Vanilla `EquipmentUser.equip` with an `EquipmentTable`
pub(super) fn equip(world: &Arc<World>, entity: &dyn EntityBase, equipment: &NbtCompound) {
    let table = equipment.get_string("loot_table");
    let Some(table) = table.and_then(|table| world.get_loot_table(table)) else {
        return;
    };
    let Some(mob) = entity.get_mob() else {
        return;
    };
    let params = LootContextParameters {
        world: Some(world),
        position: Some(entity.get_entity().pos.load()),
        this_entity: Some(entity),
        ..Default::default()
    };
    let drop_chance = |slot: &EquipmentSlot| match equipment.get("slot_drop_chances")? {
        NbtTag::Compound(slots) => slots.get(slot.to_name())?.as_numeric_double(),
        all => all.as_numeric_double(),
    };
    let mut used: Vec<EquipmentSlot> = Vec::new();
    for mut item in table.generate_loot_with_context(rand::random(), &params) {
        if item.is_empty() {
            continue;
        }
        let slot = item
            .get_data_component::<EquippableImpl>()
            .map_or(EquipmentSlot::MAIN_HAND, |equippable| {
                equippable.slot.clone()
            });
        if used.contains(&slot) {
            continue;
        }
        if slot.slot_type() != EquipmentType::Hand {
            item.item_count = 1;
        }
        let mob = mob.get_mob_entity();
        mob.set_item_slot(&slot, item);
        if let Some(chance) = drop_chance(&slot) {
            mob.set_drop_chance(&slot, chance as f32);
        }
        used.push(slot);
    }
}

pub(crate) fn write_spawner_params_nbt(params: &SpawnerParams, nbt: &mut NbtCompound) {
    nbt.put_short(DELAY_TAG, params.delay as i16);
    nbt.put_short("MinSpawnDelay", params.min_delay as i16);
    nbt.put_short("MaxSpawnDelay", params.max_delay as i16);
    nbt.put_short("SpawnCount", params.spawn_count as i16);
    nbt.put_short("SpawnRange", params.spawn_range as i16);
    nbt.put_short("MaxNearbyEntities", params.max_nearby_entities as i16);
    nbt.put_short("RequiredPlayerRange", params.required_player_range as i16);
    params.mobs.write_nbt(nbt);
}

pub(crate) fn parse_spawner_nbt(nbt: &NbtCompound) -> SpawnerParams {
    let get_num = |name: &str| {
        nbt.get_short(name)
            .map(i32::from)
            .or_else(|| nbt.get_int(name))
            .or_else(|| nbt.get_byte(name).map(i32::from))
    };

    let delay = get_num(DELAY_TAG).unwrap_or(MobSpawnerBlockEntity::DEFAULT_DELAY);
    let min_delay =
        get_num("MinSpawnDelay").unwrap_or(MobSpawnerBlockEntity::DEFAULT_MIN_SPAWN_DELAY);
    let max_delay =
        get_num("MaxSpawnDelay").unwrap_or(MobSpawnerBlockEntity::DEFAULT_MAX_SPAWN_DELAY);
    let spawn_count = get_num("SpawnCount").unwrap_or(MobSpawnerBlockEntity::DEFAULT_SPAWN_COUNT);
    let spawn_range = get_num("SpawnRange").unwrap_or(MobSpawnerBlockEntity::DEFAULT_SPAWN_RANGE);
    let max_nearby_entities =
        get_num("MaxNearbyEntities").unwrap_or(MobSpawnerBlockEntity::DEFAULT_MAX_NEARBY_ENTITIES);
    let required_player_range = get_num("RequiredPlayerRange")
        .unwrap_or(MobSpawnerBlockEntity::DEFAULT_REQUIRED_PLAYER_RANGE);

    SpawnerParams {
        delay,
        min_delay,
        max_delay,
        spawn_count,
        spawn_range,
        max_nearby_entities,
        required_player_range,
        mobs: Arc::new(SpawnerMobs::from_nbt(nbt)),
    }
}

/// Attempts of one tick. More can't find room around one spawner, and vanilla saves this as a short.
const MAX_SPAWN_ATTEMPTS: i32 = i16::MAX as i32;

fn reset_spawner_delay<F: FnOnce()>(
    delay: &AtomicI32,
    min_delay: i32,
    max_delay: i32,
    on_reset: F,
) {
    delay.store(
        if max_delay <= min_delay {
            min_delay
        } else {
            rand::random_range(min_delay..max_delay)
        },
        Ordering::Relaxed,
    );
    on_reset();
}

fn is_near_player(world: &World, position: BlockPos, required_player_range: i32) -> bool {
    let center = position.to_centered_f64();
    let max_player_dist_sq = f64::from(required_player_range).powi(2);
    world.players.load().iter().any(|p| {
        p.gamemode.load() != pumpkin_util::GameMode::Spectator
            && p.living_entity.health.load() > 0.0
            && p.get_entity().pos.load().squared_distance_to_vec(&center) < max_player_dist_sq
    })
}

pub(super) fn spawn_position(
    entity_nbt: Option<&NbtCompound>,
    spawner_pos: BlockPos,
    spawn_range: i32,
) -> Vector3<f64> {
    let mut rng = rand::rng();
    entity_nbt
        .and_then(|tag| tag.get_list("Pos"))
        .and_then(|pos| {
            let [x, y, z] = pos else { return None };
            Some(Vector3::new(
                x.as_numeric_double()?,
                y.as_numeric_double()?,
                z.as_numeric_double()?,
            ))
        })
        .filter(|pos| pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite())
        .unwrap_or_else(|| {
            Vector3::new(
                f64::from(spawner_pos.0.x)
                    + (rng.random::<f64>() - rng.random::<f64>()) * f64::from(spawn_range)
                    + 0.5,
                f64::from(spawner_pos.0.y + rng.random_range(0..3) - 1),
                f64::from(spawner_pos.0.z)
                    + (rng.random::<f64>() - rng.random::<f64>()) * f64::from(spawn_range)
                    + 0.5,
            )
        })
}

pub(super) fn spawn_with_passengers(world: &Arc<World>, entities: &[Arc<dyn EntityBase>]) -> bool {
    let Some((root, passengers)) = entities.split_first() else {
        return false;
    };
    if entities.iter().any(|entity| {
        world
            .get_entity_by_uuid(entity.get_entity().entity_uuid)
            .is_some()
    }) || !world.spawn_entity_for(root.clone(), CreatureSpawnReason::Spawner)
    {
        return false;
    }
    // Parents come first. A cancelled spawn must not leave a saved rider or spawn its children.
    for passenger in passengers {
        let Some(vehicle) = passenger.get_entity().get_vehicle() else {
            continue;
        };
        let parent = vehicle.get_entity();
        if world.get_entity_by_id(parent.entity_id).is_some() {
            let id = passenger.get_entity().entity_id;
            if !world.spawn_entity_for(passenger.clone(), CreatureSpawnReason::Spawner) {
                parent.remove_passenger_sync(id);
            }
        }
    }

    true
}

/// `on_reset` gets what the spawner makes next, if that changes.
pub(crate) fn tick_spawner<F: FnOnce(Option<Arc<SpawnerMobs>>)>(
    world: &Arc<World>,
    position: BlockPos,
    delay: &AtomicI32,
    params: &SpawnerParams,
    on_reset: F,
) {
    let mobs = &params.mobs;
    if mobs.entity_type.is_none() && mobs.potentials.is_none() {
        return;
    }
    let on_reset = || on_reset(mobs.next().map(Arc::new));

    if !world.level_info.load().game_rules.spawner_blocks_work
        || !is_near_player(world, position, params.required_player_range)
    {
        return;
    }

    if delay.load(Ordering::Relaxed) < 0 {
        reset_spawner_delay(delay, params.min_delay, params.max_delay, on_reset);
        return;
    }
    if delay.load(Ordering::Relaxed) > 0 {
        delay.fetch_sub(1, Ordering::Relaxed);
        return;
    }

    let Some(entity_type) = mobs.entity_type else {
        reset_spawner_delay(delay, params.min_delay, params.max_delay, on_reset);
        return;
    };
    let search_box = BoundingBox::from_block(&position).expand_all(f64::from(params.spawn_range));
    let entity_nbt = mobs.entity_nbt.as_ref();
    let rules = mobs.data.get_compound("custom_spawn_rules");
    let equipment = mobs.data.get_compound("equipment");
    let mut reset_delay = false;
    for _ in 0..params.spawn_count.min(MAX_SPAWN_ATTEMPTS) {
        let spawn_pos = spawn_position(entity_nbt, position, params.spawn_range);
        let spawn_block_pos = BlockPos::floored_v(spawn_pos);
        if !World::is_valid(spawn_block_pos) {
            continue;
        }
        let spawn_box = entity_type.get_spawn_bounding_box(spawn_pos.x, spawn_pos.y, spawn_pos.z);
        if !world.is_space_empty(spawn_box)
            || !world.no_entity_collision(None, spawn_box)
            || !allows_spawn(world, entity_type, &spawn_block_pos, rules)
        {
            continue;
        }
        if world
            .get_entities_of_type_at_box(&search_box, |ty| ty.id == entity_type.id)
            .len() as i32
            >= params.max_nearby_entities
        {
            reset_spawner_delay(delay, params.min_delay, params.max_delay, on_reset);
            return;
        }
        let entity = entity_nbt.map_or_else(
            || from_type(entity_type, spawn_pos, world, uuid::Uuid::new_v4()),
            |tag| load_entity(entity_type, spawn_pos, tag, world),
        );
        let entities = self_and_passengers(&entity);
        for loaded in &entities {
            loaded.get_entity().set_pos(spawn_pos);
        }
        entity
            .get_entity()
            .set_rotation(rand::random::<f32>() * 360.0, 0.0);
        if entity
            .get_mob()
            .is_some_and(|mob| !mob.check_spawn_obstruction(world.as_ref()))
        {
            continue;
        }

        let mut event = crate::plugin::api::events::entity::spawner_spawn::SpawnerSpawnEvent::new(
            entity.get_entity().entity_id,
            position,
            Some(Arc::clone(&entity)),
        );
        if let Some(server) = world.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        if event.cancelled {
            reset_delay = true;
            continue;
        }

        if entity_nbt.is_none() {
            finalize_spawn(&entity, world, EntitySpawnReason::Spawner, None);
        }
        if let Some(equipment) = equipment {
            equip(world, entity.as_ref(), equipment);
        }
        if !spawn_with_passengers(world, &entities) {
            reset_delay = true;
            break;
        }
        world.sync_world_event(WorldEvent::ParticlesMobblockSpawn, position, 0);
        reset_delay = true;
    }
    if reset_delay {
        reset_spawner_delay(delay, params.min_delay, params.max_delay, on_reset);
    }
}

pub struct MobSpawnerBlockEntity {
    pub position: BlockPos,
    pub delay: AtomicI32,
    pub max_delay: i32,
    pub min_delay: i32,
    pub spawn_count: i32,
    pub spawn_range: i32,
    pub max_nearby_entities: i32,
    pub required_player_range: i32,
    mobs: ArcSwap<SpawnerMobs>,
}

impl MobSpawnerBlockEntity {
    pub const ID: &'static str = "minecraft:mob_spawner";
    pub const DEFAULT_DELAY: i32 = 20;
    pub const DEFAULT_MAX_SPAWN_DELAY: i32 = 800;
    pub const DEFAULT_MIN_SPAWN_DELAY: i32 = 200;
    pub const DEFAULT_SPAWN_COUNT: i32 = 4;
    pub const DEFAULT_SPAWN_RANGE: i32 = 4;
    pub const DEFAULT_MAX_NEARBY_ENTITIES: i32 = 6;
    pub const DEFAULT_REQUIRED_PLAYER_RANGE: i32 = 16;

    pub(crate) fn delay_changed(&self, saved: &NbtCompound) -> bool {
        i32::from(self.delay.load(Ordering::Relaxed) as i16)
            != saved
                .get_numeric_int(DELAY_TAG)
                .unwrap_or(Self::DEFAULT_DELAY)
    }

    #[must_use]
    pub fn new(position: BlockPos, entity_type: Option<&'static EntityType>) -> Self {
        Self {
            position,
            delay: AtomicI32::new(Self::DEFAULT_DELAY),
            max_delay: Self::DEFAULT_MAX_SPAWN_DELAY,
            min_delay: Self::DEFAULT_MIN_SPAWN_DELAY,
            spawn_count: Self::DEFAULT_SPAWN_COUNT,
            spawn_range: Self::DEFAULT_SPAWN_RANGE,
            max_nearby_entities: Self::DEFAULT_MAX_NEARBY_ENTITIES,
            required_player_range: Self::DEFAULT_REQUIRED_PLAYER_RANGE,
            mobs: ArcSwap::from_pointee(
                entity_type.map_or_else(SpawnerMobs::default, SpawnerMobs::of_type),
            ),
        }
    }

    fn params(&self) -> SpawnerParams {
        SpawnerParams {
            delay: self.delay.load(Ordering::Relaxed),
            min_delay: self.min_delay,
            max_delay: self.max_delay,
            spawn_count: self.spawn_count,
            spawn_range: self.spawn_range,
            max_nearby_entities: self.max_nearby_entities,
            required_player_range: self.required_player_range,
            mobs: self.mobs.load_full(),
        }
    }

    pub fn write_spawner_nbt(&self, nbt: &mut NbtCompound) {
        write_spawner_params_nbt(&self.params(), nbt);
    }

    pub fn set_entity_type(&self, entity_type: &'static EntityType) {
        let mobs = self.mobs.load();
        self.mobs.store(Arc::new(SpawnerMobs {
            entity_type: Some(entity_type),
            entity_nbt: mobs.entity_nbt.clone(),
            data: mobs.data.clone(),
            potentials: None,
        }));
    }
}

impl BlockEntity for MobSpawnerBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        tick_spawner(world, self.position, &self.delay, &self.params(), |next| {
            if let Some(next) = next {
                self.mobs.store(next);
                if let Some(this) = world.get_block_entity(&self.position) {
                    world.update_block_entity(&this);
                }
            }
            world.add_synced_block_event(self.position, &Block::SPAWNER, 1, 0);
        });
    }

    fn from_nbt(nbt: &pumpkin_nbt::compound::NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        let params = parse_spawner_nbt(nbt);
        Self {
            position,
            delay: AtomicI32::new(params.delay),
            max_delay: params.max_delay,
            min_delay: params.min_delay,
            spawn_count: params.spawn_count,
            spawn_range: params.spawn_range,
            max_nearby_entities: params.max_nearby_entities,
            required_player_range: params.required_player_range,
            mobs: ArcSwap::new(params.mobs),
        }
    }

    fn write_nbt(&self, nbt: &mut NbtCompound) {
        self.write_spawner_nbt(nbt);
    }

    fn chunk_data_nbt(&self) -> Option<NbtCompound> {
        let mut final_nbt = NbtCompound::new();
        self.write_spawner_nbt(&mut final_nbt);
        final_nbt.child_tags.remove(SPAWN_POTENTIALS_TAG);
        Some(final_nbt)
    }

    fn bedrock_block_actor_data(
        &self,
        _state_id: pumpkin_data::BlockStateId,
    ) -> Option<NbtCompound> {
        let entity_id = self.mobs.load().entity_type.map_or_else(String::new, |et| {
            super::bedrock::bedrock_item_name(et.resource_name)
        });
        Some(
            super::bedrock::BedrockBlockActorBuilder::new("MobSpawner", self.position)
                .movable(false)
                .put_string("EntityIdentifier", entity_id)
                .put_short("Delay", self.delay.load(Ordering::Relaxed) as i16)
                .put_short("MinSpawnDelay", self.min_delay as i16)
                .put_short("MaxSpawnDelay", self.max_delay as i16)
                .put_short("SpawnCount", self.spawn_count as i16)
                .put_short("MaxNearbyEntities", self.max_nearby_entities as i16)
                .put_short("RequiredPlayerRange", self.required_player_range as i16)
                .put_short("SpawnRange", self.spawn_range as i16)
                .put_float("DisplayEntityWidth", 0.8)
                .put_float("DisplayEntityHeight", 1.8)
                .put_float("DisplayEntityScale", 1.0)
                .finish(),
        )
    }

    fn has_unsaved_changes(&self, saved: &NbtCompound) -> bool {
        self.is_dirty() || self.delay_changed(saved)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use pumpkin_command::{snbt::SnbtParser, string_reader::StringReader};
    use pumpkin_data::dimension::Dimension;
    use pumpkin_util::GameMode;
    use pumpkin_world::chunk::ChunkData;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn configured_slime_keeps_its_size_after_reload() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let pos = BlockPos::new(8, 64, 8);
        world
            .level
            .loaded_chunks
            .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
        let _player = server
            .spawn_simulated_player(
                &world,
                "SpawnerTest",
                Vector3::new(3.5, 64.0, 8.5),
                GameMode::Survival,
            )
            .await?;

        let mut entity = NbtCompound::new();
        entity.put_string("id", "minecraft:slime".to_string());
        entity.put_int("Size", 2);
        entity.put_list("Pos", vec![10.5.into(), 64.0.into(), 8.5.into()]);
        let mut data = NbtCompound::new();
        data.put_compound("entity", entity);
        let mut tag = NbtCompound::new();
        tag.put_compound("SpawnData", data);
        tag.put_short("Delay", 0);
        tag.put_short("SpawnCount", 1);
        let mut saved = NbtCompound::new();
        MobSpawnerBlockEntity::from_nbt(&tag, pos).write_nbt(&mut saved);
        MobSpawnerBlockEntity::from_nbt(&saved, pos).tick(&world);

        let entities = world.entities.load_full();
        let slime = entities
            .iter()
            .find_map(|entity| entity.get_mob()?.as_cube_mob())
            .ok_or("No slime spawned")?;
        assert_eq!(slime.get_size(), 3);
        assert_eq!(slime.get_entity().pos.load(), Vector3::new(10.5, 64.0, 8.5));
        server.shutdown().await;
        Ok(())
    }

    #[test]
    fn mobs_and_rules_that_are_not_used_are_saved() {
        let nbt = SnbtParser::parse_for_commands(&mut StringReader::new(
            "{SpawnData:{entity:{id:'minecraft:zombie'},custom_spawn_rules:{},\
             equipment:{loot_table:'a:b'}},SpawnPotentials:[\
             {weight:1,data:{entity:{id:'minecraft:zombie'}}},\
             {weight:3,data:{entity:{id:'minecraft:husk'}}}]}",
        ));
        let Ok(NbtTag::Compound(nbt)) = nbt else {
            panic!("no compound");
        };
        let mobs = SpawnerMobs::from_nbt(&nbt);
        assert_eq!(mobs.entity_type, Some(&EntityType::ZOMBIE));
        let next = (0..400).filter_map(|_| mobs.next()?.entity_type);
        let husks = next.filter(|next| *next == &EntityType::HUSK).count();
        assert!((240..360).contains(&husks), "{husks} of 400, not about 300");
        let spawner = MobSpawnerBlockEntity::from_nbt(&nbt, BlockPos::new(0, 64, 0));
        let mut saved = NbtCompound::new();
        spawner.write_nbt(&mut saved);
        for name in [SPAWN_DATA_TAG, SPAWN_POTENTIALS_TAG] {
            assert_eq!(saved.get(name), nbt.get(name));
        }

        spawner.set_entity_type(&EntityType::SPIDER);
        let mut saved = NbtCompound::new();
        spawner.write_nbt(&mut saved);
        assert!(!saved.has(SPAWN_POTENTIALS_TAG));
        let data = saved.get_compound(SPAWN_DATA_TAG).unwrap();
        assert!(data.has("custom_spawn_rules"));
        let entity = data.get_compound("entity").unwrap();
        assert_eq!(entity.get_string("id"), Some("minecraft:spider"));
    }

    #[test]
    fn light_limits_have_three_forms() {
        let mut both = NbtCompound::new();
        both.put_int("min_inclusive", 3);
        both.put_int("max_inclusive", 7);
        for limit in [
            NbtTag::Compound(both),
            NbtTag::IntArray(vec![3, 7]),
            NbtTag::List(vec![NbtTag::Int(3), NbtTag::Int(7)]),
        ] {
            let lights: Vec<_> = (0..16)
                .filter(|light| is_in_light_limit(Some(&limit), *light))
                .collect();
            assert_eq!(lights, [3, 4, 5, 6, 7]);
        }
        assert!(is_in_light_limit(Some(&NbtTag::Int(5)), 5));
        assert!(!is_in_light_limit(Some(&NbtTag::Int(5)), 6));
        assert!(is_in_light_limit(None, 15));
    }

    #[test]
    fn delays_as_far_apart_as_possible_are_drawn_from() {
        let delay = AtomicI32::new(0);
        reset_spawner_delay(&delay, -2_000_000_000, 2_000_000_000, || {});
        assert_ne!(delay.load(Ordering::Relaxed), 0);
    }
}
