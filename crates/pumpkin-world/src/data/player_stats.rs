use std::fs;
use std::io;
use std::path::Path;

use pumpkin_data::game_version::WORLD_VERSION;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use serde_json::{Map, Value, json};
use tracing::error;

use super::player_data::seconds_now;
use crate::chunk::io::write_file_atomically;

/// What the statistics are called while they are part of the data of a player.
pub const PLAYER_STATISTICS: &str = "Statistics";

/// In the file, says that the numbers older versions of this server kept with the player are in it.
const IS_JOINED: &str = "phynix:joined";

/// The statistics in the file of vanilla, as categories with a number per name.
///
/// `None` when there is no such file, or when it was damaged and had to be put aside. The flag says
/// whether this server wrote it.
pub(super) fn load(path: &Path) -> io::Result<Option<(NbtCompound, bool)>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if let Ok(Value::Object(file)) = serde_json::from_slice(&bytes) {
        return Ok(Some((decode(&file), file.contains_key(IS_JOINED))));
    }
    let kept = path.with_extension(format!("json_corrupted_{}", seconds_now()));
    fs::rename(path, &kept)?;
    error!(
        "These statistics are damaged and were kept as {}",
        kept.display()
    );
    Ok(None)
}

/// Like vanilla, this skips single entries that make no sense.
fn decode(file: &Map<String, Value>) -> NbtCompound {
    let mut statistics = NbtCompound::new();
    let categories = file.get("stats").and_then(Value::as_object);
    for (category, values) in categories.into_iter().flatten() {
        let mut numbers = NbtCompound::new();
        for (name, value) in values.as_object().into_iter().flatten() {
            if let Some(value) = value.as_f64() {
                numbers.put_int(name, value as i32);
            }
        }
        statistics.put_compound(category, numbers);
    }
    statistics
}

pub(super) fn save(path: &Path, statistics: &NbtCompound) -> io::Result<()> {
    let mut stats = Map::new();
    for (category, values) in &statistics.child_tags {
        let NbtTag::Compound(values) = values else {
            continue;
        };
        let numbers = values
            .child_tags
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), json!(value.extract_int()?))));
        stats.insert(category.to_string(), Value::Object(numbers.collect()));
    }
    let file = json!({ "stats": stats, "DataVersion": WORLD_VERSION, IS_JOINED: true });
    write_file_atomically(path, file.to_string().as_bytes(), true)
}
