use pumpkin_data::{BlockState, BlockStateId};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::HeightMap;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_world::chunk::ChunkHeightmapType;
use pumpkin_world::generation::structure::template::BlockPlacer;
use pumpkin_world::level::Level;

use crate::block::entities::is_block_entity_of;
use crate::world::World;

impl World {
    pub fn clear_synced_block_events_in_box(&self, min: &BlockPos, max: &BlockPos) {
        self.regions.for_each_mailbox(|mail| {
            mail.block_events.retain(|event| {
                let pos = event.pos;
                pos.0.x < min.0.x
                    || pos.0.x >= max.0.x
                    || pos.0.y < min.0.y
                    || pos.0.y >= max.0.y
                    || pos.0.z < min.0.z
                    || pos.0.z >= max.0.z
            });
        });
    }
}

pub struct WorldBlockPlacer<'a> {
    world: &'a World,
    pub block_entity_nbts: Vec<NbtCompound>,
    pub structure_entity_nbts: Vec<(NbtCompound, bool)>,
    pub changed_positions: Vec<(BlockPos, BlockStateId)>,
}

impl<'a> WorldBlockPlacer<'a> {
    #[must_use]
    pub const fn new(world: &'a World) -> Self {
        Self {
            world,
            block_entity_nbts: Vec::new(),
            structure_entity_nbts: Vec::new(),
            changed_positions: Vec::new(),
        }
    }

    #[allow(clippy::unused_async)]
    pub fn finalize(&self) {
        for nbt in &self.block_entity_nbts {
            if let Some(block_entity) = crate::block::entities::block_entity_from_nbt(nbt) {
                // A later part of the structure can have replaced the block.
                let block = self.world.get_block(&block_entity.get_position());
                if is_block_entity_of(block_entity.as_ref(), block) {
                    self.world.add_block_entity(block_entity);
                }
            }
        }
        if let Some(world) = self.world.weak_self().and_then(|weak| weak.upgrade()) {
            for (nbt, finalize) in &self.structure_entity_nbts {
                world.spawn_structure_entity(nbt.clone(), None, *finalize);
            }
        }
    }
}

impl BlockPlacer for WorldBlockPlacer<'_> {
    fn get_block_state(&self, pos: &Vector3<i32>) -> BlockStateId {
        self.world
            .get_block_state_id(&BlockPos::new(pos.x, pos.y, pos.z))
    }

    fn set_block_state(&mut self, pos: &Vector3<i32>, state: &BlockState) {
        let block_pos = BlockPos::new(pos.x, pos.y, pos.z);
        let replaced = Level::set_block_state(&self.world.level, &block_pos, state.id).to_block();
        if replaced.has_block_entity() && replaced != state.id.to_block() {
            self.world.remove_block_entity(&block_pos);
        }
        self.changed_positions.push((block_pos, state.id));
    }

    fn add_block_entity(&mut self, nbt: NbtCompound) {
        self.block_entity_nbts.push(nbt);
    }

    fn add_template_entity(&mut self, nbt: NbtCompound, finalize: bool) {
        self.structure_entity_nbts.push((nbt, finalize));
    }

    fn get_height(&self, heightmap: HeightMap, x: i32, z: i32) -> Option<i32> {
        // Like `GravityProcessor` on a `ServerLevel`, the worldgen heightmaps read their live
        // counterparts. Loaded chunks keep no ocean floor heightmap.
        let heightmap = match heightmap {
            HeightMap::WorldSurfaceWg | HeightMap::WorldSurface => ChunkHeightmapType::WorldSurface,
            HeightMap::MotionBlocking => ChunkHeightmapType::MotionBlocking,
            HeightMap::MotionBlockingNoLeaves => ChunkHeightmapType::MotionBlockingNoLeaves,
            HeightMap::OceanFloorWg | HeightMap::OceanFloor => return None,
        };
        Some(self.world.get_heightmap_height(heightmap, x, z) + 1)
    }
}

#[cfg(test)]
mod tests {
    use pumpkin_data::{Block, dimension::Dimension};
    use pumpkin_world::{chunk::ChunkData, world::BlockFlags};

    use super::*;
    use crate::entity::ai::test_support;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_structure_leaves_no_block_entity_of_the_old_blocks()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let pos = BlockPos::new(8, 64, 8);
        world
            .level
            .loaded_chunks
            .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
        let detector = Block::DAYLIGHT_DETECTOR.default_state.id;
        world.set_block_state(&pos, detector, BlockFlags::empty());
        assert!(world.get_block_entity(&pos).is_some());
        WorldBlockPlacer::new(&world).set_block_state(&pos.0, Block::STONE.default_state);
        assert!(world.get_block_entity(&pos).is_none());
        server.stop();
        Ok(())
    }
}
