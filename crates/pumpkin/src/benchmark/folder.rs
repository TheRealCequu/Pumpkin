//! The throwaway folder of a benchmark.

use std::{
    fs::{self, File, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
};

const FOLDER: &str = "phynix-benchmark-tmp";
/// Marks the folder as ours. Whoever locks it owns the folder, and a killed process loses it.
const LOCK: &str = "benchmark.lock";
/// Working directory of the test server.
const SERVER: &str = "server";

/// Deletes the folder when it is dropped.
pub struct RunFolder {
    path: PathBuf,
    _lock: File,
}

pub enum FolderError {
    /// Another benchmark uses it.
    Busy,
    /// Somebody else's folder has this name.
    Foreign(PathBuf),
    Io(PathBuf, io::Error),
}

impl RunFolder {
    /// Makes an empty folder in `base` and throws away what a killed benchmark left there.
    pub fn create(base: &Path) -> Result<Self, FolderError> {
        let path = base.join(FOLDER);
        let failed = |error| FolderError::Io(path.clone(), error);
        if fs::symlink_metadata(&path).is_ok() {
            // Not `exists`: a link to somewhere else is never followed.
            if !is_ours(&path) {
                return Err(FolderError::Foreign(path));
            }
        } else {
            fs::create_dir(&path).map_err(failed)?;
        }
        let folder = Self::lock(&path)?;
        folder.clear().map_err(failed)?;
        fs::create_dir(folder.server()).map_err(failed)?;
        Ok(folder)
    }

    /// The folder of a benchmark around the working directory of its test server.
    #[must_use]
    pub fn around(server: &Path) -> Option<&Path> {
        let path = server.parent()?;
        let ours = server.file_name()? == SERVER && path.file_name()? == FOLDER && is_ours(path);
        ours.then_some(path)
    }

    /// Like [`Self::remove_leftovers`] when the benchmark is about to end, whose lock can live a
    /// little longer than its other parts.
    pub fn remove_soon(base: &Path) {
        for _ in 0..100 {
            Self::remove_leftovers(base);
            if !base.join(FOLDER).exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Removes what a killed benchmark left behind. A running one keeps its folder.
    pub fn remove_leftovers(base: &Path) {
        let path = base.join(FOLDER);
        if is_ours(&path) {
            drop(Self::lock(&path));
        }
    }

    #[must_use]
    pub fn server(&self) -> PathBuf {
        self.path.join(SERVER)
    }

    fn lock(path: &Path) -> Result<Self, FolderError> {
        let lock_path = path.join(LOCK);
        let failed = |error| FolderError::Io(lock_path.clone(), error);
        let mut lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(FolderError::Busy),
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        // The last owner may have deleted the file between opening and locking it. Then this
        // lock is on a file that nobody else sees.
        let token = format!("{} {}", std::process::id(), rand::random::<u64>());
        lock.set_len(0)
            .and_then(|()| lock.write_all(token.as_bytes()))
            .map_err(failed)?;
        if fs::read_to_string(&lock_path).ok().as_deref() != Some(&token) {
            return Err(FolderError::Busy);
        }
        Ok(Self {
            path: path.to_owned(),
            _lock: lock,
        })
    }

    /// Everything but the lock goes.
    fn clear(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.path)? {
            let entry = entry?;
            if entry.file_name() == LOCK {
                continue;
            }
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

impl Drop for RunFolder {
    fn drop(&mut self) {
        let _ = self.clear();
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn is_ours(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|folder| folder.is_dir())
        && fs::symlink_metadata(path.join(LOCK)).is_ok_and(|lock| lock.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn only_the_folder_of_a_dead_benchmark_is_thrown_away() {
        let base = tempfile::tempdir().unwrap();
        let path = base.path().join(FOLDER);

        // Somebody's own folder, even as a link
        let own = base.path().join("own");
        fs::create_dir(&own).unwrap();
        fs::write(own.join("precious"), "x").unwrap();
        fs::write(own.join(LOCK), "").unwrap();
        std::os::unix::fs::symlink(&own, &path).unwrap();
        RunFolder::remove_leftovers(base.path());
        assert!(matches!(
            RunFolder::create(base.path()),
            Err(FolderError::Foreign(_))
        ));
        fs::remove_file(&path).unwrap();
        fs::remove_file(own.join(LOCK)).unwrap();
        fs::rename(&own, &path).unwrap();
        RunFolder::remove_leftovers(base.path());
        assert!(RunFolder::create(base.path()).is_err());
        assert!(path.join("precious").exists());
        fs::remove_dir_all(&path).unwrap();

        // A running benchmark
        let running = RunFolder::create(base.path()).ok().unwrap();
        fs::write(running.server().join("world"), "x").unwrap();
        RunFolder::remove_leftovers(base.path());
        assert!(matches!(
            RunFolder::create(base.path()),
            Err(FolderError::Busy)
        ));
        assert!(running.server().join("world").exists());

        // A killed one, whose lock the system took back
        drop(running);
        assert!(!path.exists());
        fs::create_dir_all(path.join(SERVER)).unwrap();
        fs::write(path.join(LOCK), "").unwrap();
        RunFolder::remove_leftovers(base.path());
        assert!(!path.exists());
    }
}
