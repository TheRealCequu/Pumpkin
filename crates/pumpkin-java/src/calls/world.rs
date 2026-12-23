//! Worlds, their settings and their chunks. Single blocks are in `fast_path`.

use pumpkin_data::game_rules::{GameRule, GameRuleValue};

use crate::{
    calls,
    host::{
        access::{Access, claim_world},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::{common, world},
};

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
    get_block_entity_nbt(world::GetBlockEntityNbtRequest) -> world::GetBlockEntityNbtResponse;
    set_block_entity_nbt(world::SetBlockEntityNbtRequest) -> ();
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
