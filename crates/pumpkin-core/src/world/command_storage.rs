//! Vanilla `CommandStorage`: what data packs keep in `data/<namespace>/command_storage.dat`.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use pumpkin_nbt::compound::NbtCompound;
use pumpkin_world::world_info::WorldInfoError;
use pumpkin_world::world_info::data_files::{
    saved_data_namespaces, take_saved_data_of, write_saved_data_of,
};
use rustc_hash::FxHashMap;
use tracing::warn;

const SAVE_FILE: &str = "command_storage.dat";
const CONTENTS_TAG: &str = "contents";

#[derive(Default)]
struct Namespace {
    contents: NbtCompound,
    /// Whether there is something that is not in the file.
    changed: bool,
}

#[derive(Default)]
pub struct CommandStorage {
    namespaces: Mutex<FxHashMap<String, Namespace>>,
    saving: Mutex<()>,
}

impl CommandStorage {
    #[must_use]
    pub fn load(world_folder: &Path) -> Self {
        let mut namespaces = FxHashMap::default();
        for name in saved_data_namespaces(world_folder) {
            let contents = take_saved_data_of(world_folder, &name, SAVE_FILE, |data| {
                data.get_compound(CONTENTS_TAG).cloned()
            });
            if let Some(contents) = contents {
                let changed = false;
                namespaces.insert(name, Namespace { contents, changed });
            }
        }
        Self {
            namespaces: Mutex::new(namespaces),
            ..Self::default()
        }
    }

    pub fn save(&self, world_folder: &Path) -> Result<(), WorldInfoError> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let changed: Vec<_> = self
            .lock()
            .iter_mut()
            .filter_map(|(name, namespace)| {
                std::mem::take(&mut namespace.changed)
                    .then(|| (name.clone(), namespace.contents.clone()))
            })
            .collect();
        let mut result = Ok(());
        for (name, contents) in changed {
            // They would be a folder outside of `data`.
            if matches!(name.as_str(), "." | "..") {
                warn!("Can't save the command storage of the namespace {name}");
                continue;
            }
            let mut data = NbtCompound::new();
            data.put_compound(CONTENTS_TAG, contents);
            let written = write_saved_data_of(world_folder, &name, SAVE_FILE, data);
            if written.is_err()
                && let Some(namespace) = self.lock().get_mut(&name)
            {
                namespace.changed = true;
            }
            result = result.and(written);
        }
        result
    }

    /// What is stored under `id`, a full identifier.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<NbtCompound> {
        let (namespace, path) = id.split_once(':')?;
        let namespaces = self.lock();
        let contents = &namespaces.get(namespace)?.contents;
        contents.get_compound(path).cloned()
    }

    pub fn set(&self, id: &str, value: NbtCompound) {
        let Some((namespace, path)) = id.split_once(':') else {
            return;
        };
        let mut namespaces = self.lock();
        let namespace = namespaces.entry(namespace.to_owned()).or_default();
        namespace.contents.put_compound(path, value);
        namespace.changed = true;
    }

    fn lock(&self) -> MutexGuard<'_, FxHashMap<String, Namespace>> {
        self.namespaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_world::world_info::data_files::read_saved_data;

    fn value(number: i32) -> NbtCompound {
        let mut value = NbtCompound::new();
        value.put_int("number", number);
        value
    }

    #[test]
    fn storage_is_read_and_saved() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = folder.path();
        let mut contents = NbtCompound::new();
        contents.put_compound("quest/state", value(1));
        let mut data = NbtCompound::new();
        data.put_compound("contents", contents);
        write_saved_data_of(world, "rpg", "command_storage.dat", data)?;
        std::fs::create_dir_all(world.join("data/broken"))?;
        std::fs::write(world.join("data/broken/command_storage.dat"), "no NBT")?;

        let storage = CommandStorage::load(world);
        assert_eq!(storage.get("rpg:quest/state"), Some(value(1)));
        storage.set("rpg:other", value(2));
        storage.set("minecraft:new", value(3));
        storage.set("broken:a", value(4));
        storage.set("..:a", value(5));
        storage.save(world)?;

        let storage = CommandStorage::load(world);
        assert_eq!(storage.get("rpg:quest/state"), Some(value(1)));
        assert_eq!(storage.get("rpg:other"), Some(value(2)));
        assert_eq!(storage.get("broken:a"), Some(value(4)));
        let data = read_saved_data(world, "command_storage.dat")?.ok_or("not saved")?;
        let contents = data.get_compound("contents").ok_or("no contents")?;
        assert_eq!(contents.get_compound("new"), Some(&value(3)));
        assert!(!world.join("command_storage.dat").exists());
        let kept = std::fs::read_dir(world.join("data/broken"))?
            .flatten()
            .any(|file| std::fs::read(file.path()).is_ok_and(|bytes| bytes == b"no NBT"));
        assert!(kept);
        Ok(())
    }
}
