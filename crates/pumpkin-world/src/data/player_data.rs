use crate::chunk::io::write_file_atomically;
use pumpkin_datafix::{DataFixType, FixContext, update_to_current};
use pumpkin_nbt::{compound::NbtCompound, nbt_compress::read_gzip_compound_tag, tag::NbtTag};
use std::fs::{self, create_dir_all};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, error, warn};
use uuid::Uuid;

use super::player_stats::{self, PLAYER_STATISTICS};

/// Manages the storage and retrieval of player data from disk and memory cache.
///
/// This struct provides functions to load and save player data to/from NBT files,
/// with a memory cache to handle player disconnections temporarily.
pub struct PlayerDataStorage {
    /// Path to the directory where player data is stored
    data_path: PathBuf,
    /// Whether player data saving is enabled
    save_enabled: bool,
    /// One write at a time: a player can leave during an autosave.
    write: Mutex<()>,
}

#[derive(Debug, thiserror::Error)]
pub enum PlayerDataError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),
    #[error("NBT error: {0}")]
    Nbt(String),
    #[error(
        "{} is damaged ({error}), and there is no other save. The player can't join until the file \
         is repaired or taken away",
        .path.display()
    )]
    Damaged {
        path: PathBuf,
        error: pumpkin_nbt::Error,
    },
}

/// The data of a file, brought to the current version.
fn decode(bytes: Vec<u8>) -> Result<NbtCompound, pumpkin_nbt::Error> {
    let mut nbt = read_gzip_compound_tag(io::Cursor::new(bytes))?;
    if let Some(version) = nbt.get_int("DataVersion") {
        update_to_current(
            DataFixType::Player,
            &mut nbt,
            version,
            &FixContext::default(),
        );
    }
    Ok(nbt)
}

pub(super) fn seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl PlayerDataStorage {
    /// Creates a new `PlayerDataStorage` with the specified data path and cache expiration time.
    pub fn new(data_path: impl Into<PathBuf>, enabled: bool) -> Self {
        let path = data_path.into();
        if !path.exists()
            && let Err(e) = create_dir_all(&path)
        {
            error!(
                "Failed to create player data directory at {}: {e}",
                path.display()
            );
        }

        Self {
            data_path: path,
            save_enabled: enabled,
            write: Mutex::new(()),
        }
    }

    #[must_use]
    pub const fn get_data_path(&self) -> &PathBuf {
        &self.data_path
    }

    #[must_use]
    pub const fn is_save_enabled(&self) -> bool {
        self.save_enabled
    }

    pub const fn set_save_enabled(&mut self, enabled: bool) {
        self.save_enabled = enabled;
    }

    /// Returns the path for a player's data file based on their UUID.
    #[must_use]
    pub fn get_player_data_path(&self, uuid: &Uuid) -> PathBuf {
        self.get_data_path().join(format!("{uuid}.dat"))
    }

    /// The statistics alone, which a player keeps when the rest of the data is gone.
    pub fn load_statistics(&self, uuid: &Uuid) -> Result<Option<NbtCompound>, PlayerDataError> {
        if !self.is_save_enabled() {
            return Ok(None);
        }
        Ok(player_stats::load(&self.stats_path(uuid))?.map(|(statistics, _)| statistics))
    }

    /// Next to the folder with the players, like vanilla has it.
    fn stats_path(&self, uuid: &Uuid) -> PathBuf {
        self.data_path
            .with_file_name("stats")
            .join(format!("{uuid}.json"))
    }

    /// Loads the data of a player. Damaged data is kept under another name, and the save before it
    /// is used. Returns `false` with empty data for a player who has none.
    ///
    /// # Errors
    /// If the disk doesn't give the data, or if no save is whole. The player must not join then, or
    /// their next save would replace it.
    pub fn load_player_data(&self, uuid: &Uuid) -> Result<(bool, NbtCompound), PlayerDataError> {
        // If player data saving is disabled, return empty data
        if !self.is_save_enabled() {
            return Ok((false, NbtCompound::new()));
        }

        let _write = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        let mut damaged: Option<(PathBuf, &str, pumpkin_nbt::Error)> = None;
        for end in ["dat", "dat_old"] {
            let path = self.get_player_data_path(uuid).with_extension(end);
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(PlayerDataError::Io(e)),
            };
            match decode(bytes) {
                Ok(mut nbt) => {
                    if let Some((path, end, error)) = damaged.take() {
                        self.set_aside(uuid, &path, end, &error)?;
                        warn!("Using the previous save of player {uuid}");
                    }
                    let mut statistics = nbt
                        .get_compound(PLAYER_STATISTICS)
                        .cloned()
                        .unwrap_or_default();
                    // Names are only in the data when the file couldn't be written.
                    let is_newer = statistics
                        .child_tags
                        .values()
                        .any(|tag| matches!(tag, NbtTag::Compound(_)));
                    if !is_newer
                        && let Some((file, is_joined)) = player_stats::load(&self.stats_path(uuid))?
                    {
                        if is_joined {
                            // The save of the player failed after that of the file.
                            statistics.child_tags.clear();
                        }
                        statistics.merge(&file);
                    }
                    if !statistics.is_empty() {
                        nbt.put_compound(PLAYER_STATISTICS, statistics);
                    }
                    return Ok((true, nbt));
                }
                Err(e) => {
                    // The newest save is the one that matters.
                    damaged.get_or_insert((path, end, e));
                }
            }
        }
        if let Some((path, _, error)) = damaged {
            return Err(PlayerDataError::Damaged { path, error });
        }
        Ok((false, NbtCompound::new()))
    }

    fn set_aside(
        &self,
        uuid: &Uuid,
        path: &Path,
        end: &str,
        error: &pumpkin_nbt::Error,
    ) -> io::Result<()> {
        let seconds = seconds_now();
        let kept = self
            .data_path
            .join(format!("{uuid}_corrupted_{seconds}.{end}"));
        fs::rename(path, &kept)?;
        error!(
            "The data of player {uuid} is damaged ({error}) and was kept as {}",
            kept.display()
        );
        Ok(())
    }

    /// Like [`Self::load_player_data`], but only looks: it changes no file, also not a damaged one.
    ///
    /// # Errors
    /// If the disk doesn't give the data.
    pub fn peek_player_data(&self, uuid: &Uuid) -> Result<Option<NbtCompound>, PlayerDataError> {
        for end in ["dat", "dat_old"] {
            let path = self.get_player_data_path(uuid).with_extension(end);
            match fs::read(&path) {
                Ok(bytes) => match decode(bytes) {
                    Ok(nbt) => return Ok(Some(nbt)),
                    Err(e) => warn!("The data of player {uuid} is damaged: {e}"),
                },
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(PlayerDataError::Io(e)),
            }
        }
        Ok(None)
    }

    /// Saves player data to NBT file and updates cache.
    ///
    /// This function saves the player's data to a .dat file on disk and also
    /// updates the in-memory cache with the latest data.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The UUID of the player to save data for.
    /// * `data` - The NBT compound data to save.
    ///
    /// # Returns
    ///
    /// A Result indicating success or the error that occurred.
    pub fn save_player_data(&self, uuid: &Uuid, data: NbtCompound) -> Result<(), PlayerDataError> {
        self.save_player_data_if(uuid, data, || true)
    }

    /// Like [`Self::save_player_data`], unless `is_current` finds that newer data was written or
    /// is about to be.
    pub fn save_player_data_if(
        &self,
        uuid: &Uuid,
        mut data: NbtCompound,
        is_current: impl FnOnce() -> bool,
    ) -> Result<(), PlayerDataError> {
        // Skip saving if disabled in config
        if !self.is_save_enabled() {
            return Ok(());
        }

        let path = self.get_player_data_path(uuid);

        // Ensure parent directory exists
        if let Some(parent) = path.parent()
            && let Err(e) = create_dir_all(parent)
        {
            error!("Failed to create player data directory for {uuid}: {e}");
            return Err(PlayerDataError::Io(e));
        }

        let _write = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_current() {
            return Ok(());
        }
        // First, so that there is no moment in which they are in neither file.
        if let Some(statistics) = data.get_compound(PLAYER_STATISTICS) {
            match player_stats::save(&self.stats_path(uuid), statistics) {
                Ok(()) => {
                    data.child_tags.remove(PLAYER_STATISTICS);
                }
                Err(e) => error!("Failed to write the statistics of player {uuid}: {e}"),
            }
        }
        let mut bytes = Vec::new();
        if let Err(e) = pumpkin_nbt::nbt_compress::write_gzip_compound_tag(data, &mut bytes) {
            error!("Failed to compress player data for {uuid}: {e}");
            return Err(PlayerDataError::Nbt(e.to_string()));
        }
        // It is only for the case that the new one gets damaged, so a player can be saved without.
        let old = path.with_extension("dat_old");
        if path.exists() {
            let _ = fs::remove_file(&old);
            let _ = fs::hard_link(&path, &old).or_else(|_| fs::copy(&path, &old).map(drop));
        }
        // A crash in the middle of the write must not destroy the previous save.
        if let Err(e) = write_file_atomically(&path, &bytes, true) {
            error!("Failed to write player data file for {uuid}: {e}");
            return Err(PlayerDataError::Io(e));
        }
        debug!("Saved player data for {uuid} to disk");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
    use uuid::Uuid;

    use super::PlayerDataStorage;

    #[test]
    fn keeps_damaged_data_and_uses_the_save_before() {
        let folder = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(folder.path(), true);
        let id = Uuid::nil();
        for level in [1, 2] {
            let mut player = NbtCompound::new();
            player.put_int("XpLevel", level);
            storage.save_player_data(&id, player).unwrap();
        }
        let path = storage.get_player_data_path(&id);
        let kept = || {
            fs::read_dir(folder.path())
                .unwrap()
                .filter_map(|file| fs::read(file.unwrap().path()).ok())
                .filter(|content| content == b"damaged")
                .count()
        };

        fs::write(&path, "damaged").unwrap();
        let (is_there, player) = storage.load_player_data(&id).unwrap();
        assert!(is_there);
        assert_eq!(player.get_int("XpLevel"), Some(1));
        storage.save_player_data(&id, player).unwrap();
        assert_eq!(kept(), 1);
        assert!(path.with_extension("dat_old").exists());

        // Without a whole save nobody starts anew, and the file stays where it is.
        fs::remove_file(path.with_extension("dat_old")).unwrap();
        fs::write(&path, "damaged").unwrap();
        for _ in 0..2 {
            assert!(storage.load_player_data(&id).is_err());
        }
        assert_eq!(fs::read(&path).unwrap(), b"damaged");

        // A disk that doesn't answer is no new player.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(storage.load_player_data(&id).is_err());
    }

    #[test]
    fn statistics_are_in_the_file_of_vanilla() {
        let world = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(world.path().join("data"), true);
        let id = Uuid::nil();
        let file = world.path().join("stats").join(format!("{id}.json"));
        storage.save_player_data(&id, NbtCompound::new()).unwrap();
        assert!(!file.exists());

        fs::create_dir(file.parent().unwrap()).unwrap();
        let vanilla = r#"{"stats":{"minecraft:mined":{"minecraft:stone":7}},"DataVersion":5141,"phynix:joined":true}"#;
        fs::write(&file, vanilla).unwrap();
        let (_, player) = storage.load_player_data(&id).unwrap();
        fs::remove_file(&file).unwrap();
        storage.save_player_data(&id, player).unwrap();
        let read = |text: &[u8]| serde_json::from_slice::<serde_json::Value>(text).unwrap();
        assert_eq!(read(&fs::read(&file).unwrap()), read(vanilla.as_bytes()));

        fs::write(&file, &vanilla[..20]).unwrap();
        let (is_there, player) = storage.load_player_data(&id).unwrap();
        assert!(is_there && !player.has("Statistics"));
        let kept = fs::read_dir(file.parent().unwrap()).unwrap().next();
        let kept = fs::read(kept.unwrap().unwrap().path()).unwrap();
        assert_eq!(kept, &vanilla.as_bytes()[..20]);
    }

    #[test]
    fn statistics_of_an_older_version_are_joined_once() {
        let world = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(world.path().join("data"), true);
        let id = Uuid::nil();
        let mut statistics = NbtCompound::new();
        statistics.put_int("8:12", 5);
        let mut old = NbtCompound::new();
        old.put_compound("Statistics", statistics);
        storage.save_player_data(&id, NbtCompound::new()).unwrap();
        let bytes = pumpkin_nbt::nbt_compress::write_gzip_compound_tag_to_bytes(old).unwrap();
        fs::write(storage.get_player_data_path(&id), bytes).unwrap();

        let file = world.path().join("stats").join(format!("{id}.json"));
        fs::create_dir(file.parent().unwrap()).unwrap();
        let vanilla = r#"{"stats":{"minecraft:mined":{"minecraft:stone":7}}}"#;
        fs::write(&file, vanilla).unwrap();
        let load = || {
            let (_, player) = storage.load_player_data(&id).unwrap();
            player.get_compound("Statistics").cloned().unwrap()
        };
        let both = load();
        assert!(both.has("8:12") && both.has("minecraft:mined"));

        // The server wrote the file, but was killed before it wrote the player.
        super::player_stats::save(&file, &both).unwrap();
        let again = load();
        assert!(!again.has("8:12") && again.has("minecraft:mined"));
    }

    #[test]
    fn statistics_stay_with_the_player_when_their_file_fails() {
        let world = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(world.path().join("data"), true);
        let id = Uuid::nil();
        let stats = |stone| {
            let mut mined = NbtCompound::new();
            mined.put_int("minecraft:stone", stone);
            let mut statistics = NbtCompound::new();
            statistics.put_compound("minecraft:mined", mined);
            let mut player = NbtCompound::new();
            player.put_compound("Statistics", statistics);
            player
        };
        let file = world.path().join("stats").join(format!("{id}.json"));
        storage.save_player_data(&id, stats(1)).unwrap();
        let old = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        storage.save_player_data(&id, stats(2)).unwrap();
        fs::remove_dir(&file).unwrap();
        fs::write(&file, old).unwrap();

        let (_, player) = storage.load_player_data(&id).unwrap();
        assert_eq!(player.get("Statistics"), stats(2).get("Statistics"));
    }

    #[test]
    fn updates_players_of_an_older_version() {
        let folder = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(folder.path(), true);
        let mut attribute = NbtCompound::new();
        attribute.put_string("id", "minecraft:nameplate_distance".to_owned());
        let mut player = NbtCompound::new();
        player.put_int("DataVersion", 4671);
        player.put_list("attributes", vec![NbtTag::Compound(attribute)]);
        storage.save_player_data(&Uuid::nil(), player).unwrap();

        let (_, player) = storage.load_player_data(&Uuid::nil()).unwrap();
        let Some([NbtTag::Compound(attribute)]) = player.get_list("attributes") else {
            panic!("the attributes are lost");
        };
        assert_eq!(
            attribute.get_string("id"),
            Some("minecraft:name_tag_distance")
        );
    }
}
