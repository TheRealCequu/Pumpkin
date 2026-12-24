//! Calls that plugins make thousands of times in a tick. They take and return numbers instead of
//! messages. `NativeFastPathFfi.java` is the other half.
//!
//! A negative answer stands for an error. Java asks for its text then.

use std::{ffi::c_int, slice};

use bytes::Bytes;
use pumpkin_core::net::ClientPlatform;
use pumpkin_data::{
    Block, BlockDirection, BlockStateId,
    biome::Biome,
    fluid::Fluid,
    tag::{self, Taggable},
};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::{
    biome::cached_chunk_resolver::CachedChunkBiomeResolver,
    chunk::{
        ChunkData, ChunkHeightmapType,
        format::LightContainer,
        palette::{BlockPalette, SectionBiomePalette},
    },
    level::UnloadHoldArea,
    tick::TickPriority,
    world::BlockFlags,
};
use uuid::Uuid;

use super::while_loaded;
use crate::host::{
    access::{Access, claim_block, claim_chunk, claim_entity, claim_player, claim_world},
    ffi::{CallError, CallResult, error_length, error_text, serve_number},
};

const SECTION_BLOCKS: usize = BlockPalette::SIZE * BlockPalette::SIZE * BlockPalette::SIZE;

/// The calls by the name under which `NativeFastPathFfi.init` binds them.
pub fn functions() -> [(&'static str, *const ()); 20] {
    [
        ("errorText", error_text as *const ()),
        ("errorLength", error_length as *const ()),
        ("getBlockStateId", get_block_state_id as *const ()),
        ("setBlockStateId", set_block_state_id as *const ()),
        ("teleportEntity", teleport_entity as *const ()),
        ("setEntityVelocity", set_entity_velocity as *const ()),
        (
            "setPacketInterception",
            set_packet_interception as *const (),
        ),
        ("syncEntityState", sync_entity_state as *const ()),
        ("sendRawPacket", send_raw_packet as *const ()),
        ("loadChunk", load_chunk as *const ()),
        ("isChunkGenerated", is_chunk_generated as *const ()),
        ("isChunkLoaded", is_chunk_loaded as *const ()),
        ("readSectionBlocks", read_section_blocks as *const ()),
        ("readSectionBiomes", read_section_biomes as *const ()),
        ("readSectionLight", read_section_light as *const ()),
        ("getBiomeId", get_biome_id as *const ()),
        ("setBiomeId", set_biome_id as *const ()),
        ("getLight", get_light as *const ()),
        ("getHeight", get_height as *const ()),
        ("updateBlock", update_block as *const ()),
    ]
}

const fn uuid(high: i64, low: i64) -> Uuid {
    Uuid::from_u64_pair(high.cast_unsigned(), low.cast_unsigned())
}

/// Block states have the same numbers as in Minecraft, so Java can use them as they are.
extern "C" fn get_block_state_id(high: i64, low: i64, x: c_int, y: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.getBlockStateId", || {
        let position = BlockPos::new(x, y, z);
        while_loaded(|| {
            let world = claim_block(uuid(high, low), &position, Access::Read)?;
            if !world.is_in_build_limit(position) {
                return Ok(Some(Block::VOID_AIR.default_state.id.as_u16().into()));
            }
            Ok(world
                .get_block_state_id_if_loaded(&position)
                .map(|state| state.as_u16().into()))
        })
    })
}

/// Returns 1 if there is a different block now.
extern "C" fn set_block_state_id(
    high: i64,
    low: i64,
    x: c_int,
    y: c_int,
    z: c_int,
    state: c_int,
    flags: c_int,
) -> c_int {
    serve_number("NativeFastPathFfi.setBlockStateId", || {
        let position = BlockPos::new(x, y, z);
        let state = u16::try_from(state)
            .ok()
            .and_then(BlockStateId::new)
            .ok_or_else(|| format!("there is no block state {state}"))?;
        while_loaded(|| {
            let world = claim_block(uuid(high, low), &position, Access::Write)?;
            if !world.is_in_build_limit(position) {
                return Ok(Some(0));
            }
            Ok(world
                .set_block_state_if(&position, state, block_flags(flags), |_| true)
                .map(|before| (before != state).into()))
        })
    })
}

/// Turns the flags of Minecraft's `Level.setBlock` into ours.
fn block_flags(flags: c_int) -> BlockFlags {
    [
        (1, BlockFlags::NOTIFY_NEIGHBORS),
        (2, BlockFlags::NOTIFY_LISTENERS),
        (16, BlockFlags::UPDATE_KNOWN_SHAPE),
        (32, BlockFlags::SKIP_DROPS),
        (64, BlockFlags::MOVED),
        (128, BlockFlags::SKIP_REDSTONE_WIRE_STATE_REPLACEMENT),
        (256, BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK),
        (512, BlockFlags::SKIP_BLOCK_ADDED_CALLBACK),
    ]
    .into_iter()
    .filter(|(bit, _)| flags & bit != 0)
    .fold(BlockFlags::empty(), |all, (_, flag)| all | flag)
}

extern "C" fn teleport_entity(
    _high: i64,
    _low: i64,
    _world_high: i64,
    _world_low: i64,
    _x: f64,
    _y: f64,
    _z: f64,
    _yaw: f32,
    _pitch: f32,
) -> c_int {
    serve_number("NativeFastPathFfi.teleportEntity", not_connected)
}

extern "C" fn set_entity_velocity(_high: i64, _low: i64, _x: f64, _y: f64, _z: f64) -> c_int {
    serve_number("NativeFastPathFfi.setEntityVelocity", not_connected)
}

extern "C" fn set_packet_interception(_enabled: c_int) -> c_int {
    serve_number("NativeFastPathFfi.setPacketInterception", not_connected)
}

/// `state` has room for x, y, z, the velocity, yaw and pitch.
///
/// # Safety
///
/// Java passes memory of this size.
unsafe extern "C" fn sync_entity_state(high: i64, low: i64, state: *mut f64) -> c_int {
    serve_number("NativeFastPathFfi.syncEntityState", || {
        let claimed = claim_entity(uuid(high, low), Access::Read)?;
        let entity = claimed.get_entity();
        let position = entity.pos.load();
        let velocity = entity.velocity.load();
        let values = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            entity.yaw.load().into(),
            entity.pitch.load().into(),
        ];
        // SAFETY: the caller has room for these values.
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), state, values.len()) };
        Ok(1)
    })
}

/// Queues a packet with its id and without its length. Returns 0 if the player is gone.
///
/// # Safety
///
/// `packet` must point to `length` bytes.
unsafe extern "C" fn send_raw_packet(
    high: i64,
    low: i64,
    packet: *const u8,
    length: c_int,
) -> c_int {
    serve_number("NativeFastPathFfi.sendRawPacket", || {
        let length = usize::try_from(length).map_err(|_| "a packet has no length")?;
        // SAFETY: the caller keeps the packet until this returns.
        let packet = unsafe { std::slice::from_raw_parts(packet, length) };
        let Ok(player) = claim_player(uuid(high, low), Access::Read) else {
            return Ok(0);
        };
        Ok(match player.client.as_ref() {
            ClientPlatform::Java(client) => {
                client.try_enqueue_packet_data(Bytes::copy_from_slice(packet))
            }
            ClientPlatform::Bedrock(_) | ClientPlatform::SimulatedPlayer(_) => false,
        }
        .into())
    })
}

/// Returns 0 if the chunk was never generated and must not be generated now.
extern "C" fn load_chunk(high: i64, low: i64, x: c_int, z: c_int, generate: c_int) -> c_int {
    serve_number("NativeFastPathFfi.loadChunk", || {
        if generate == 0 && !is_generated(uuid(high, low), x, z)? {
            return Ok(0);
        }
        let _loaded = claim_chunk(uuid(high, low), Vector2::new(x, z), Access::Read)?;
        Ok(1)
    })
}

extern "C" fn is_chunk_generated(high: i64, low: i64, x: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.isChunkGenerated", || {
        is_generated(uuid(high, low), x, z).map(Into::into)
    })
}

fn is_generated(world: Uuid, x: i32, z: i32) -> CallResult<bool> {
    let world = claim_world(world, Access::Read)?;
    crate::wait(world.level.is_chunk_generated(Vector2::new(x, z)))
}

extern "C" fn is_chunk_loaded(high: i64, low: i64, x: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.isChunkLoaded", || {
        let world = claim_world(uuid(high, low), Access::Read)?;
        Ok(world.level.is_chunk_loaded(&Vector2::new(x, z)).into())
    })
}

/// Loads the chunk and looks at it.
fn read_chunk<T>(world: Uuid, x: i32, z: i32, read: impl Fn(&ChunkData) -> T) -> CallResult<T> {
    let chunk = Vector2::new(x, z);
    while_loaded(|| {
        Ok(claim_chunk(world, chunk, Access::Read)?
            .level
            .read_chunk_sync(&chunk, |chunk| read(chunk)))
    })
}

fn outside() -> CallError {
    "there is no such chunk section".into()
}

/// Writes the states of a section, x first, then z, then y. `section` counts from the bottom of
/// the world. Returns 0 if all of them are the first one, which is the only one written then.
extern "C" fn read_section_blocks(
    high: i64,
    low: i64,
    x: c_int,
    section: c_int,
    z: c_int,
    states: *mut u16,
) -> c_int {
    serve_number("NativeFastPathFfi.readSectionBlocks", || {
        let palette = read_chunk(uuid(high, low), x, z, |chunk| {
            chunk
                .section
                .with_blocks(|sections| sections.get(usize::try_from(section).ok()?).cloned())
        })?
        .ok_or_else(outside)?;
        // SAFETY: Java passes room for a whole section.
        let states = unsafe { slice::from_raw_parts_mut(states, SECTION_BLOCKS) };
        if let BlockPalette::Homogeneous(state) = palette {
            states[0] = state.as_u16();
            return Ok(0);
        }
        for (index, state) in states.iter_mut().enumerate() {
            *state = palette
                .get(index & 15, index >> 8, index >> 4 & 15)
                .as_u16();
        }
        Ok(1)
    })
}

/// Writes the biome of every block of a section in the same order. Returns 0 if all of them are
/// the first one, which is the only one written then.
extern "C" fn read_section_biomes(
    high: i64,
    low: i64,
    x: c_int,
    section: c_int,
    z: c_int,
    biomes: *mut u8,
) -> c_int {
    serve_number("NativeFastPathFfi.readSectionBiomes", || {
        let chunk = Vector2::new(x, z);
        // Nothing may unload the chunk before it is read.
        let found = claim_world(uuid(high, low), Access::Read)?;
        let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
        let world = claim_chunk(uuid(high, low), chunk, Access::Read)?;
        let level = &world.level;
        let palette = level
            .read_chunk_sync(&chunk, |chunk| {
                let section = usize::try_from(section)
                    .ok()
                    .filter(|section| *section < chunk.section.count)?;
                Some(
                    CachedChunkBiomeResolver::new(
                        chunk,
                        &level.loaded_chunks,
                        level.biome_zoom_seed(),
                    )
                    .fill_section(section),
                )
            })
            .flatten()
            .ok_or_else(outside)?;
        // SAFETY: Java passes room for a whole section.
        let biomes = unsafe { slice::from_raw_parts_mut(biomes, SECTION_BLOCKS) };
        if let SectionBiomePalette::Homogeneous(biome) = palette {
            biomes[0] = biome;
            return Ok(0);
        }
        for (index, biome) in biomes.iter_mut().enumerate() {
            *biome = palette.get(index & 15, index >> 8, index >> 4 & 15);
        }
        Ok(1)
    })
}

/// Writes the 2048 bytes of sky light (`sky` = 1) or block light of a section. Returns 0 if
/// every block has the same light, which is then in the first byte.
extern "C" fn read_section_light(
    high: i64,
    low: i64,
    x: c_int,
    section: c_int,
    z: c_int,
    sky: c_int,
    light: *mut u8,
) -> c_int {
    serve_number("NativeFastPathFfi.readSectionLight", || {
        let found = read_chunk(uuid(high, low), x, z, |chunk| {
            let all = chunk
                .light_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let layer = if sky == 0 {
                &all.block_light
            } else {
                &all.sky_light
            };
            layer.get(usize::try_from(section).ok()?).cloned()
        })?
        .ok_or_else(outside)?;
        // SAFETY: Java passes room for a whole section.
        let light = unsafe { slice::from_raw_parts_mut(light, LightContainer::ARRAY_SIZE) };
        Ok(match found {
            LightContainer::Empty(level) => {
                light[0] = level << 4 | level;
                0
            }
            LightContainer::Full(data) => {
                light.copy_from_slice(&data);
                1
            }
        })
    })
}

extern "C" fn get_biome_id(high: i64, low: i64, x: c_int, y: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.getBiomeId", || {
        let position = BlockPos::new(x, y, z);
        while_loaded(|| {
            Ok(
                claim_chunk(uuid(high, low), position.chunk_position(), Access::Read)?
                    .level
                    .try_get_biome(&position)
                    .map(|biome| biome.id.into()),
            )
        })
    })
}

/// Clients see it when the chunk is sent to them again.
extern "C" fn set_biome_id(
    high: i64,
    low: i64,
    x: c_int,
    y: c_int,
    z: c_int,
    biome: c_int,
) -> c_int {
    serve_number("NativeFastPathFfi.setBiomeId", || {
        let biome = u8::try_from(biome)
            .ok()
            .and_then(Biome::from_id)
            .ok_or_else(|| format!("there is no biome {biome}"))?;
        let position = BlockPos::new(x, y, z);
        while_loaded(|| {
            let world = claim_block(uuid(high, low), &position, Access::Write)?;
            if !world.is_in_build_limit(position) {
                return Ok(Some(0));
            }
            Ok(world.level.set_biome(&position, biome).map(|()| 1))
        })
    })
}

/// Returns the sky light in the upper four bits and the block light in the lower ones.
extern "C" fn get_light(high: i64, low: i64, x: c_int, y: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.getLight", || {
        let position = BlockPos::new(x, y, z);
        // Nothing may unload the chunk before it is read.
        let found = claim_world(uuid(high, low), Access::Read)?;
        let _kept = found.level.hold_unloads(UnloadHoldArea::Everything);
        let world = claim_chunk(uuid(high, low), position.chunk_position(), Access::Read)?;
        let block = world.get_block_light_level(&position).unwrap_or(0);
        Ok(c_int::from(
            world.get_sky_light_level(&position) << 4 | block,
        ))
    })
}

/// How many blocks above the bottom of the world the first free place of a column is. `kind`
/// is the number of Minecraft's `Heightmap.Types`.
extern "C" fn get_height(high: i64, low: i64, kind: c_int, x: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.getHeight", || {
        // The kinds with "WG" in their name look for the same blocks as those without.
        let (kind, only_solid) = match kind {
            0 | 1 => (ChunkHeightmapType::WorldSurface, false),
            2 | 3 => (ChunkHeightmapType::MotionBlocking, true),
            4 => (ChunkHeightmapType::MotionBlocking, false),
            5 => (ChunkHeightmapType::MotionBlockingNoLeaves, false),
            _ => return Err(format!("there is no heightmap {kind}").into()),
        };
        read_chunk(uuid(high, low), x >> 4, z >> 4, |chunk| {
            let bottom = chunk.section.min_y;
            let mut top = chunk
                .heightmap
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(kind, x, z, bottom);
            while only_solid && top >= bottom {
                let state = chunk
                    .section
                    .get_block_absolute_y((x & 15) as usize, top, (z & 15) as usize)
                    .map(BlockStateId::to_state);
                if state.is_some_and(|state| {
                    state
                        .id
                        .to_block()
                        .has_tag(&tag::Block::MINECRAFT_BLOCKS_MOTION_IN_HEIGHTMAP)
                }) {
                    break;
                }
                top -= 1;
            }
            top + 1 - bottom
        })
    })
}

/// What Minecraft's `Level` does around a block without changing it. `argument` belongs to
/// `kind`, both are explained in the Java half.
extern "C" fn update_block(
    high: i64,
    low: i64,
    x: c_int,
    y: c_int,
    z: c_int,
    kind: c_int,
    argument: c_int,
    more: c_int,
) -> c_int {
    serve_number("NativeFastPathFfi.updateBlock", || {
        let position = BlockPos::new(x, y, z);
        let world = claim_block(uuid(high, low), &position, Access::Write)?;
        if !world.is_in_build_limit(position) {
            return Ok(0);
        }
        let block = || {
            u16::try_from(argument)
                .ok()
                .and_then(BlockStateId::new)
                .map(Block::from_state_id)
                .ok_or_else(|| format!("there is no block state {argument}"))
        };
        let fluid = || {
            u16::try_from(argument)
                .ok()
                .and_then(Fluid::from_id)
                .ok_or_else(|| format!("there is no fluid {argument}"))
        };
        let direction = |number: c_int| {
            BlockDirection::all()
                .get(usize::try_from(number).ok()?)
                .copied()
        };
        match kind {
            0 => {
                if let Some(state) = world.get_block_state_id_if_loaded(&position) {
                    world.register_block_change(position, state);
                }
            }
            1 => world.update_neighbors_at(&position, block()?, direction(more)),
            2 => world.update_neighbor(&position, block()?),
            3 => world.update_neighbour_for_output_signal(&position, block()?),
            4 => {
                let direction = direction(argument)
                    .ok_or_else(|| format!("there is no direction {argument}"))?;
                world.replace_with_state_for_neighbor_update(
                    &position,
                    direction,
                    block_flags(more),
                );
            }
            5 | 6 => {
                let delay = more >> 3;
                let priority = TickPriority::by_value((more & 7) - 3);
                if kind == 5 {
                    world.schedule_block_tick(block()?, position, delay, priority);
                } else {
                    world.schedule_fluid_tick(fluid()?, position, delay, priority);
                }
            }
            7 => return Ok(world.is_block_tick_scheduled(&position, block()?).into()),
            8 => return Ok(world.is_fluid_tick_scheduled(&position, fluid()?).into()),
            _ => return Err(format!("there is no update {kind}").into()),
        }
        Ok(1)
    })
}

const fn not_connected() -> CallResult<c_int> {
    Err(CallError::NotConnected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minecrafts_flags_keep_their_meaning() {
        // UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE, how WorldEdit places blocks
        assert_eq!(
            block_flags(18),
            BlockFlags::NOTIFY_LISTENERS | BlockFlags::UPDATE_KNOWN_SHAPE
        );
        // UPDATE_ALL_IMMEDIATE. Only a client knows the 8.
        assert_eq!(block_flags(11), BlockFlags::NOTIFY_ALL);
    }
}
