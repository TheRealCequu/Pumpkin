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

    /// Vanilla `BlockState.CODEC`: the default state is only the name of its block.
    #[must_use]
    pub fn state_to_nbt(state_id: BlockStateId) -> NbtTag {
        let block = Block::from_state_id(state_id);
        let name = format!("minecraft:{}", block.name);
        if state_id == block.default_state.id {
            return NbtTag::String(name.into());
        }
        let mut nbt = NbtCompound::new();
        nbt.put_string("id", name);
        if let Some(properties) = block.properties(state_id) {
            let properties = properties.to_props();
            if !properties.is_empty() {
                let mut properties_nbt = NbtCompound::new();
                for property in properties {
                    properties_nbt.put_string(property.key_str(), property.value_str().to_string());
                }
                nbt.put_compound("properties", properties_nbt);
            }
        }
        NbtTag::Compound(nbt)
    }

    /// Reads a state written by [`Self::state_to_nbt`]. Unknown blocks give `None`.
    #[must_use]
    pub fn state_from_nbt(tag: &NbtTag) -> Option<BlockStateId> {
        if let Some(name) = tag.extract_string() {
            return Some(Block::from_name(name)?.default_state.id);
        }
        let nbt = tag.extract_compound()?;
        // 26.3 renamed the keys, older worlds have the capital ones.
        let block = Block::from_name(nbt.get_string("id").or_else(|| nbt.get_string("Name"))?)?;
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

        let state = Block::GRASS_BLOCK
            .from_properties(&[Property::Snowy(true)])
            .to_state_id(&Block::GRASS_BLOCK);
        let layout = |id: &str, properties: &str| {
            let mut snowy = NbtCompound::new();
            snowy.put_string("snowy", "true".to_string());
            let mut nbt = NbtCompound::new();
            nbt.put_string(id, "minecraft:grass_block".to_string());
            nbt.put_compound(properties, snowy);
            NbtTag::Compound(nbt)
        };
        let nbt = layout("id", "properties");
        assert_eq!(BlockStateCodec::state_to_nbt(state), nbt);
        assert_eq!(BlockStateCodec::state_from_nbt(&nbt), Some(state));
        let old = layout("Name", "Properties");
        assert_eq!(BlockStateCodec::state_from_nbt(&old), Some(state));

        let stone = NbtTag::String("minecraft:stone".into());
        let state = Block::STONE.default_state.id;
        assert_eq!(BlockStateCodec::state_to_nbt(state), stone);
        assert_eq!(BlockStateCodec::state_from_nbt(&stone), Some(state));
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
