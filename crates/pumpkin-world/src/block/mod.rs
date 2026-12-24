use std::collections::HashMap;

use pumpkin_data::{Block, BlockState, BlockStateId, Property};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BlockStateCodec {
    /// Block name
    #[serde(
        deserialize_with = "parse_block_name",
        serialize_with = "block_to_string"
    )]
    pub name: &'static Block,
    /// Key-value pairs of properties
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<HashMap<String, String>>,
}

fn parse_block_name<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<&'static Block, D::Error> {
    let s = String::deserialize(deserializer)?;
    let block =
        Block::from_name(s.as_str()).ok_or(serde::de::Error::custom("Invalid block name"))?;
    Ok(block)
}

fn block_to_string<S: Serializer>(block: &'static Block, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(block.name)
}

impl BlockStateCodec {
    #[must_use]
    pub fn get_state(&self) -> &'static BlockState {
        let state_id = self.get_state_id();
        BlockState::from_id(state_id)
    }

    #[must_use]
    pub const fn get_block(&self) -> &'static Block {
        self.name
    }

    /// Prefer this over `get_state` when the only the state ID is needed
    #[must_use]
    pub fn get_state_id(&self) -> BlockStateId {
        let block = self.name;

        let Some(properties_map) = &self.properties else {
            return block.default_state.id;
        };

        let props_iter = properties_map
            .iter()
            .filter_map(|(k, v)| Property::from_str_pair(k, v))
            .collect::<Vec<Property>>();

        let block_properties = block.from_properties(&props_iter);
        block_properties.to_state_id(block)
    }

    /// The name alone for the default state of a block, else `id` and `properties`.
    #[must_use]
    pub fn state_to_nbt(state_id: BlockStateId) -> NbtTag {
        let block = Block::from_state_id(state_id);
        let name = NbtTag::String(format!("minecraft:{}", block.name).into());
        if block.default_state.id == state_id {
            return name;
        }
        let mut nbt = NbtCompound::new();
        nbt.put("id", name);
        if let Some(properties) = block.properties(state_id) {
            let mut properties_nbt = NbtCompound::new();
            for property in properties.to_props() {
                properties_nbt.put_string(property.key_str(), property.value_str().to_string());
            }
            nbt.put_compound("properties", properties_nbt);
        }
        NbtTag::Compound(nbt)
    }

    /// Reads a state written by [`Self::state_to_nbt`], or as `Name` and `Properties` like
    /// versions before 26.3 wrote it. Unknown blocks give `None`.
    #[must_use]
    pub fn state_from_nbt(nbt: &NbtTag) -> Option<BlockStateId> {
        if let Some(name) = nbt.extract_string() {
            return Some(Block::from_name(name)?.default_state.id);
        }
        let nbt = nbt.extract_compound()?;
        let name = nbt.get_string("id").or_else(|| nbt.get_string("Name"))?;
        let block = Block::from_name(name)?;
        let Some(properties) = nbt
            .get_compound("properties")
            .or_else(|| nbt.get_compound("Properties"))
        else {
            return Some(block.default_state.id);
        };
        let properties = properties
            .child_tags
            .iter()
            .filter_map(|(key, value)| Property::from_str_pair(key, value.extract_string()?))
            .collect::<Vec<Property>>();
        Some(block.from_properties(&properties).to_state_id(block))
    }
}

#[cfg(test)]
mod test {
    use pumpkin_data::BlockStateId;

    use crate::chunk::palette::BLOCK_NETWORK_MAX_BITS;

    #[test]
    fn block_state_nbt_matches_vanilla_layout() {
        use super::BlockStateCodec;
        use pumpkin_data::{Block, Property};
        use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};

        let grass = Block::GRASS_BLOCK.default_state.id;
        let snowy = Block::GRASS_BLOCK
            .from_properties(&[Property::from_str_pair("snowy", "true").unwrap()])
            .to_state_id(&Block::GRASS_BLOCK);
        let state = |id: &str, properties: &str| {
            let mut snowy = NbtCompound::new();
            snowy.put_string("snowy", "true".to_string());
            let mut nbt = NbtCompound::new();
            nbt.put_string(id, "minecraft:grass_block".to_string());
            nbt.put_compound(properties, snowy);
            NbtTag::Compound(nbt)
        };

        let name = NbtTag::String("minecraft:grass_block".into());
        assert_eq!(BlockStateCodec::state_to_nbt(grass), name);
        assert_eq!(BlockStateCodec::state_from_nbt(&name), Some(grass));

        let written = state("id", "properties");
        assert_eq!(BlockStateCodec::state_to_nbt(snowy), written);
        assert_eq!(BlockStateCodec::state_from_nbt(&written), Some(snowy));
        let before = state("Name", "Properties");
        assert_eq!(BlockStateCodec::state_from_nbt(&before), Some(snowy));
    }

    #[test]
    fn proper_network_bits_per_entry() {
        let addressable = 1u32 << BLOCK_NETWORK_MAX_BITS;
        assert!(
            u32::from(BlockStateId::COUNT) <= addressable,
            "We need to update our constants! {} states do not fit in {BLOCK_NETWORK_MAX_BITS} bits",
            BlockStateId::COUNT
        );
    }
}
