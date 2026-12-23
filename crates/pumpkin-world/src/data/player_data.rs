use crate::chunk::io::write_file_atomically;
use pumpkin_datafix::{DataFixType, FixContext, update_to_current};
use pumpkin_nbt::compound::NbtCompound;
use std::fs::{File, create_dir_all};
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use tracing::{debug, error};
use uuid::Uuid;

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

    /// Loads player data from NBT file or cache.
    ///
    /// This function first checks if player data exists in the cache.
    /// If not, it attempts to load the data from a .dat file on disk.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The UUID of the player to load data for.
    ///
    /// # Returns
    ///
    /// A Result containing either the player's NBT data or an error.
    pub fn load_player_data(&self, uuid: &Uuid) -> Result<(bool, NbtCompound), PlayerDataError> {
        // If player data saving is disabled, return empty data
        if !self.is_save_enabled() {
            return Ok((false, NbtCompound::new()));
        }

        // If not in cache, load from disk
        let path = self.get_player_data_path(uuid);
        if !path.exists() {
            debug!("No player data file found for {uuid}");
            return Ok((false, NbtCompound::new()));
        }

        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                error!("Failed to open player data file for {uuid}: {e}");
                return Err(PlayerDataError::Io(e));
            }
        };

        match pumpkin_nbt::nbt_compress::read_gzip_compound_tag(file) {
            Ok(mut nbt) => {
                debug!("Loaded player data for {uuid} from disk");
                if let Some(version) = nbt.get_int("DataVersion") {
                    update_to_current(
                        DataFixType::Player,
                        &mut nbt,
                        version,
                        &FixContext::default(),
                    );
                }
                Ok((true, nbt))
            }
            Err(e) => {
                error!("Failed to read player data for {uuid}: {e}");
                Err(PlayerDataError::Nbt(e.to_string()))
            }
        }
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
        data: NbtCompound,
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

        let mut bytes = Vec::new();
        if let Err(e) = pumpkin_nbt::nbt_compress::write_gzip_compound_tag(data, &mut bytes) {
            error!("Failed to compress player data for {uuid}: {e}");
            return Err(PlayerDataError::Nbt(e.to_string()));
        }
        let _write = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_current() {
            return Ok(());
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
    use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
    use uuid::Uuid;

    use super::PlayerDataStorage;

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
