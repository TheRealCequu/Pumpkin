//! The id by which plugins remember a world.

use std::fs;
use std::path::Path;

use pumpkin_nbt::{nbt_compress::read_gzip_compound_tag, tag::NbtTag};
use tracing::warn;
use uuid::Uuid;

pub const UID_FILE: &str = "uid.dat";
/// Where a server since 26.1 keeps the id instead.
const METADATA_FILE: &str = "data/paper/metadata.dat";

/// The id of the world in `dimension_folder`. A world that has none gets one.
#[must_use]
pub fn world_uid(root_folder: &Path, dimension_folder: &Path, is_overworld: bool) -> Uuid {
    let path = dimension_folder.join(UID_FILE);
    if let Some(uid) = read_uid(&path) {
        return uid;
    }
    if path.exists() {
        warn!("{} is damaged and is written anew", path.display());
    }
    let uid = read_metadata(&dimension_folder.join(METADATA_FILE))
        .or_else(|| {
            is_overworld
                .then(|| read_uid(&root_folder.join(UID_FILE)))
                .flatten()
        })
        .unwrap_or_else(Uuid::new_v4);
    write_world_uid(dimension_folder, uid);
    uid
}

/// A world that can't keep its id is still a world, so this only warns.
pub fn write_world_uid(dimension_folder: &Path, uid: Uuid) {
    let path = dimension_folder.join(UID_FILE);
    let temporary = dimension_folder.join("uid.dat.tmp");
    let written = fs::create_dir_all(dimension_folder)
        .and_then(|()| fs::write(&temporary, uid.as_bytes()))
        .and_then(|()| fs::rename(&temporary, &path));
    if let Err(error) = written {
        warn!(
            "Can't write {}: {error}. Plugins won't know this world after a restart",
            path.display()
        );
    }
}

fn read_uid(path: &Path) -> Option<Uuid> {
    Uuid::from_slice(&fs::read(path).ok()?).ok()
}

fn read_metadata(path: &Path) -> Option<Uuid> {
    let mut root = read_gzip_compound_tag(fs::File::open(path).ok()?).ok()?;
    match root.child_tags.remove("data")? {
        NbtTag::Compound(data) => data.get_uuid("uuid"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_info::data_files::write_saved_data;
    use pumpkin_nbt::compound::NbtCompound;

    #[test]
    fn a_world_keeps_its_id() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let [overworld, nether] = ["overworld", "the_nether"].map(|name| root.join(name));
        let first = world_uid(root, &nether, false);
        assert_eq!(world_uid(root, &nether, false), first);
        fs::remove_file(nether.join(UID_FILE)).unwrap();
        assert_ne!(world_uid(root, &nether, false), first);

        // The id of the older layout, big endian, and then the one of the newer.
        let old: Vec<u8> = (1..=16).collect();
        fs::write(root.join(UID_FILE), &old).unwrap();
        let taken = world_uid(root, &overworld, true);
        assert_eq!(taken.to_string(), "01020304-0506-0708-090a-0b0c0d0e0f10");

        let end = root.join("the_end");
        let mut data = NbtCompound::new();
        data.put("uuid", NbtTag::IntArray(vec![1, 2, 3, -1]));
        write_saved_data(&end, "metadata.dat", data).unwrap();
        fs::rename(end.join("data/minecraft"), end.join("data/paper")).unwrap();
        let taken = world_uid(root, &end, false);
        assert_eq!(taken.to_string(), "00000001-0000-0002-0000-0003ffffffff");
    }
}
