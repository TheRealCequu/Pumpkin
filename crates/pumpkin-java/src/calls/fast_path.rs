//! Calls that plugins make thousands of times in a tick. They take and return numbers instead of
//! messages. `NativeFastPathFfi.java` is the other half.
//!
//! A negative answer stands for an error, whose text is in the log.

use std::ffi::c_int;

use bytes::Bytes;
use pumpkin_core::net::ClientPlatform;
use pumpkin_data::{Block, BlockStateId};
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::world::BlockFlags;
use uuid::Uuid;

use crate::host::{
    access::{Access, claim_block, claim_entity, claim_player},
    ffi::{CallError, CallResult, guarded},
};

/// In the order in which `NativeFastPathFfi.init` reads them.
pub fn addresses() -> [i64; 9] {
    [
        get_block_state_id as *const () as i64,
        set_block_state_id as *const () as i64,
        teleport_entity as *const () as i64,
        set_entity_velocity as *const () as i64,
        set_packet_interception as *const () as i64,
        sync_entity_state as *const () as i64,
        send_raw_packet as *const () as i64,
        load_chunk as *const () as i64,
        is_chunk_generated as *const () as i64,
    ]
}

fn answer(name: &'static str, call: impl FnOnce() -> CallResult<c_int>) -> c_int {
    guarded(name, call).unwrap_or(-1)
}

const fn uuid(high: i64, low: i64) -> Uuid {
    Uuid::from_u64_pair(high.cast_unsigned(), low.cast_unsigned())
}

/// Block states have the same numbers as in Minecraft, so Java can use them as they are.
extern "C" fn get_block_state_id(high: i64, low: i64, x: c_int, y: c_int, z: c_int) -> c_int {
    answer("NativeFastPathFfi.getBlockStateId", || {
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
    answer("NativeFastPathFfi.setBlockStateId", || {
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
    answer("NativeFastPathFfi.teleportEntity", not_connected)
}

extern "C" fn set_entity_velocity(_high: i64, _low: i64, _x: f64, _y: f64, _z: f64) -> c_int {
    answer("NativeFastPathFfi.setEntityVelocity", not_connected)
}

extern "C" fn set_packet_interception(_enabled: c_int) -> c_int {
    answer("NativeFastPathFfi.setPacketInterception", not_connected)
}

/// `state` has room for x, y, z, the velocity, yaw and pitch.
///
/// # Safety
///
/// Java passes memory of this size.
unsafe extern "C" fn sync_entity_state(high: i64, low: i64, state: *mut f64) -> c_int {
    answer("NativeFastPathFfi.syncNmsEntityState", || {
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
    answer("NativeFastPathFfi.sendRawPacket", || {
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

extern "C" fn load_chunk(_high: i64, _low: i64, _x: c_int, _z: c_int, _generate: c_int) -> c_int {
    answer("NativeFastPathFfi.loadChunk", not_connected)
}

extern "C" fn is_chunk_generated(_high: i64, _low: i64, _x: c_int, _z: c_int) -> c_int {
    answer("NativeFastPathFfi.isChunkGenerated", not_connected)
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
