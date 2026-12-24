use std::{
    error,
    fs::File,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;
use pumpkin_util::math::vector2::Vector2;
use tracing::error;

use super::{ChunkReadingError, ChunkWritingError};
use crate::level::LevelFolder;

pub mod converter;
pub mod file_manager;
mod pool;

pub(crate) use pool::{init_io_pool, run_cpu, run_io};

/// The result of loading a chunk data.
///
/// It can be the data loaded successfully, the data not found or an error
/// with the chunk coordinates and the error that occurred.
pub enum LoadedData<D: Send, Err: error::Error> {
    /// The chunk data was loaded successfully
    Loaded(D),

    /// The chunk data was not found
    Missing(Vector2<i32>),

    /// An error occurred while loading the chunk data
    Error((Vector2<i32>, Err)),
}

impl<D: Send, E: error::Error> LoadedData<D, E> {
    pub fn map_loaded<D2: Send>(self, map: impl FnOnce(D) -> D2) -> LoadedData<D2, E> {
        match self {
            Self::Loaded(data) => LoadedData::Loaded(map(data)),
            Self::Missing(pos) => LoadedData::Missing(pos),
            Self::Error(err) => LoadedData::Error(err),
        }
    }
}

pub trait Dirtiable {
    fn is_dirty(&self) -> bool;
    fn mark_dirty(&self, flag: bool);
}

/// Trait to handle the IO of chunks
/// for loading and saving chunks data
/// can be implemented for different types of IO
/// or with different optimizations
///
/// The `R` type is the type of the data that will be loaded/saved
/// like `ChunkData` or `EntityData`
pub trait FileIO
where
    Self: Send + Sync,
{
    type Data: Send + Sync + Sized;

    /// Load the chunks data
    fn fetch_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunk_coords: &'a [Vector2<i32>],
        stream: tokio::sync::mpsc::Sender<LoadedData<Self::Data, ChunkReadingError>>,
    ) -> impl Future<Output = ()> + Send + 'a;

    /// Persist the chunks data
    fn save_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunks_data: Vec<(Vector2<i32>, Self::Data)>,
    ) -> impl Future<Output = Result<(), ChunkWritingError>> + Send + 'a;

    /// Writes regions whose staged chunks have waited long enough and drops idle regions
    /// from the cache.
    fn flush_due(&self) -> impl Future<Output = ()> + Send + '_;

    /// Writes every staged chunk, syncs the files and closes successfully flushed regions with no pending I/O.
    fn flush_all(&self) -> impl Future<Output = ()> + Send + '_;

    /// Checks whether a chunk exists on disk or in pending saves without loading or decoding it.
    fn is_chunk_generated<'a>(
        &'a self,
        folder: &'a LevelFolder,
        coord: Vector2<i32>,
    ) -> impl Future<Output = bool> + Send + 'a;

    /// Deletes a chunk from its region file (or pending saves) if present.
    fn delete_chunk<'a>(
        &'a self,
        folder: &'a LevelFolder,
        coord: Vector2<i32>,
    ) -> impl Future<Output = bool> + Send + 'a;
}

/// Whether something of a world or a player could not be written since a stopping server cleared it.
pub static WRITE_FAILED: AtomicBool = AtomicBool::new(false);

/// Logs what could not be written, and keeps a stopping server from saying that all is saved.
pub fn write_failed(message: std::fmt::Arguments<'_>) {
    error!("{message}");
    WRITE_FAILED.store(true, Ordering::Release);
}

/// One open region file (32x32 chunks) of a storage format.
///
/// Every method except `file_name` does blocking I/O or compression, so callers run them off the
/// async workers.
pub trait RegionFile: Send + Sync + Sized + 'static {
    type Config: Clone + Send + Sync + 'static;
    /// A chunk prepared for `stage_chunk`, built in parallel by `encode_chunk`.
    type Encoded: Send + 'static;
    /// A chunk as `read_chunk` found it, turned into NBT in parallel by `decode_chunk`.
    type Raw: Send + 'static;

    /// How long staged chunks may wait before the region is written out. Formats that rewrite
    /// the whole file on every write wait so several saves share one write.
    const FLUSH_DELAY: Duration;
    /// The most regions kept open per storage.
    const CACHE_CAPACITY: usize;

    fn file_name(region: Vector2<i32>) -> String;

    /// Opens the region at `path`. A missing file is an empty region; it is created on the
    /// first flush.
    fn open(path: &Path, region: Vector2<i32>) -> Result<Self, ChunkReadingError>;

    /// How many chunks the file seems to have that can't be found in it.
    fn lost_chunks(&self) -> usize {
        0
    }

    /// Whether a new chunk at `index` removes what is left of chunks that can't be found.
    fn removes_lost_chunks(&self, _index: usize) -> bool {
        self.lost_chunks() > 0
    }

    /// The file next to the region that holds the chunk at `index`, if it has one of its own.
    fn external_file(&self, _index: usize) -> Option<PathBuf> {
        None
    }

    /// Returns whether the chunk at `index` exists in this region without reading its payload.
    fn has_chunk(&self, index: usize) -> bool;

    /// Removes the chunk at `index` from this region if present.
    fn delete_chunk(&mut self, index: usize) -> std::io::Result<bool>;

    /// Reads the chunk at `index`, or returns `None` when it was never saved.
    fn read_chunk(&self, index: usize) -> Result<Option<Self::Raw>, ChunkReadingError>;

    /// Returns the uncompressed NBT of a chunk from `read_chunk`.
    fn decode_chunk(raw: Self::Raw) -> Result<Bytes, ChunkReadingError>;

    fn serialize_chunk<D: crate::chunk::format::anvil::SingleChunkDataSerializer>(
        chunk: &D,
    ) -> Result<Bytes, crate::chunk::ChunkSerializingError> {
        chunk.to_bytes()
    }

    fn encode_chunk(nbt: Bytes, config: &Self::Config) -> Result<Self::Encoded, ChunkWritingError>;

    /// Replaces the chunk at `index`. It is readable right away and reaches the disk on the
    /// next `flush`.
    fn stage_chunk(&mut self, index: usize, chunk: Self::Encoded);

    fn has_staged(&self) -> bool;

    /// Writes the staged chunks to disk, and syncs the file when `sync` is set.
    fn flush(&mut self, sync: bool) -> std::io::Result<()>;
}

/// A free name next to `path` for what is left of a damaged file.
fn damaged_path(path: &Path) -> PathBuf {
    let mut seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    loop {
        let mut kept = path.as_os_str().to_owned();
        kept.push(format!(".damaged_{seconds}"));
        let kept = PathBuf::from(kept);
        if !kept.exists() {
            return kept;
        }
        seconds += 1;
    }
}

/// Copies a damaged file next to itself, whole or not at all.
pub(crate) fn copy_damaged(path: &Path) -> std::io::Result<PathBuf> {
    let kept = damaged_path(path);
    let copied = std::fs::copy(path, &kept).and_then(|_| {
        // It has to be there before the original changes. The copy can be read-only like the
        // original, but Windows only syncs a file that is open for writing.
        File::options()
            .read(true)
            .write(cfg!(windows))
            .open(&kept)?
            .sync_all()
    });
    match copied {
        Ok(()) => {
            sync_folder_of(&kept);
            Ok(kept)
        }
        Err(err) => {
            let _ = std::fs::remove_file(kept);
            Err(err)
        }
    }
}

/// Opens the region at `path`. A file that is no region is renamed, and the region starts empty.
pub(crate) fn open_region<R: RegionFile>(
    path: &Path,
    region: Vector2<i32>,
) -> Result<R, ChunkReadingError> {
    let damage = match R::open(path, region) {
        Err(damage) if damage.is_damage() => damage,
        result => return result,
    };
    let kept = damaged_path(path);
    std::fs::rename(path, &kept).map_err(|err| {
        ChunkReadingError::IoError(std::io::Error::other(format!(
            "{damage}, and the file can't be renamed: {err}"
        )))
    })?;
    error!(
        "{} is damaged, its chunks are made anew. The old file was kept as {}: {damage}",
        path.display(),
        kept.display()
    );
    R::open(path, region)
}

/// Index of a chunk inside its 32x32 region.
#[must_use]
pub const fn region_chunk_index(chunk: Vector2<i32>) -> usize {
    ((chunk.y & 31) * 32 + (chunk.x & 31)) as usize
}

#[must_use]
pub const fn region_of(chunk: Vector2<i32>) -> Vector2<i32> {
    Vector2::new(chunk.x >> 5, chunk.y >> 5)
}

pub(crate) fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let read = std::os::windows::fs::FileExt::seek_read(
                file,
                &mut buf[done..],
                offset + done as u64,
            )?;
            if read == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += read;
        }
        Ok(())
    }
}

pub(crate) fn write_all_at(file: &File, buf: &[u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let written = std::os::windows::fs::FileExt::seek_write(
                file,
                &buf[done..],
                offset + done as u64,
            )?;
            if written == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            done += written;
        }
        Ok(())
    }
}

/// Writes `bytes` next to `path` and renames it over `path`, so a crash leaves either the old or
/// the new file.
pub fn write_file_atomically(path: &Path, bytes: &[u8], sync: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp_path = path.with_extension("tmp");
    let mut file = File::create(&temp_path)?;
    std::io::Write::write_all(&mut file, bytes)?;
    if sync {
        file.sync_data()?;
    }
    drop(file);
    std::fs::rename(temp_path, path)
}

/// Makes new names of files in the folder of `path` last. Some network file systems can't do that.
pub(crate) fn sync_folder_of(path: &Path) {
    #[cfg(unix)]
    if let Some(folder) = path.parent()
        && let Err(err) = File::open(folder).and_then(|folder| folder.sync_all())
    {
        tracing::debug!("Failed to sync the folder {}: {err}", folder.display());
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Syncs a file that an earlier `write_file_atomically` wrote without syncing.
pub(crate) fn sync_file(path: &Path) -> std::io::Result<()> {
    // Windows needs write access to flush a file's buffers.
    File::options().write(true).open(path)?.sync_data()
}
