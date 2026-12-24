use std::sync::Arc;

use pumpkin_data::{
    Block, BlockDirection, BlockState, BlockStateId, block_properties::RedstoneWireLikeProperties,
};
use pumpkin_util::math::position::BlockPos;

use crate::{plugin::block::block_redstone::BlockRedstoneEvent, world::World};

pub mod bell;
pub mod buttons;
pub mod comparator;
pub mod copper_bulb;
pub mod crafter;
pub mod daylight_detector;
pub mod dropper;
pub mod lever;
pub mod lightning_rod;
pub mod observer;
pub mod pressure_plate;
pub mod rails;
pub mod redstone_block;
pub mod redstone_lamp;
pub mod redstone_ore;
pub mod redstone_torch;
pub mod redstone_wire;
pub mod repeater;
pub mod sculk_sensor;
pub mod target_block;
pub mod tripwire;
pub mod tripwire_hook;

// abstract
pub mod abstract_redstone_gate;
pub mod dispenser;

/// Strongest redstone signal (`Redstone.SIGNAL_MAX`).
pub const SIGNAL_MAX: u8 = 15;

pub fn is_emitting_redstone_power(
    block: &Block,
    state: &BlockState,
    world: &World,
    pos: &BlockPos,
    facing: BlockDirection,
) -> bool {
    get_redstone_power(block, state, world, pos, facing) > 0
}

pub fn get_redstone_power(
    block: &Block,
    state: &BlockState,
    world: &World,
    pos: &BlockPos,
    facing: BlockDirection,
) -> u8 {
    if state.is_solid_block() {
        return std::cmp::max(
            get_max_strong_power(world, pos, true),
            get_weak_power(block, state, world, pos, facing, true),
        );
    }
    get_weak_power(block, state, world, pos, facing, true)
}

pub fn get_redstone_power_no_dust(
    block: &Block,
    state: &BlockState,
    world: &World,
    pos: BlockPos,
    facing: BlockDirection,
) -> u8 {
    if state.is_solid_block() {
        return std::cmp::max(
            get_max_strong_power(world, &pos, false),
            get_weak_power(block, state, world, &pos, facing, false),
        );
    }
    get_weak_power(block, state, world, &pos, facing, false)
}

pub fn get_max_strong_power(world: &World, pos: &BlockPos, dust_power: bool) -> u8 {
    let mut max_power = 0;
    for side in BlockDirection::all() {
        let (block, state) = world.get_block_and_state(&pos.offset(side.to_offset()));
        max_power = max_power.max(get_strong_power(
            block,
            state,
            world,
            &pos.offset(side.to_offset()),
            side,
            dust_power,
        ));
    }
    max_power
}

pub fn get_max_weak_power(world: &World, pos: &BlockPos, dust_power: bool) -> u8 {
    let mut max_power = 0;
    for side in BlockDirection::all() {
        let (block, state) = world.get_block_and_state(&pos.offset(side.to_offset()));
        max_power = max_power.max(get_weak_power(
            block,
            state,
            world,
            &pos.offset(side.to_offset()),
            side,
            dust_power,
        ));
    }
    max_power
}

fn get_weak_power(
    block: &Block,
    state: &BlockState,
    world: &World,
    pos: &BlockPos,
    side: BlockDirection,
    dust_power: bool,
) -> u8 {
    if !dust_power && block == &Block::REDSTONE_WIRE {
        return 0;
    }
    world
        .block_registry
        .get_weak_redstone_power(block, world, pos, state, side)
}

fn get_strong_power(
    block: &Block,
    state: &BlockState,
    world: &World,
    pos: &BlockPos,
    side: BlockDirection,
    dust_power: bool,
) -> u8 {
    if !dust_power && block == &Block::REDSTONE_WIRE {
        return 0;
    }
    world
        .block_registry
        .get_strong_redstone_power(block, world, pos, state, side)
}

pub fn block_receives_redstone_power(world: &World, pos: &BlockPos) -> bool {
    for facing in BlockDirection::all() {
        let neighbor_pos = pos.offset(facing.to_offset());
        let (block, state) = world.get_block_and_state(&neighbor_pos);
        if is_emitting_redstone_power(block, state, world, &neighbor_pos, facing) {
            return true;
        }
    }
    false
}

#[must_use]
pub fn is_diode(block: &Block) -> bool {
    block == &Block::REPEATER || block == &Block::COMPARATOR
}

pub fn diode_get_input_strength(world: &World, pos: &BlockPos, facing: BlockDirection) -> u8 {
    let input_pos = pos.offset(facing.to_offset());
    let (input_block, input_state) = world.get_block_and_state(&input_pos);
    let power: u8 = get_redstone_power(input_block, input_state, world, &input_pos, facing);
    if power >= 15 {
        return power;
    }
    power.max(if input_block == &Block::REDSTONE_WIRE {
        RedstoneWireLikeProperties::from_state_id(input_state.id).power
    } else {
        0
    })
}

/// Asks the plugins about a new redstone current and returns the one that counts, which is the old
/// one if they refuse or put another block there.
pub(crate) fn redstone_change(
    world: &Arc<World>,
    pos: &BlockPos,
    state_id: BlockStateId,
    old: u8,
    new: u8,
) -> u8 {
    let Some(server) = world
        .server
        .upgrade()
        .filter(|server| server.plugin_manager.has_handlers::<BlockRedstoneEvent>())
    else {
        return new;
    };
    let event = server.plugin_manager.fire_blocking(
        &server,
        BlockRedstoneEvent::new(world.clone(), state_id, *pos, old.into(), new.into()),
    );
    if event.cancelled || world.get_block_state_id(pos) != state_id {
        old
    } else {
        event.new_current.clamp(0, SIGNAL_MAX.into()) as u8
    }
}

/// Tells the plugins how a trapped chest's current follows its viewers. They can't change it.
pub(crate) fn tell_viewer_current(world: &Arc<World>, pos: &BlockPos, old: u16, new: u16) {
    let [old, new] = [old, new].map(|viewers| viewers.min(SIGNAL_MAX.into()) as u8);
    if old != new {
        redstone_change(world, pos, world.get_block_state_id(pos), old, new);
    }
}

/// Whether the plugins let the redstone current of a block switch to on or off.
pub(crate) fn may_switch(
    world: &Arc<World>,
    pos: &BlockPos,
    state_id: BlockStateId,
    on: bool,
) -> bool {
    let (old, new) = if on { (0, SIGNAL_MAX) } else { (SIGNAL_MAX, 0) };
    redstone_change(world, pos, state_id, old, new) == new
}
