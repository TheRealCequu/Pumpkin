//! Worlds, their settings and their chunks. Single blocks are in `fast_path`.

use std::{collections::BTreeSet, io::Cursor, sync::Arc};

use pumpkin_core::{
    block::entities::{BlockEntity, block_entity_from_nbt},
    world::World,
};
use pumpkin_data::{
    biome::Biome,
    game_rules::{GameRule, GameRuleValue},
};
use pumpkin_nbt::{
    Nbt, NbtCompound,
    deserializer::{NbtReadHelperJava, NbtStreamReader},
    tag::NbtTag,
};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::chunk::io::Dirtiable;

use crate::{
    calls,
    host::{
        access::{Access, claim_block, claim_chunk, claim_world},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::{common, world},
};

/// Where Bukkit keeps what plugins store on a block entity: `{"plugin:key": value}`.
const BUKKIT_DATA: &str = "PublicBukkitValues";

not_connected! {
    spawn_particle(world::SpawnParticleRequest) -> ();
    get_world_border(world::GetWorldBorderRequest) -> world::WorldBorderData;
    set_world_border(world::SetWorldBorderRequest) -> ();
    set_world_time(world::SetWorldTimeRequest) -> ();
    set_world_weather(world::SetWorldWeatherRequest) -> ();
    set_world_spawn(world::SetWorldSpawnRequest) -> ();
    set_world_difficulty(world::SetWorldDifficultyRequest) -> ();
    set_world_pvp(world::SetWorldPvpRequest) -> ();
    set_world_gamerule(world::SetWorldGameruleRequest) -> ();
    get_world_gamerules(world::GetWorldGamerulesRequest) -> world::GetWorldGamerulesResponse;
    get_world_entities(world::GetWorldEntitiesRequest) -> world::GetWorldEntitiesResponse;
    spawn_world_entity(world::SpawnWorldEntityRequest) -> world::SpawnWorldEntityResponse;
    create_world_explosion(world::CreateWorldExplosionRequest) -> ();
    play_world_sound(world::PlayWorldSoundRequest) -> ();
    set_chunk_force_loaded(world::SetChunkForceLoadedRequest) -> ();
    get_force_loaded_chunks(world::GetForceLoadedChunksRequest) -> world::GetForceLoadedChunksResponse;
    save_world(world::SaveWorldRequest) -> ();
    get_biome(world::GetBiomeRequest) -> world::GetBiomeResponse;
    get_highest_block_y(world::GetHighestBlockYRequest) -> world::GetHighestBlockYResponse;
    get_light_level(world::GetLightLevelRequest) -> world::GetLightLevelResponse;
    strike_lightning(world::StrikeLightningRequest) -> ();
}

pub fn get_worlds(_: common::EmptyRequest) -> CallResult<world::GetWorldsResponse> {
    let worlds = crate::server()?.worlds.load();
    Ok(world::GetWorldsResponse {
        world_uuids: worlds.iter().map(|world| world.uuid.into()).collect(),
    })
}

/// Bukkit knows worlds by their names, but here all dimensions of a level have the same one.
fn bukkit_name(level: &str, dimension: &str) -> String {
    match dimension {
        "minecraft:overworld" => level.to_owned(),
        "minecraft:the_nether" => format!("{level}_nether"),
        "minecraft:the_end" => format!("{level}_the_end"),
        other => format!("{level}_{}", other.replace(':', "_")),
    }
}

pub fn get_world_info(
    request: world::GetWorldInfoRequest,
) -> CallResult<world::GetWorldInfoResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let dimension = &world.dimension;
    let (spawn, spawn_angle, _) = world.get_spawn_location();
    let weather = lock(&world.weather);
    Ok(world::GetWorldInfoResponse {
        min_height: world.min_y,
        max_height: world.min_y + dimension.height,
        height: dimension.height,
        seed: world.level.seed.0.cast_signed(),
        name: bukkit_name(world.get_world_name(), dimension.minecraft_name),
        dimension: dimension.minecraft_name.to_owned(),
        sea_level: world.sea_level,
        logical_height: dimension.logical_height,
        difficulty: format!("{:?}", world.level_info.load().difficulty),
        hardcore: crate::server()?.basic_config.hardcore,
        pvp: matches!(
            world.get_game_rule(&GameRule::Pvp),
            GameRuleValue::Bool(true)
        ),
        spawn_x: spawn.0.x,
        spawn_y: spawn.0.y,
        spawn_z: spawn.0.z,
        spawn_angle,
        time: world.get_time_of_day(),
        full_time: world.get_world_age(),
        is_storm: weather.raining,
        is_thundering: weather.thundering,
        weather_duration: weather.rain_time,
        thunder_duration: weather.thunder_time,
        clear_weather_duration: weather.clear_weather_time,
    })
}

/// The biomes in the order of their numbers.
pub fn get_biomes(_: common::EmptyRequest) -> CallResult<world::GetBiomesResponse> {
    Ok(world::GetBiomesResponse {
        biomes: (0..=u8::MAX)
            .map_while(Biome::from_id)
            .map(|biome| biome.registry_id.to_owned())
            .collect(),
    })
}

pub fn get_loaded_chunks(
    request: world::GetLoadedChunksRequest,
) -> CallResult<world::GetLoadedChunksResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    Ok(world::GetLoadedChunksResponse {
        chunks: world
            .level
            .loaded_chunks
            .iter()
            .map(|chunk| world::ChunkCoordProto {
                x: chunk.key().x,
                z: chunk.key().y,
            })
            .collect(),
    })
}

pub fn get_chunk_block_entities(
    request: world::GetChunkBlockEntitiesRequest,
) -> CallResult<world::GetChunkBlockEntitiesResponse> {
    let chunk = Vector2::new(request.x, request.z);
    let world = claim_chunk(calls::id(request.world_uuid.as_ref())?, chunk, Access::Read)?;
    // One that nobody has asked for yet is only in the saved data.
    let mut positions: BTreeSet<_> = world
        .level
        .read_chunk_sync(&chunk, |chunk| {
            lock(&chunk.pending_block_entities)
                .keys()
                .map(|position| (position.0.x, position.0.y, position.0.z))
                .collect()
        })
        .unwrap_or_default();
    if let Some(live) = world.block_entities.get(&chunk) {
        positions.extend(
            live.keys()
                .map(|position| (position.0.x, position.0.y, position.0.z)),
        );
    }
    Ok(world::GetChunkBlockEntitiesResponse {
        positions: positions
            .into_iter()
            .map(|(x, y, z)| world::BlockCoordProto { x, y, z })
            .collect(),
    })
}

pub fn get_block_entity_nbt(
    request: world::GetBlockEntityNbtRequest,
) -> CallResult<world::GetBlockEntityNbtResponse> {
    let position = BlockPos::new(request.x, request.y, request.z);
    let world = claim_block(
        calls::id(request.world_uuid.as_ref())?,
        &position,
        Access::Write,
    )?;
    let state = world.get_block_state_id(&position);
    let nbt = world.get_block_entity_nbt(&position).or_else(|| {
        // A block entity that the server does not know keeps its data.
        world
            .level
            .read_chunk_sync(&position.chunk_position(), |chunk| {
                lock(&chunk.pending_block_entities).get(&position).cloned()
            })
            .flatten()
    });
    let nbt = nbt.map(|mut nbt| {
        if let Some(data) = world.custom_block_entity_data.get(&position) {
            nbt.put_compound(BUKKIT_DATA, to_bukkit_data(&data));
        }
        Nbt::from(nbt).write().to_vec()
    });
    Ok(world::GetBlockEntityNbtResponse {
        exists: nbt.is_some(),
        nbt: nbt.unwrap_or_default(),
        state: state.as_u16().into(),
    })
}

pub fn set_block_entity_nbt(request: world::SetBlockEntityNbtRequest) -> CallResult<()> {
    let position = BlockPos::new(request.x, request.y, request.z);
    let world = claim_block(
        calls::id(request.world_uuid.as_ref())?,
        &position,
        Access::Write,
    )?;
    if request.remove {
        world.remove_block_entity(&position);
        return Ok(());
    }

    let mut cursor = Cursor::new(request.nbt.as_slice());
    let mut nbt = Nbt::read(&mut NbtReadHelperJava::new(NbtStreamReader(&mut cursor)))
        .map_err(|error| format!("the data of the block entity can't be read: {error}"))?
        .root_tag;
    let data = match nbt.child_tags.remove(BUKKIT_DATA) {
        Some(NbtTag::Compound(data)) => from_bukkit_data(data),
        _ => NbtCompound::new(),
    };

    let existing = world
        .get_block_entity(&position)
        .ok_or_else(|| format!("there is no block entity at {position}"))?;
    let id = nbt.get_string("id").unwrap_or_default();
    if plain(id) != plain(existing.resource_location()) {
        return Err(format!(
            "{id} can't be stored at {position}, where a {} is",
            existing.resource_location()
        )
        .into());
    }
    // Before the rest, which already saves the block entity with it.
    if data.is_empty() {
        world.custom_block_entity_data.remove(&position);
    } else {
        world.custom_block_entity_data.insert(position, data);
    }

    if !set_items(&world, &existing, &nbt) {
        // An open window would keep the items of the old block entity.
        world.close_container_screens_at(&position);
        world
            .load_block_entity_nbt(position, &nbt)
            .ok_or_else(|| format!("the data does not fit the block entity at {position}"))?;
    }
    world
        .level
        .read_chunk_sync(&position.chunk_position(), |chunk| chunk.mark_dirty(true));
    Ok(())
}

fn plain(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// Writes the slots that differ into the inventory that is there, so everybody who has it open
/// goes on with it. Returns false if something else than items is different, too.
fn set_items(world: &Arc<World>, existing: &Arc<dyn BlockEntity>, nbt: &NbtCompound) -> bool {
    let without_items = |entity: &dyn BlockEntity| {
        let mut nbt = NbtCompound::new();
        entity.write_nbt(&mut nbt);
        nbt.child_tags.remove("Items");
        nbt
    };
    let Some(wanted) = block_entity_from_nbt(nbt) else {
        return false;
    };
    if without_items(wanted.as_ref()) != without_items(existing.as_ref()) {
        return false;
    }
    let (Some(wanted), Some(items)) =
        (wanted.get_inventory(), Arc::clone(existing).get_inventory())
    else {
        return false;
    };
    let mut changed = false;
    for slot in 0..items.size() {
        let stack = wanted.get_stack(slot);
        if !stack.are_equal(&items.get_stack(slot)) {
            items.set_stack(slot, stack);
            changed = true;
        }
    }
    if changed {
        items.mark_dirty();
        existing.set_changed(world);
        let position = existing.get_position();
        world.update_neighbour_for_output_signal(&position, world.get_block(&position));
    }
    true
}

/// We keep the data of a plugin in a compound of its own: `{"plugin": {"key": value}}`. Data
/// that came with a world from another server may have Bukkit's form already.
fn to_bukkit_data(ours: &NbtCompound) -> NbtCompound {
    let mut data = NbtCompound::new();
    for (name, value) in &ours.child_tags {
        match value {
            _ if name.contains(':') => data.put(name, value.clone()),
            NbtTag::Compound(keys) => {
                for (key, value) in &keys.child_tags {
                    data.put(&format!("{name}:{key}"), value.clone());
                }
            }
            _ => {}
        }
    }
    data
}

fn from_bukkit_data(bukkit: NbtCompound) -> NbtCompound {
    let mut data = NbtCompound::new();
    for (name, value) in bukkit.child_tags {
        let Some((plugin, key)) = name.split_once(':') else {
            continue;
        };
        if let Some(NbtTag::Compound(keys)) = data.child_tags.get_mut(plugin) {
            keys.put(key, value);
        } else {
            let mut keys = NbtCompound::new();
            keys.put(key, value);
            data.put_compound(plugin, keys);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_of_plugins_keeps_its_names() {
        let mut bukkit = NbtCompound::new();
        bukkit.put_int("shop:owner", 1);
        bukkit.put_int("shop:price/buy", 2);
        bukkit.put_int("lock:owner", 3);

        let ours = from_bukkit_data(bukkit.clone());
        let shop = ours.get_compound("shop").expect("one compound per plugin");
        assert_eq!(shop.get_int("price/buy"), Some(2));
        assert_eq!(to_bukkit_data(&ours), bukkit);
        assert_eq!(to_bukkit_data(&bukkit), bukkit, "it has that form already");
    }
}
