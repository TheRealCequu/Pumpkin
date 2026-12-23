use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Once;

use tracing::warn;

use super::WorldInfoError;

pub const LOCK_FILE_NAME: &str = "session.lock";

/// Keeps other servers out of a world folder. The system lifts it when the process ends, however
/// that happens, so a `session.lock` that is left over means nothing.
pub struct DirectoryLock {
    folder: PathBuf,
    _file: File,
}

impl DirectoryLock {
    /// Creates the folder if it is missing.
    pub fn create(folder: &Path) -> Result<Self, WorldInfoError> {
        fs::create_dir_all(folder)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join(LOCK_FILE_NAME))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(WorldInfoError::InUse(folder.to_path_buf()));
            }
            // Some network and container mounts have no locks.
            Err(TryLockError::Error(err)) => {
                static WARNING: Once = Once::new();
                // The first lock is taken before there is a log.
                if tracing::enabled!(tracing::Level::WARN) {
                    WARNING.call_once(|| {
                        warn!(
                            "Can't lock {}: {err}. Never start two servers on this world",
                            folder.display()
                        );
                    });
                }
            }
        }
        file.write_all("\u{2603}".as_bytes())?;
        Ok(Self {
            folder: folder.to_path_buf(),
            _file: file,
        })
    }

    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}
