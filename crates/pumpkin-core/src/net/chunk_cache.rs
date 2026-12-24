use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use dashmap::DashMap;
use pumpkin_protocol::java::packet_encoder::SharedFrame;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_world::biome::cached_chunk_resolver::CachedChunkBiomeResolver;
use pumpkin_world::chunk::palette::SectionBiomePalette;
use pumpkin_world::chunk::{ChunkData, Version};
use pumpkin_world::level::SyncChunk;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::java::JavaClient;
use super::java::chunk_data::CChunkData;

/// Most memory all kept chunk packets take together.
const MAX_BYTES: usize = 64 * 1024 * 1024;

type LoadedChunks = DashMap<Vector2<i32>, SyncChunk, FxBuildHasher>;

/// The packet of one chunk, and its frame once a client needed it.
#[derive(Clone)]
pub struct EncodedChunk {
    pub position: Vector2<i32>,
    pub payload: Bytes,
    pub frame: Arc<SharedFrame>,
}

/// What a chunk packet was made from.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    blocks: Version,
    heightmaps: Version,
    block_entities: Version,
    light: Version,
    biomes: BiomeSource,
    has_skylight: bool,
}

/// The biomes of the chunk and its neighbours, 0 for one that isn't loaded.
type BiomeSource = [Version; 9];

impl Source {
    /// Has to be read before the chunk. A change after that makes the packet count as outdated,
    /// even if it already contains the change.
    fn of(chunk: &ChunkData, loaded: &LoadedChunks, has_skylight: bool) -> Self {
        let biomes = std::array::from_fn(|index| {
            let (dx, dz) = (index as i32 % 3 - 1, index as i32 / 3 - 1);
            if (dx, dz) == (0, 0) {
                return chunk.section.biome_sections.version();
            }
            loaded
                .get(&Vector2::new(chunk.x + dx, chunk.z + dz))
                .map_or(0, |chunk| chunk.section.biome_sections.version())
        });
        Self {
            blocks: chunk.section.block_sections.version(),
            heightmaps: chunk.heightmap.version(),
            block_entities: chunk.pending_block_entities.version(),
            light: chunk.light_engine.version(),
            biomes,
            has_skylight,
        }
    }
}

struct Entry {
    source: Source,
    biomes: Arc<[SectionBiomePalette]>,
    packet: EncodedChunk,
    bytes: usize,
    /// Tells the place in `Entries::oldest` that belongs to this entry from older ones.
    number: u64,
}

/// Worlds are told apart by the address of their chunk map. That only spreads the entries: a
/// `Source` never fits a chunk of another world.
type Key = (usize, Vector2<i32>);

#[derive(Default)]
struct Entries {
    chunks: FxHashMap<Key, Entry>,
    oldest: VecDeque<(Key, u64)>,
    bytes: usize,
    next_number: u64,
}

impl Entries {
    fn is_kept(chunks: &FxHashMap<Key, Entry>, (key, number): &(Key, u64)) -> bool {
        chunks.get(key).is_some_and(|entry| entry.number == *number)
    }

    fn insert(&mut self, key: Key, mut entry: Entry, max_bytes: usize) {
        entry.number = self.next_number;
        self.next_number += 1;
        self.oldest.push_back((key, entry.number));
        self.bytes += entry.bytes;
        if let Some(replaced) = self.chunks.insert(key, entry) {
            self.bytes -= replaced.bytes;
        }
        if self.oldest.len() > 2 * self.chunks.len() {
            let chunks = &self.chunks;
            self.oldest.retain(|record| Self::is_kept(chunks, record));
        }
        while self.bytes > max_bytes {
            let Some(oldest) = self.oldest.pop_front() else {
                break;
            };
            if Self::is_kept(&self.chunks, &oldest)
                && let Some(removed) = self.chunks.remove(&oldest.0)
            {
                self.bytes -= removed.bytes;
            }
        }
    }
}

/// Chunk packets that are still current, for the next player who comes near.
#[derive(Default)]
pub struct ChunkCache(Mutex<Entries>);

impl ChunkCache {
    /// The packet of `chunk` as it is now.
    pub fn get_or_encode(
        &self,
        chunk: &ChunkData,
        loaded: &Arc<LoadedChunks>,
        biome_zoom_seed: i64,
        has_skylight: bool,
    ) -> Option<EncodedChunk> {
        let position = Vector2::new(chunk.x, chunk.z);
        let key = (Arc::as_ptr(loaded).addr(), position);
        let source = Source::of(chunk, loaded, has_skylight);
        let kept_biomes = {
            let entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = entries.chunks.get(&key);
            if let Some(entry) = entry
                && entry.source == source
            {
                return Some(entry.packet.clone());
            }
            entry
                .filter(|entry| entry.source.biomes == source.biomes)
                .map(|entry| entry.biomes.clone())
        };
        let biomes = kept_biomes.unwrap_or_else(|| {
            CachedChunkBiomeResolver::new(chunk, loaded, biome_zoom_seed)
                .fill_sections()
                .into()
        });
        let mut payload = Vec::with_capacity(32 * 1024);
        JavaClient::write_packet(&CChunkData::new(chunk, &biomes, has_skylight), &mut payload)
            .ok()?;
        payload.shrink_to_fit();
        let packet = EncodedChunk {
            position,
            payload: Bytes::from(payload),
            frame: Arc::default(),
        };
        // The frame comes later and takes at most about as much as the packet itself.
        let bytes = 2 * packet.payload.len()
            + biomes
                .iter()
                .map(SectionBiomePalette::heap_bytes)
                .sum::<usize>();
        let entry = Entry {
            source,
            biomes,
            packet: packet.clone(),
            bytes,
            number: 0,
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, entry, MAX_BYTES);
        Some(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_data::Block;
    use pumpkin_nbt::compound::NbtCompound;
    use pumpkin_util::math::position::BlockPos;
    use pumpkin_world::chunk::format::LightContainer;
    use std::sync::Barrier;

    fn land() -> (SyncChunk, SyncChunk, Arc<LoadedChunks>) {
        let loaded = Arc::new(LoadedChunks::default());
        let add = |x| {
            let chunk = ChunkData::empty_sync(x, 0);
            chunk.light_engine.lock().unwrap().block_light =
                (0..24).map(|_| LightContainer::Empty(0)).collect();
            loaded.insert(Vector2::new(x, 0), chunk.clone());
            chunk
        };
        (add(0), add(1), loaded)
    }

    fn encode(cache: &ChunkCache, chunk: &ChunkData, loaded: &Arc<LoadedChunks>) -> Bytes {
        cache.get_or_encode(chunk, loaded, 7, true).unwrap().payload
    }

    #[test]
    fn a_kept_chunk_packet_is_never_outdated() {
        let (chunk, neighbour, loaded) = land();
        let position = BlockPos::new(3, 70, 3);
        let sign = |text: &str| {
            let mut nbt = NbtCompound::new();
            nbt.put_string("id", "minecraft:sign".to_owned());
            nbt.put_string("text", text.to_owned());
            chunk
                .pending_block_entities
                .lock()
                .unwrap()
                .insert(position, nbt);
        };
        let set_biome = |chunk: &ChunkData| {
            chunk.section.biome_sections.write().unwrap()[5].set(0, 0, 0, 9);
        };
        let changes: [(&str, &dyn Fn()); 7] = [
            ("block", &|| {
                let stone = Block::STONE.default_state.id;
                chunk.section.set_block_absolute_y(1, 64, 1, stone);
            }),
            ("light", &|| {
                chunk.light_engine.lock().unwrap().block_light[4] = LightContainer::Empty(3);
            }),
            ("block entity", &|| sign("a")),
            ("text", &|| sign("b")),
            ("biome", &|| set_biome(&chunk)),
            ("biome next to it", &|| set_biome(&neighbour)),
            ("new neighbour", &|| {
                let chunk = ChunkData::empty_sync(0, 1);
                set_biome(&chunk);
                loaded.insert(Vector2::new(0, 1), chunk);
            }),
        ];

        let cache = ChunkCache::default();
        let mut last = encode(&cache, &chunk, &loaded);
        for (name, change) in changes {
            change();
            let now = encode(&cache, &chunk, &loaded);
            assert!(now != last, "{name} is not in the packet");
            assert!(
                now == encode(&ChunkCache::default(), &chunk, &loaded),
                "{name}"
            );
            assert_eq!(
                encode(&cache, &chunk, &loaded).as_ptr(),
                now.as_ptr(),
                "encoded twice after {name}"
            );
            last = now;
        }
    }

    #[test]
    fn a_change_during_the_encoding_is_not_missed() {
        let (chunk, _, loaded) = land();
        let cache = ChunkCache::default();
        let start = Barrier::new(2);
        for round in 0..400 {
            let block = [Block::STONE, Block::DIRT][round % 2].default_state.id;
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    for y in (-64..320).step_by(16) {
                        chunk.section.set_block_absolute_y(1, y, 1, block);
                    }
                });
                start.wait();
                encode(&cache, &chunk, &loaded);
            });
            assert!(
                encode(&cache, &chunk, &loaded) == encode(&ChunkCache::default(), &chunk, &loaded),
                "outdated in round {round}"
            );
        }
    }

    #[test]
    fn the_oldest_packets_make_room() {
        let (chunk, _, loaded) = land();
        let source = Source::of(&chunk, &loaded, true);
        let packet = ChunkCache::default()
            .get_or_encode(&chunk, &loaded, 7, true)
            .unwrap();
        let entry = || Entry {
            source,
            biomes: Arc::new([]),
            packet: packet.clone(),
            bytes: 10,
            number: 0,
        };
        let mut entries = Entries::default();
        // Chunk 0 is encoded again and again, so it is the newest at the end.
        for x in [0, 1, 2, 0, 3, 0] {
            entries.insert((0, Vector2::new(x, 0)), entry(), 25);
            assert_eq!(entries.bytes, 10 * entries.chunks.len());
        }
        let mut kept: Vec<_> = entries.chunks.keys().map(|(_, pos)| pos.x).collect();
        kept.sort_unstable();
        assert_eq!(kept, [0, 3]);

        // One that changes all the time must not push out the others.
        let mut entries = Entries::default();
        for x in (0..20).chain([0; 100]) {
            entries.insert((0, Vector2::new(x, 0)), entry(), 1000);
        }
        assert_eq!(entries.chunks.len(), 20);
        assert!(entries.oldest.len() <= 40);
    }
}
