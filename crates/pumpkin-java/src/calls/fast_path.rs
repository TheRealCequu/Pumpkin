//! Calls that plugins make thousands of times in a tick. They take and return numbers instead of
//! messages. `NativeFastPathFfi.java` is the other half.
//!
//! A negative answer stands for an error. Java asks for its text then.

use std::ffi::c_int;

use pumpkin_data::{Block, BlockStateId};
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::world::BlockFlags;
use uuid::Uuid;

use crate::host::{
    access::{Access, claim_block},
    ffi::{CallError, CallResult, error_length, error_text, serve_number},
};

/// The calls by the name under which `NativeFastPathFfi.init` binds them.
pub fn functions() -> [(&'static str, *const ()); 11] {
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
    ]
}

const fn uuid(high: i64, low: i64) -> Uuid {
    Uuid::from_u64_pair(high.cast_unsigned(), low.cast_unsigned())
}

/// Block states have the same numbers as in Minecraft, so Java can use them as they are.
extern "C" fn get_block_state_id(high: i64, low: i64, x: c_int, y: c_int, z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.getBlockStateId", || {
        let position = BlockPos::new(x, y, z);
        let world = claim_block(uuid(high, low), &position, Access::Read)?;
        if !world.is_in_build_limit(position) {
            return Ok(Block::VOID_AIR.default_state.id.as_u16().into());
        }
        world
            .get_block_state_id_if_loaded(&position)
            .map(|state| state.as_u16().into())
            .ok_or_else(|| format!("the chunk of {position} was unloaded again").into())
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
        let world = claim_block(uuid(high, low), &position, Access::Write)?;
        if !world.is_in_build_limit(position) {
            return Ok(0);
        }
        let before = world.set_block_state(&position, state, block_flags(flags));
        Ok((before != state).into())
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
extern "C" fn sync_entity_state(_high: i64, _low: i64, _state: *mut f64) -> c_int {
    serve_number("NativeFastPathFfi.syncEntityState", not_connected)
}

extern "C" fn send_raw_packet(_high: i64, _low: i64, _packet: *const u8, _length: c_int) -> c_int {
    serve_number("NativeFastPathFfi.sendRawPacket", not_connected)
}

extern "C" fn load_chunk(_high: i64, _low: i64, _x: c_int, _z: c_int, _generate: c_int) -> c_int {
    serve_number("NativeFastPathFfi.loadChunk", not_connected)
}

extern "C" fn is_chunk_generated(_high: i64, _low: i64, _x: c_int, _z: c_int) -> c_int {
    serve_number("NativeFastPathFfi.isChunkGenerated", not_connected)
}

fn not_connected() -> CallResult<c_int> {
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
