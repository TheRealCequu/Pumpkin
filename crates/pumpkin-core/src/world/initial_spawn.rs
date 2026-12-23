use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::{
    chunk::ChunkHeightmapType, generation::generator::WorldGenerator, level::UnloadHoldArea,
};

use crate::world::{World, portal::end::EndPortal};

/// Chunks of a square with this side are searched, vanilla `MinecraftServer.setInitialSpawn`.
const SEARCHED_CHUNKS: i32 = 11;
/// Vanilla `ChunkGenerator.getSpawnHeight`.
pub const SPAWN_HEIGHT: i32 = 64;

impl World {
    /// Vanilla `MinecraftServer.setInitialSpawn`: the spawn point of a new world.
    pub(crate) async fn find_initial_spawn(&self) -> BlockPos {
        let generator = self.level.world_gen.load_full();
        let fixed = match generator.as_ref() {
            WorldGenerator::Custom(custom) => custom.find_spawn_position(),
            WorldGenerator::Hybrid(hybrid) => hybrid
                .base
                .as_ref()
                .and_then(|base| base.find_spawn_position()),
            _ => None,
        };
        if let Some(fixed) = fixed {
            return fixed;
        }

        // Nobody else keeps the chunks loaded while their columns are read.
        let _hold = self.level.hold_unloads(UnloadHoldArea::Everything);
        let origin = generator.find_spawn_position().chunk_position();
        for step in spiral() {
            let chunk = Vector2::new(origin.x + step.x, origin.y + step.y);
            if self
                .level
                .try_get_or_fetch_chunk(chunk, |_| ())
                .await
                .is_none()
            {
                break;
            }
            let columns = (0..16).flat_map(|x| (0..16).map(move |z| (x, z)));
            let found = columns
                .map(|(x, z)| ((chunk.x << 4) + x, (chunk.y << 4) + z))
                .find_map(|(x, z)| EndPortal::level_respawn_pos(self, x, z));
            if let Some(found) = found {
                return found;
            }
        }

        let (x, z) = ((origin.x << 4) + 8, (origin.y << 4) + 8);
        let height = match generator.as_ref() {
            WorldGenerator::Flat(flat) => {
                let layers = flat.layers.iter().map(|layer| layer.height).sum::<i32>();
                self.min_y + layers.min(self.dimension.height)
            }
            _ if SPAWN_HEIGHT < self.min_y => {
                self.get_heightmap_height(ChunkHeightmapType::WorldSurface, x, z) + 1
            }
            _ => SPAWN_HEIGHT,
        };
        BlockPos::new(x, height, z)
    }
}

/// The chunks around the origin from the inside to the outside.
fn spiral() -> impl Iterator<Item = Vector2<i32>> {
    let (mut x, mut z, mut dx, mut dz) = (0, 0, 0, -1);
    (0..SEARCHED_CHUNKS * SEARCHED_CHUNKS).map(move |_| {
        let current = Vector2::new(x, z);
        if x == z || (x < 0 && x == -z) || (x > 0 && x == 1 - z) {
            (dx, dz) = (-dz, dx);
        }
        x += dx;
        z += dz;
        current
    })
}
