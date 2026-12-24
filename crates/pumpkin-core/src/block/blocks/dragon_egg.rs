use crate::block::blocks::falling::FallingBlock;
use crate::block::registry::BlockActionResult;
use crate::block::{
    AttackArgs, BlockBehaviour, GetStateForNeighborUpdateArgs, NormalUseArgs, OnScheduledTickArgs,
    PathComputationType, PlacedArgs,
};
use crate::plugin::api::events::block::block_from_to::BlockFromToEvent;
use crate::world::World;
use pumpkin_data::world::WorldEvent;
use pumpkin_data::{BlockState, BlockStateId};
use pumpkin_macros::pumpkin_block;
use pumpkin_util::math::position::BlockPos;
use rand::{RngExt, rng};
use std::sync::Arc;

#[pumpkin_block("minecraft:dragon_egg")]
pub struct DragonEggBlock;

impl DragonEggBlock {
    // DragonEggBlock.getDelayAfterPlace
    const DELAY_AFTER_PLACE: u8 = 5;
    const TELEPORT_RADIUS_XZ: i32 = 16;
    const TELEPORT_RADIUS_Y: i32 = 8;

    fn teleport(world: &Arc<World>, pos: &BlockPos) {
        for _ in 0..1000 {
            let test_pos = pos.add(
                rng().random_range(0..Self::TELEPORT_RADIUS_XZ)
                    - rng().random_range(0..Self::TELEPORT_RADIUS_XZ),
                rng().random_range(0..Self::TELEPORT_RADIUS_Y)
                    - rng().random_range(0..Self::TELEPORT_RADIUS_Y),
                rng().random_range(0..Self::TELEPORT_RADIUS_XZ)
                    - rng().random_range(0..Self::TELEPORT_RADIUS_XZ),
            );

            let state = world.get_block_state(&test_pos);

            if state.is_air() && world.is_in_build_limit(test_pos) {
                let current_state = world.get_block_state(pos);
                let event = world.plugin_event(|| {
                    BlockFromToEvent::new(
                        world.clone(),
                        *pos,
                        test_pos,
                        current_state.id.to_block(),
                    )
                });
                if event.as_ref().is_some_and(|event| event.cancelled)
                    || world.get_block_state_id(pos) != current_state.id
                {
                    return;
                }
                let test_pos = event.map_or(test_pos, |event| event.to_pos);
                let packed_diff = pos.pack_difference_in_position(
                    &test_pos,
                    Self::TELEPORT_RADIUS_XZ,
                    Self::TELEPORT_RADIUS_Y,
                    Self::TELEPORT_RADIUS_XZ,
                );
                world.sync_world_event(WorldEvent::ParticlesDragonEggTeleport, *pos, packed_diff);
                world.set_block_state(
                    &test_pos,
                    current_state.id,
                    pumpkin_world::world::BlockFlags::NOTIFY_ALL,
                );
                world.set_block_state(
                    pos,
                    pumpkin_data::Block::AIR.default_state.id,
                    pumpkin_world::world::BlockFlags::NOTIFY_ALL,
                );
                return;
            }
        }
    }
}

impl BlockBehaviour for DragonEggBlock {
    fn placed(&self, args: PlacedArgs<'_>) {
        FallingBlock::placed_with_delay(&args, Self::DELAY_AFTER_PLACE);
    }

    fn get_state_for_neighbor_update(
        &self,
        args: GetStateForNeighborUpdateArgs<'_>,
    ) -> BlockStateId {
        FallingBlock::get_state_for_neighbor_update_with_delay(&args, Self::DELAY_AFTER_PLACE)
    }

    fn normal_use(&self, args: NormalUseArgs<'_>) -> BlockActionResult {
        Self::teleport(args.world, args.position);
        BlockActionResult::Success
    }

    fn attack(&self, args: AttackArgs<'_>) {
        Self::teleport(args.world, args.position);
    }

    fn on_scheduled_tick(&self, args: OnScheduledTickArgs<'_>) {
        FallingBlock::on_scheduled_tick(&FallingBlock, args);
    }

    fn is_pathfindable(&self, _state: &BlockState, _computation_type: PathComputationType) -> bool {
        false
    }
}
