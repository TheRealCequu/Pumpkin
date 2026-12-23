use std::sync::Arc;

use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::position::BlockPos;

use crate::block::blocks::redstone::daylight_detector::DaylightDetectorBlock;
use crate::world::World;

use super::BlockEntity;

pub struct DaylightDetectorBlockEntity {
    pub position: BlockPos,
}

impl BlockEntity for DaylightDetectorBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn from_nbt(_nbt: &NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        Self { position }
    }

    fn write_nbt(&self, _nbt: &mut NbtCompound) {}

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        if world.world_age_passed(20) && world.dimension.has_skylight {
            DaylightDetectorBlock::update_signal_strength(world, &self.position);
        }
    }
}

impl DaylightDetectorBlockEntity {
    pub const ID: &'static str = "minecraft:daylight_detector";

    #[must_use]
    pub const fn new(position: BlockPos) -> Self {
        Self { position }
    }

    pub fn update_power(world: &Arc<World>, block_pos: &BlockPos) {
        DaylightDetectorBlock::update_signal_strength(world, block_pos);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use pumpkin_data::{Block, dimension::Dimension};
    use pumpkin_util::math::position::BlockPos;
    use pumpkin_world::{chunk::ChunkData, world::BlockFlags};

    use super::DaylightDetectorBlockEntity;
    use crate::entity::ai::test_support;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_detector_whose_block_is_gone_does_not_tick() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let pos = BlockPos::new(8, 64, 8);
        world
            .level
            .loaded_chunks
            .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
        *world.active_chunks.write().map_err(|_| "active chunks")? =
            Arc::new(std::iter::once(pos.chunk_position()).collect());
        world.set_block_state(&pos, Block::TUFF_WALL.default_state.id, BlockFlags::empty());
        world.add_block_entity(Arc::new(DaylightDetectorBlockEntity::new(pos)));
        tokio::task::block_in_place(|| {
            for _ in 0..21 {
                server.tick();
            }
        });
        assert_eq!(world.get_block(&pos), &Block::TUFF_WALL);
        server.stop();
        Ok(())
    }
}
