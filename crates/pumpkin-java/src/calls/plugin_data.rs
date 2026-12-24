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

/// The data in Bukkit's form.
pub fn to_bukkit(ours: &NbtCompound) -> NbtCompound {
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
    data
}

/// Empty if there is no data.
pub fn write(ours: &NbtCompound) -> Vec<u8> {
    let data = to_bukkit(ours);
    if data.is_empty() {
        return Vec::new();
    }
    Nbt::from(data).write().to_vec()
}

/// Changes only what a plugin changed. Others may have written in the meantime.
pub fn change(data: &mut NbtCompound, set: NbtCompound, removed: &[String]) {
    for name in removed {
        data.child_tags.remove(name.as_str());
        if let Some((plugin, key)) = name.split_once(':')
            && let Some(NbtTag::Compound(keys)) = data.child_tags.get_mut(plugin)
        {
            keys.child_tags.remove(key);
            if keys.is_empty() {
                data.child_tags.remove(plugin);
            }
        }
    }
    for (plugin, value) in set.child_tags {
        let NbtTag::Compound(new) = value else {
            continue;
        };
        for key in new.child_tags.keys() {
            data.child_tags.remove(format!("{plugin}:{key}").as_str());
        }
        if let Some(NbtTag::Compound(keys)) = data.child_tags.get_mut(&plugin) {
            keys.child_tags.extend(new.child_tags);
        } else {
            data.put(&plugin, NbtTag::Compound(new));
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_leaves_the_data_of_others_alone() {
        let mut shared = NbtCompound::new();
        shared.put_int("kills", 3);
        shared.put_int("coins", 5);
        let mut data = NbtCompound::new();
        data.put_compound("shop", shared);
        data.put_int("other", 1);

        let mut new = NbtCompound::new();
        new.put_int("coins", 6);
        let mut set = NbtCompound::new();
        set.put_compound("shop", new);
        change(&mut data, set, &["shop:kills".to_owned()]);

        assert_eq!(data.get_int("other"), Some(1));
        let shop = data.get_compound("shop").expect("the data of the shop");
        assert_eq!(shop.get_int("coins"), Some(6));
        assert_eq!(shop.get_int("kills"), None);
    }
}
