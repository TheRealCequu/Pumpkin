//! Worlds, their settings and their chunks. Single blocks are in `fast_path`.
#![expect(
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "every call of the services has the same signature"
)]

use std::{
    collections::BTreeSet,
    io::Cursor,
    num::NonZero,
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

use bytes::Bytes;
use pumpkin_core::{
    block::entities::{BlockEntity, block_entity_from_nbt},
    net::ClientPlatform,
    plugin::world::{lightning_strike::LightningCause, weather_change::WeatherCause},
    world::{
        BlockInteraction, ExplosionInteraction, World, explosion::Explosion,
        map::find_nearest_structure_for_destination,
    },
};
use pumpkin_data::item_stack::keep_unread_aside;
use pumpkin_data::{
    biome::Biome,
    dimension::Dimension,
    entity::MobCategory,
    game_rules::{GameRule, GameRuleValue},
};
use pumpkin_nbt::{
    Nbt, NbtCompound,
    deserializer::{NbtReadHelperJava, NbtStreamReader},
    tag::NbtTag,
};
use pumpkin_util::{
    Difficulty,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::{
    chunk::io::Dirtiable,
    generation::generator::biome_finder::find_closest_biome_3d,
    level::{Level, UnloadHoldArea},
};
use tracing::error;

use crate::{
    calls,
    events::world::{LIGHTNING_CAUSES, WEATHER_CAUSES, named},
    host::{
        access::{Access, claim_block, claim_chunk, claim_world},
        ffi::CallResult,
        lock, lock_chunk,
    },
    proto::patchbukkit::{common, world},
};

/// Where Bukkit keeps what plugins store on a block entity: `{"plugin:key": value}`.
const BUKKIT_DATA: &str = "PublicBukkitValues";
/// Only this server has a block entity for beds.
const BED: &str = "minecraft:bed";
/// The same on a chunk.
const BUKKIT_CHUNK_DATA: &str = "ChunkBukkitValues";
/// How long a plugin may wait for the unloading of a chunk.
const UNLOAD_PATIENCE: Duration = Duration::from_millis(250);

not_connected! {
    get_world_entities(world::GetWorldEntitiesRequest) -> world::GetWorldEntitiesResponse;
    spawn_world_entity(world::SpawnWorldEntityRequest) -> world::SpawnWorldEntityResponse;
}

pub fn get_worlds(_: common::EmptyRequest) -> CallResult<world::GetWorldsResponse> {
    let worlds = crate::server()?.worlds.load();
    Ok(world::GetWorldsResponse {
        world_uuids: worlds.iter().map(|world| world.uuid.into()).collect(),
    })
}

/// Bukkit knows worlds by their names, but here all dimensions of a level have the same one. Only
/// a world that is alone in its folder is called like it, whatever its dimension is.
fn bukkit_name(level: &str, dimension: &str, is_alone: bool) -> String {
    match dimension {
        _ if is_alone => level.to_owned(),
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
    let info = world.folder_info.load();
    let clock = lock(&world.level_time).clone();
    let weather = lock(&world.weather);
    let folder = &world.level.level_folder;
    let name = world
        .extra_world_name()
        .unwrap_or_else(|| world.get_world_name().to_owned());
    let is_alone = !world.is_in_main_folder()
        && !Level::dimension_folder(&folder.root_folder, &Dimension::OVERWORLD).exists();
    Ok(world::GetWorldInfoResponse {
        min_height: world.min_y,
        max_height: world.min_y + dimension.height,
        height: dimension.height,
        seed: world.level.seed.0.cast_signed(),
        name: bukkit_name(&name, dimension.minecraft_name, is_alone),
        folder: folder.dim_folder.display().to_string(),
        level_folder: folder.root_folder.display().to_string(),
        dimension: dimension.minecraft_name.to_owned(),
        sea_level: world.sea_level,
        logical_height: dimension.logical_height,
        difficulty: format!("{:?}", world.level_info.load().difficulty),
        hardcore: crate::server()?.basic_config.hardcore,
        pvp: matches!(
            world.get_game_rule(&GameRule::Pvp),
            GameRuleValue::Bool(true)
        ),
        spawn_x: info.spawn_x,
        spawn_y: info.spawn_y,
        spawn_z: info.spawn_z,
        spawn_angle: info.spawn_yaw,
        spawn_pitch: info.spawn_pitch,
        auto_save: world.level.has_autosave(),
        view_distance: world.view_distances().0.get().into(),
        simulation_distance: world.simulation_distance().get().into(),
        has_spawn: info.spawn_dimension == dimension.minecraft_name,
        clock_ticks: clock.time_of_day,
        clock_partial_tick: clock.partial_tick,
        clock_rate: clock.rate,
        clock_paused: clock.paused,
        game_time: clock.world_age,
        is_storm: weather.raining,
        is_thundering: weather.thundering,
        weather_duration: weather.rain_time,
        thunder_duration: weather.thunder_time,
        clear_weather_duration: weather.clear_weather_time,
    })
}

/// Without an event, which Java has fired already.
pub fn set_world_time(request: world::SetWorldTimeRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    let clock = {
        let mut clock = lock(&world.level_time);
        if clock.time_of_day != request.clock_ticks {
            clock.set_time(request.clock_ticks);
        }
        clock.set_rate(request.clock_rate);
        clock.set_paused(request.clock_paused);
        clock.clone()
    };
    clock.send_time(&world);
    Ok(())
}

pub fn set_world_weather(request: world::SetWorldWeatherRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    {
        let mut weather = lock(&world.weather);
        if let Some(ticks) = request.weather_duration {
            weather.rain_time = ticks;
        }
        if let Some(ticks) = request.thunder_duration {
            weather.thunder_time = ticks;
        }
        if let Some(ticks) = request.clear_weather_duration {
            weather.clear_weather_time = ticks;
        }
    }
    let cause = named(&WEATHER_CAUSES, &request.cause).unwrap_or(WeatherCause::Unknown);
    if let Some(raining) = request.storm {
        world.change_rain(raining, cause);
    }
    if let Some(thundering) = request.thundering {
        world.change_thunder(thundering, cause);
    }
    Ok(())
}

pub fn get_world_border(
    request: world::GetWorldBorderRequest,
) -> CallResult<world::WorldBorderData> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let border = *lock(&world.worldborder);
    Ok(world::WorldBorderData {
        center_x: border.center_x,
        center_z: border.center_z,
        size: border.new_diameter,
        target_size: border.target_diameter(),
        lerp_ticks: border.lerp_ticks(),
        warning_time: border.warning_time,
        warning_blocks: border.warning_blocks,
        damage_per_block: border.damage_per_block,
        damage_buffer: border.buffer,
    })
}

pub fn set_world_border(request: world::SetWorldBorderRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    let mut border = lock(&world.worldborder);
    if let (Some(x), Some(z)) = (request.center_x, request.center_z) {
        border.set_center(&world, x, z);
    }
    if let Some(size) = request.size {
        border.set_diameter(&world, size, Some(request.lerp_ticks));
    }
    if let Some(ticks) = request.warning_time {
        border.set_warning_delay(&world, ticks);
    }
    if let Some(blocks) = request.warning_blocks {
        border.set_warning_distance(&world, blocks);
    }
    if let Some(damage) = request.damage_per_block {
        border.set_damage_per_block(damage);
    }
    if let Some(blocks) = request.damage_buffer {
        border.set_damage_buffer(blocks);
    }
    Ok(())
}

pub fn set_world_spawn(request: world::SetWorldSpawnRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    world.set_spawn_location(
        BlockPos::new(request.x, request.y, request.z),
        request.angle,
        request.pitch,
    );
    Ok(())
}

pub fn set_world_difficulty(request: world::SetWorldDifficultyRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    let difficulty = match request.difficulty.as_str() {
        "PEACEFUL" => Difficulty::Peaceful,
        "EASY" => Difficulty::Easy,
        "NORMAL" => Difficulty::Normal,
        "HARD" => Difficulty::Hard,
        other => return Err(format!("there is no difficulty {other}").into()),
    };
    if request.ignore_lock || !world.level_info.load().difficulty_locked {
        world.set_difficulty(difficulty);
    }
    Ok(())
}

pub fn set_world_limits(request: world::SetWorldLimitsRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    let distance = |chunks: i32| {
        u8::try_from(chunks)
            .ok()
            .and_then(NonZero::new)
            .ok_or_else(|| format!("{chunks} is no distance"))
    };
    if let Some(enabled) = request.auto_save {
        if enabled {
            world.level.set_autosave(true);
        } else {
            // Unloads still write: a plugin may leave it off for good.
            world.level.save_enabled.store(false, Ordering::Relaxed);
        }
    }
    if let Some(chunks) = request.view_distance {
        world.set_view_distance(distance(chunks)?);
    }
    if let Some(chunks) = request.simulation_distance {
        world.set_simulation_distance(distance(chunks)?);
    }
    for (name, limit) in request.spawns {
        let category = match name.as_str() {
            "MONSTER" => &MobCategory::MONSTER,
            "ANIMAL" => &MobCategory::CREATURE,
            "WATER_ANIMAL" => &MobCategory::WATER_CREATURE,
            "WATER_AMBIENT" => &MobCategory::WATER_AMBIENT,
            "WATER_UNDERGROUND_CREATURE" => &MobCategory::UNDERGROUND_WATER_CREATURE,
            "AMBIENT" => &MobCategory::AMBIENT,
            "AXOLOTL" => &MobCategory::AXOLOTLS,
            other => return Err(format!("there is no limit for {other}").into()),
        };
        world.set_spawn_limit(category, (limit >= 0).then_some(limit));
    }
    Ok(())
}

pub fn get_world_gamerules(
    request: world::GetWorldGamerulesRequest,
) -> CallResult<world::GetWorldGamerulesResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let info = world.folder_info.load();
    Ok(world::GetWorldGamerulesResponse {
        gamerules: GameRule::all()
            .iter()
            .filter(|rule| info.is_game_rule_enabled(rule))
            .map(|rule| (rule.to_string(), world.get_game_rule(rule).to_string()))
            .collect(),
    })
}

pub fn set_world_gamerule(request: world::SetWorldGameruleRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    let name = plain(&request.rule);
    let rule = GameRule::all()
        .iter()
        .find(|rule| rule.to_string() == name)
        .ok_or_else(|| format!("there is no game rule {name}"))?;
    let wrong = || format!("{} is no value for {name}", request.value);
    let value = match world.get_game_rule(rule) {
        GameRuleValue::Int(_) => GameRuleValue::Int(request.value.parse().map_err(|_| wrong())?),
        GameRuleValue::Bool(_) => GameRuleValue::Bool(request.value.parse().map_err(|_| wrong())?),
    };
    if world.set_game_rule(rule, value) {
        Ok(())
    } else {
        Err(wrong().into())
    }
}

pub fn create_world_explosion(
    request: world::CreateWorldExplosionRequest,
) -> CallResult<world::DoneResponse> {
    let center = Vector3::new(request.x, request.y, request.z);
    // Above and below the world it still reaches the blocks of the chunk.
    let world = claim_chunk(
        calls::id(request.world_uuid.as_ref())?,
        BlockPos::floored_v(center).chunk_position(),
        Access::Write,
    )?;
    let interaction = match request.interaction.as_str() {
        // Without a game rule that keeps some of the drops back.
        "STANDARD" => BlockInteraction::Destroy,
        "NONE" => world.get_block_interaction(ExplosionInteraction::None),
        "BLOCK" => world.get_block_interaction(ExplosionInteraction::Block),
        "MOB" => world.get_block_interaction(ExplosionInteraction::Mob),
        "TNT" => world.get_block_interaction(ExplosionInteraction::Tnt),
        "TRIGGER" => world.get_block_interaction(ExplosionInteraction::Trigger),
        other => return Err(format!("there is no explosion of the kind {other}").into()),
    };
    // One that only Java has can't take part.
    let source = request
        .source
        .as_ref()
        .map(|id| calls::id(Some(id)))
        .transpose()?
        .and_then(|id| world.get_entity_by_uuid(id));
    let mut explosion = Explosion::new(request.power, center, interaction)
        .with_fire(request.set_fire)
        .hurting_source(request.hurt_source);
    if let Some(source) = &source {
        explosion = explosion.with_source(source.as_ref());
    }
    Ok(world::DoneResponse {
        done: world.run_explosion(&explosion),
    })
}

/// Only asks the plugins, Java adds the lightning.
pub fn strike_lightning(request: world::StrikeLightningRequest) -> CallResult<world::DoneResponse> {
    let position = Vector3::new(request.x, request.y, request.z);
    // Above and below the world it still reaches the blocks of the chunk.
    let world = claim_chunk(
        calls::id(request.world_uuid.as_ref())?,
        BlockPos::floored_v(position).chunk_position(),
        Access::Write,
    )?;
    let cause = named(&LIGHTNING_CAUSES, &request.cause).unwrap_or(LightningCause::Unknown);
    Ok(world::DoneResponse {
        done: world.may_strike(position, request.effect_only, cause),
    })
}

pub fn broadcast_packet(
    request: world::BroadcastPacketRequest,
) -> CallResult<world::BroadcastPacketResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let center = Vector3::new(request.x, request.y, request.z);
    let player = |id: Option<&common::Uuid>| id.map(|id| calls::id(Some(id))).transpose();
    let except = player(request.except.as_ref())?;
    let only = player(request.only.as_ref())?;
    let packet = Bytes::from(request.packet);
    let mut players = 0;
    for player in world.players.load().iter() {
        let id = player.gameprofile.id;
        if Some(id) == except
            || only.is_some_and(|only| only != id)
            || player.position().squared_distance_to_vec(&center) >= request.range * request.range
        {
            continue;
        }
        if let ClientPlatform::Java(client) = player.client.as_ref()
            && client.try_enqueue_packet_data(packet.clone())
        {
            players += 1;
        }
    }
    Ok(world::BroadcastPacketResponse { players })
}

pub fn hold_chunk(request: world::HoldChunkRequest) -> CallResult<()> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    world.hold_chunk(Vector2::new(request.x, request.z), request.hold);
    Ok(())
}

pub fn get_chunk_data(request: world::ChunkRequest) -> CallResult<world::GetChunkDataResponse> {
    let chunk = Vector2::new(request.x, request.z);
    let id = calls::id(request.world_uuid.as_ref())?;
    let found = claim_world(id, Access::Read)?;
    let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
    let world = claim_chunk(id, chunk, Access::Read)?;
    let (values, inhabited_time) = world
        .level
        .read_chunk_sync(&chunk, |chunk| {
            let values = match lock(&chunk.preserved_tags).get(BUKKIT_CHUNK_DATA) {
                Some(NbtTag::Compound(values)) => Nbt::from(values.clone()).write(),
                _ => Bytes::new(),
            };
            (values, chunk.inhabited_time.load(Ordering::Relaxed))
        })
        .ok_or("the chunk was unloaded again")?;
    Ok(world::GetChunkDataResponse {
        values: values.into(),
        inhabited_time: inhabited_time.cast_signed(),
    })
}

pub fn set_chunk_data(request: world::SetChunkDataRequest) -> CallResult<()> {
    let at = request.chunk.ok_or("there is no chunk")?;
    let chunk = Vector2::new(at.x, at.z);
    let id = calls::id(at.world_uuid.as_ref())?;
    let found = claim_world(id, Access::Read)?;
    let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
    let world = claim_chunk(id, chunk, Access::Write)?;
    let values = request.values.as_deref().map(read_nbt).transpose()?;
    world
        .level
        .read_chunk_sync(&chunk, |chunk| {
            if let Some(values) = &values {
                let mut tags = lock(&chunk.preserved_tags);
                if values.is_empty() {
                    tags.child_tags.remove(BUKKIT_CHUNK_DATA);
                } else {
                    tags.put(BUKKIT_CHUNK_DATA, NbtTag::Compound(values.clone()));
                }
            }
            if let Some(time) = request.inhabited_time {
                chunk
                    .inhabited_time
                    .store(time.cast_unsigned(), Ordering::Relaxed);
            }
            chunk.mark_dirty(true);
        })
        .ok_or_else(|| "the chunk was unloaded again".into())
}

pub fn resend_chunk(request: world::ChunkRequest) -> CallResult<world::DoneResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    Ok(world::DoneResponse {
        done: world.resend_chunk(Vector2::new(request.x, request.z)),
    })
}

/// The server unloads a chunk by itself soon after nobody needs it any more, so this only waits.
pub fn unload_chunk(request: world::ChunkRequest) -> CallResult<world::DoneResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let chunk = Vector2::new(request.x, request.z);
    // Otherwise it looks for chunks that nobody needs once a second.
    world.level.should_unload.store(true, Ordering::Relaxed);
    world.level.level_channel.notify();
    let end = Instant::now() + UNLOAD_PATIENCE;
    while world.level.is_chunk_loaded(&chunk)
        && !world.level.is_chunk_retained(&chunk)
        && Instant::now() < end
    {
        thread::sleep(Duration::from_millis(1));
    }
    Ok(world::DoneResponse {
        done: !world.level.is_chunk_loaded(&chunk),
    })
}

pub fn set_chunk_force_loaded(
    request: world::SetChunkForceLoadedRequest,
) -> CallResult<world::SetChunkForceLoadedResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Write)?;
    Ok(world::SetChunkForceLoadedResponse {
        changed: world.set_chunk_forced(Vector2::new(request.x, request.z), request.forced),
    })
}

pub fn get_force_loaded_chunks(
    request: world::GetForceLoadedChunksRequest,
) -> CallResult<world::GetForceLoadedChunksResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let chunks = lock(&world.forced_chunks);
    Ok(world::GetForceLoadedChunksResponse {
        chunks: chunks
            .iter()
            .map(|chunk| world::ChunkCoordProto {
                x: chunk.x,
                z: chunk.y,
            })
            .collect(),
    })
}

pub fn locate_structure(request: world::LocateRequest) -> CallResult<world::LocateResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let origin = BlockPos::new(request.x, request.y, request.z);
    let distance = |found: &BlockPos| {
        let x = i64::from(found.0.x) - i64::from(origin.0.x);
        let z = i64::from(found.0.z) - i64::from(origin.0.z);
        x * x + z * z
    };
    let nearest = request
        .keys
        .into_iter()
        .filter_map(|key| {
            let found =
                find_nearest_structure_for_destination(&world, origin, &key, request.radius)?;
            Some((found, key))
        })
        .min_by_key(|(found, _)| distance(found));
    Ok(located(nearest))
}

pub fn locate_biome(request: world::LocateRequest) -> CallResult<world::LocateResponse> {
    let world = claim_world(calls::id(request.world_uuid.as_ref())?, Access::Read)?;
    let wanted = request
        .keys
        .iter()
        .filter_map(|key| Biome::from_name(plain(key)))
        .map(|biome| biome.id)
        .collect();
    let nearest = find_closest_biome_3d(
        &world.level.world_gen.load_full(),
        BlockPos::new(request.x, request.y, request.z),
        &wanted,
        request.radius,
        request.horizontal_step.max(1),
        request.vertical_step.max(1),
    );
    Ok(located(nearest.map(|(found, biome)| {
        (found, format!("minecraft:{}", biome.registry_id))
    })))
}

fn located(nearest: Option<(BlockPos, String)>) -> world::LocateResponse {
    nearest.map_or_else(world::LocateResponse::default, |(found, key)| {
        world::LocateResponse {
            key,
            x: found.0.x,
            y: found.0.y,
            z: found.0.z,
        }
    })
}

/// Begins to save and doesn't wait for the end, because the save asks the plugins on this thread.
pub fn save_world(request: world::SaveWorldRequest) -> CallResult<()> {
    let world: Arc<World> = Arc::clone(&*claim_world(
        calls::id(request.world_uuid.as_ref())?,
        Access::Read,
    )?);
    crate::server()?.runtime.spawn(async move {
        if let Err(error) = world.save().await {
            error!("Failed to save a world for a plugin: {error}");
        }
    });
    Ok(())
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
    let id = calls::id(request.world_uuid.as_ref())?;
    let found = claim_world(id, Access::Read)?;
    let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
    let world = claim_chunk(id, chunk, Access::Read)?;
    // One that nobody has asked for yet is only in the saved data.
    let mut positions: BTreeSet<_> = world
        .level
        .read_chunk_sync(&chunk, |chunk| {
            lock_chunk(&chunk.pending_block_entities)
                .iter()
                .filter(|(_, nbt)| nbt.get_string("id") != Some(BED))
                .map(|(position, _)| (position.0.x, position.0.y, position.0.z))
                .collect()
        })
        .unwrap_or_default();
    if let Some(live) = world.block_entities.get(&chunk) {
        positions.extend(
            live.iter()
                .filter(|(_, entity)| entity.resource_location() != BED)
                .map(|(position, _)| (position.0.x, position.0.y, position.0.z)),
        );
    }
    Ok(world::GetChunkBlockEntitiesResponse {
        positions: positions
            .into_iter()
            .map(|(x, y, z)| world::BlockCoordProto { x, y, z })
            .collect(),
    })
}

/// With what plugins have stored on the block entity, as `PumpkinCustomData`.
pub fn block_entity_to_java(mut nbt: NbtCompound) -> Vec<u8> {
    if let Some(NbtTag::Compound(data)) = nbt.child_tags.remove("PumpkinCustomData") {
        nbt.put_compound(BUKKIT_DATA, to_bukkit_data(&data));
    }
    Nbt::from(nbt).write().to_vec()
}

pub fn get_block_entity_nbt(
    request: world::GetBlockEntityNbtRequest,
) -> CallResult<world::GetBlockEntityNbtResponse> {
    let position = BlockPos::new(request.x, request.y, request.z);
    let id = calls::id(request.world_uuid.as_ref())?;
    let found = claim_world(id, Access::Read)?;
    let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
    let world = claim_block(id, &position, Access::Write)?;
    let state = world.get_block_state_id(&position);
    let nbt = keep_unread_aside(|| world.get_block_entity_nbt(&position)).or_else(|| {
        // A block entity that the server does not know keeps its data.
        world
            .level
            .read_chunk_sync(&position.chunk_position(), |chunk| {
                lock_chunk(&chunk.pending_block_entities)
                    .get(&position)
                    .cloned()
            })
            .flatten()
    });
    let nbt = nbt.map(|mut nbt| {
        if let Some(data) = world.custom_block_entity_data.get(&position) {
            nbt.put_compound("PumpkinCustomData", data.clone());
        }
        block_entity_to_java(nbt)
    });
    Ok(world::GetBlockEntityNbtResponse {
        exists: nbt.is_some(),
        nbt: nbt.unwrap_or_default(),
        state: state.as_u16().into(),
    })
}

fn read_nbt(bytes: &[u8]) -> CallResult<NbtCompound> {
    let mut cursor = Cursor::new(bytes);
    Nbt::read(&mut NbtReadHelperJava::new(NbtStreamReader(&mut cursor)))
        .map(|nbt| nbt.root_tag)
        .map_err(|error| format!("the data can't be read: {error}").into())
}

pub fn set_block_entity_nbt(request: world::SetBlockEntityNbtRequest) -> CallResult<()> {
    let position = BlockPos::new(request.x, request.y, request.z);
    let id = calls::id(request.world_uuid.as_ref())?;
    let found = claim_world(id, Access::Read)?;
    let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
    let world = claim_block(id, &position, Access::Write)?;
    if request.remove {
        world.remove_block_entity(&position);
        return Ok(());
    }

    let mut nbt = read_nbt(&request.nbt)?;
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
