use std::io::{Error, ErrorKind, Read};

use pumpkin_macros::packet;
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::position::BlockPos;

use crate::serial::PacketRead;

/// The texts of both sides of a sign fit into this many times over.
const MAX_DATA_SIZE: u64 = 64 * 1024;

/// Synchronizes block-actor updates from the client, such as edited sign text.
#[packet(56)]
pub struct SBlockActorData {
    /// World coordinates of the block entity being updated.
    pub block_position: BlockPos,
    /// Network NBT compound containing all properties and state of the block entity.
    pub actor_data_tags: NbtCompound,
}

impl PacketRead for SBlockActorData {
    fn read<R: Read>(reader: &mut R) -> Result<Self, Error> {
        let block_position = BlockPos::read(reader)?;
        let mut data = Vec::new();
        reader.take(MAX_DATA_SIZE + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_DATA_SIZE {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "block entity data is too large",
            ));
        }
        Ok(Self {
            block_position,
            actor_data_tags: NbtCompound::read(&mut data.as_slice())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::{
        Packet,
        bedrock::client::CBlockActorData,
        serial::{PacketRead, PacketWrite},
    };

    #[test]
    fn block_actor_data_roundtrip() {
        assert_eq!(<SBlockActorData as Packet>::PACKET_ID, 56);

        let mut data = NbtCompound::new();
        data.put_string("id", "Sign".to_string());
        data.put_string("Text", "Hello\nWorld".to_string());

        let mut encoded = Vec::new();
        CBlockActorData {
            block_position: BlockPos::new(10, 64, -20),
            actor_data_tags: data,
        }
        .write(&mut encoded)
        .unwrap();

        let mut cursor = Cursor::new(&encoded);
        let parsed = SBlockActorData::read(&mut cursor).unwrap();

        assert_eq!(parsed.block_position, BlockPos::new(10, 64, -20));
        assert_eq!(parsed.actor_data_tags.get_string("id"), Some("Sign"));
        assert_eq!(
            parsed.actor_data_tags.get_string("Text"),
            Some("Hello\nWorld")
        );
    }

    #[test]
    fn large_block_actor_data_is_refused() {
        let mut data = NbtCompound::new();
        data.put_string("Text", "a".repeat(100_000));
        let mut encoded = Vec::new();
        CBlockActorData {
            block_position: BlockPos::ZERO,
            actor_data_tags: data,
        }
        .write(&mut encoded)
        .unwrap();
        assert!(SBlockActorData::read(&mut encoded.as_slice()).is_err());
    }
}
