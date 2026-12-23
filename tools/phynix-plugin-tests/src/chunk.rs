//! The blocks of a chunk as the client got them.

use std::collections::HashMap;

use bytes::Bytes;
use pumpkin_protocol::ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError};

const SECTION_BLOCKS: usize = 16 * 16 * 16;
/// The network has a biome for each block since 26.4.
const SECTION_BIOMES: usize = SECTION_BLOCKS;

/// The sections of a chunk packet, decoded when somebody asks, and what changed since then.
pub struct Chunk {
    sections: Bytes,
    changed: HashMap<[i32; 3], u16>,
}

impl Chunk {
    /// Reads `ClientboundLevelChunkPacketData` up to the sections.
    pub fn read(payload: &Bytes) -> Result<([i32; 2], Self), ReadingError> {
        let mut read = &payload[..];
        let position = [read.get_i32_be()?, read.get_i32_be()?];
        for _ in 0..read.get_var_int()?.0 {
            let _heightmap = read.get_var_int()?;
            let longs = read.get_var_int()?.0 as usize;
            read.read_slice_borrowed(longs * size_of::<i64>())?;
        }
        let length = read.get_var_int()?.0 as usize;
        let sections = payload.slice_ref(read.read_slice_borrowed(length)?);
        Ok((
            position,
            Self {
                sections,
                changed: HashMap::new(),
            },
        ))
    }

    pub fn set(&mut self, position: [i32; 3], state: u16) {
        self.changed.insert(position, state);
    }

    /// The block state at a world position, `None` above and below the world.
    pub fn get(&self, min_y: i32, position: [i32; 3]) -> Result<Option<u16>, ReadingError> {
        if let Some(state) = self.changed.get(&position) {
            return Ok(Some(*state));
        }
        let [x, y, z] = position;
        let mut section = (y - min_y).div_euclid(16);
        let index = ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize;
        let mut read = &self.sections[..];
        while section >= 0 && !read.is_empty() {
            let _blocks = read.get_i16_be()?;
            let _fluids = read.get_i16_be()?;
            let state = read_container(&mut read, SECTION_BLOCKS, 8, 4, index)?;
            if section == 0 {
                return Ok(Some(state));
            }
            read_container(&mut read, SECTION_BIOMES, 3, 1, 0)?;
            section -= 1;
        }
        Ok(None)
    }
}

/// Reads a whole `PalettedContainer` and returns the entry at `index`. Up to `max_palette_bits`
/// there is a palette, and its entries have at least `min_bits`.
fn read_container(
    read: &mut &[u8],
    size: usize,
    max_palette_bits: u8,
    min_bits: u8,
    index: usize,
) -> Result<u16, ReadingError> {
    let bits = read.get_u8()?;
    if bits == 0 {
        return Ok(read.get_var_int()?.0 as u16);
    }
    if bits > 64 {
        return Err(ReadingError::Message(format!("{bits} bits for a block")));
    }
    let mut palette = None;
    let mut bits = bits;
    if bits <= max_palette_bits {
        bits = bits.max(min_bits);
        let length = read.get_var_int()?.0;
        let mut entries = Vec::new();
        for _ in 0..length {
            entries.push(read.get_var_int()?.0 as u16);
        }
        palette = Some(entries);
    }
    let per_long = 64 / usize::from(bits);
    let longs = read.read_slice_borrowed(size.div_ceil(per_long) * size_of::<i64>())?;
    let long = (&mut &longs[index / per_long * size_of::<i64>()..]).get_u64_be()?;
    let value = (long >> (index % per_long * usize::from(bits))) as usize & ((1 << bits) - 1);
    palette.map_or(Ok(value as u16), |entries| {
        entries
            .get(value)
            .copied()
            .ok_or_else(|| ReadingError::Message(format!("No palette entry {value}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One section with a palette, one with raw states, one of a single block.
    #[test]
    fn blocks_of_every_kind_of_section() -> Result<(), ReadingError> {
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 2]; // position (1, 2)
        data.extend([1, 4, 1]); // one heightmap of one long
        data.extend([0; 8]);
        let mut sections = Vec::new();
        // 4 bits: the palette is [0, 300, 7], the block at x=2, y=0, z=0 has entry 1.
        sections.extend([0, 1, 0, 0, 4, 3, 0, 0xAC, 0x02, 7]);
        sections.extend([0, 0, 0, 0, 0, 0, 1, 0]);
        sections.extend(vec![0; 255 * 8]);
        // Biomes with a palette of two: 1 bit.
        sections.extend([1, 2, 5, 6]);
        sections.extend(vec![0; 64 * 8]);
        // 15 bits without a palette, four in a long: the block at x=1, y=1, z=0 is 0x1234.
        sections.extend([0, 1, 0, 0, 15]);
        sections.extend(vec![0; 64 * 8]);
        sections.extend((0x1234_u64 << 15).to_be_bytes());
        sections.extend(vec![0; (1024 - 65) * 8]);
        sections.extend([0, 1]);
        // Only block 9.
        sections.extend([0, 1, 0, 0, 0, 9, 0, 1]);
        data.extend([0x80 | (sections.len() & 0x7F) as u8]);
        data.extend([0x80 | (sections.len() >> 7 & 0x7F) as u8]);
        data.extend([(sections.len() >> 14) as u8]);
        data.extend(sections);
        data.extend([0, 0]);

        let (position, mut chunk) = Chunk::read(&data.into())?;
        assert_eq!(position, [1, 2]);
        assert_eq!(chunk.get(-64, [18, -64, 32])?, Some(300));
        assert_eq!(chunk.get(-64, [19, -64, 32])?, Some(0));
        assert_eq!(chunk.get(-64, [17, -47, 32])?, Some(0x1234));
        assert_eq!(chunk.get(-64, [18, -20, 35])?, Some(9));
        assert_eq!(chunk.get(-64, [18, 0, 35])?, None);
        chunk.set([18, -64, 32], 4);
        assert_eq!(chunk.get(-64, [18, -64, 32])?, Some(4));
        Ok(())
    }
}
