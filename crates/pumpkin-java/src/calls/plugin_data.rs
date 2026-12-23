//! The persistent data that plugins store on a player or another entity.
//!
//! Bukkit has one flat compound, `{"plugin:key": value}`. We keep the data of a plugin in a
//! compound of its own, `{"plugin": {"key": value}}`, which plugins of all kinds share. Data that
//! came with a world from another server may have Bukkit's form already.

use std::io::Cursor;

use pumpkin_nbt::{
    Nbt, NbtCompound,
    deserializer::{NbtReadHelperJava, NbtStreamReader},
    tag::NbtTag,
};

use crate::host::ffi::CallResult;

/// Empty if there is no data.
pub fn write(ours: &NbtCompound) -> Vec<u8> {
    let mut data = NbtCompound::new();
    for (name, value) in &ours.child_tags {
        match value {
            _ if name.contains(':') => data.put(name, value.clone()),
            NbtTag::Compound(keys) => {
                for (key, value) in &keys.child_tags {
                    data.put(&format!("{name}:{key}"), value.clone());
                }
            }
            _ => {}
        }
    }
    if data.is_empty() {
        return Vec::new();
    }
    Nbt::from(data).write().to_vec()
}

pub fn read(bytes: &[u8]) -> CallResult<NbtCompound> {
    let mut data = NbtCompound::new();
    if bytes.is_empty() {
        return Ok(data);
    }
    let mut cursor = Cursor::new(bytes);
    let bukkit = Nbt::read(&mut NbtReadHelperJava::new(NbtStreamReader(&mut cursor)))
        .map_err(|error| format!("the data of plugins is not readable: {error}"))?
        .root_tag;
    for (name, value) in bukkit.child_tags {
        let Some((plugin, key)) = name.split_once(':') else {
            continue;
        };
        if let Some(NbtTag::Compound(keys)) = data.child_tags.get_mut(plugin) {
            keys.put(key, value);
        } else {
            let mut keys = NbtCompound::new();
            keys.put(key, value);
            data.put_compound(plugin, keys);
        }
    }
    Ok(data)
}
