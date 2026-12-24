use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures::future::join_all;
use pumpkin_util::math::vector2::Vector2;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tokio::sync::{OnceCell, mpsc};
use tracing::{debug, error};
use xxhash_rust::xxh64::xxh64;

use crate::{
    chunk::{
        ChunkReadingError, ChunkWritingError,
        format::{
            anvil::{AnvilRegion, CHUNK_COUNT, SingleChunkDataSerializer},
            linear::LinearV2File,
            pump::PumpFile,
        },
    },
    level::LevelFolder,
};

use super::{
    FileIO, LoadedData, RegionFile, copy_damaged, open_region, region_chunk_index, region_of,
    run_cpu, run_io, write_failed,
};

/// A region nobody touched for this long is closed, once its staged chunks are written.
const REGION_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) trait PathFromLevelFolder {
    fn file_path(folder: &LevelFolder, file_name: &str) -> PathBuf;
}

struct RegionState<R> {
    file: R,
    staged_since: Option<Instant>,
    /// Set on a save or deletion and cleared only by a successful syncing flush.
    needs_sync: bool,
}

struct RegionEntry<R, D> {
    path: PathBuf,
    region: Vector2<i32>,
    pending: Mutex<FxHashMap<usize, Arc<D>>>,
    save_lock: tokio::sync::Mutex<()>,
    state: OnceCell<RwLock<RegionState<R>>>,
    /// xxh64 of the NBT last read or staged for each chunk, 0 when unknown. Saving a chunk whose
    /// NBT hashes the same is skipped, which catches chunks marked dirty without a real change.
    hashes: Box<[AtomicU64]>,
    /// Milliseconds since the manager was created.
    last_used: AtomicU64,
    damage_copy: Mutex<DamageCopy>,
    /// How many chunks were found damaged.
    damaged: AtomicUsize,
}

/// The copy of a region file that has damaged chunks.
enum DamageCopy {
    None,
    Made,
    Failed(Instant),
}

const COPY_RETRY_DELAY: Duration = Duration::from_mins(1);

impl<R: RegionFile, D> RegionEntry<R, D> {
    fn new(now: u64, path: PathBuf, region: Vector2<i32>) -> Self {
        Self {
            path,
            region,
            pending: Mutex::new(FxHashMap::default()),
            save_lock: tokio::sync::Mutex::new(()),
            state: OnceCell::new(),
            hashes: (0..CHUNK_COUNT).map(|_| AtomicU64::new(0)).collect(),
            last_used: AtomicU64::new(now),
            damage_copy: Mutex::new(DamageCopy::None),
            damaged: AtomicUsize::new(0),
        }
    }

    async fn open(&self) -> Result<(), ChunkReadingError> {
        self.state
            .get_or_try_init(|| async {
                let path = self.path.clone();
                let region = self.region;
                let file = run_io(move || open_region::<R>(&path, region))
                    .await
                    .map_err(|_| {
                        ChunkReadingError::IoError(std::io::Error::other("region open task failed"))
                    })??;
                Ok(RwLock::new(RegionState {
                    file,
                    staged_since: None,
                    needs_sync: false,
                }))
            })
            .await
            .map(|_| ())
    }

    /// Only valid after `open` succeeded.
    fn state(&self) -> Option<&RwLock<RegionState<R>>> {
        self.state.get()
    }

    fn has_pending_writes(&self, include_unsynced: bool) -> bool {
        let pending = !self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        pending
            || self.state().is_some_and(|state| {
                let state = state
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.file.has_staged() || (include_unsynced && state.needs_sync)
            })
    }

    /// Copies the region file once while it is open. After a failure it takes a while until the
    /// next try, because a full disk stays full.
    fn keep_file(&self) -> std::io::Result<()> {
        let mut copy = self
            .damage_copy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match *copy {
            DamageCopy::Made => return Ok(()),
            DamageCopy::Failed(at) if at.elapsed() < COPY_RETRY_DELAY => {
                return Err(std::io::Error::other("the last try failed a moment ago"));
            }
            DamageCopy::None | DamageCopy::Failed(_) => {}
        }
        match copy_damaged(&self.path) {
            Ok(kept) => {
                *copy = DamageCopy::Made;
                error!(
                    "{} is damaged and was copied to {}",
                    self.path.display(),
                    kept.display()
                );
                Ok(())
            }
            Err(err) => {
                *copy = DamageCopy::Failed(Instant::now());
                Err(err)
            }
        }
    }

    /// Before the first write to a file whose table points at chunks that can't be found: the
    /// write clears those entries.
    fn keep_lost(
        &self,
        state: &RegionState<R>,
        mut written: impl Iterator<Item = usize>,
    ) -> std::io::Result<()> {
        if written.any(|index| state.file.removes_lost_chunks(index)) {
            self.keep_file()?;
        }
        Ok(())
    }

    fn flush(&self, sync: bool, only_due: bool) -> std::io::Result<()> {
        let Some(state) = self.state() else {
            return Ok(());
        };
        let mut state = state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if only_due
            && state
                .staged_since
                .is_none_or(|since| since.elapsed() < R::FLUSH_DELAY)
        {
            return Ok(());
        }
        state.file.flush(sync)?;
        if sync {
            state.needs_sync = false;
        }
        state.staged_since = None;
        Ok(())
    }
}

impl<R: RegionFile, D: SingleChunkDataSerializer> RegionEntry<R, D> {
    /// Copies the files that hold the damaged chunk at `pos` before a new one replaces it. If that
    /// fails, the chunk must not be replaced, and the error says so.
    fn keep_damaged(&self, pos: Vector2<i32>, damage: ChunkReadingError) -> ChunkReadingError {
        let kept = self.state().map_or(Ok(()), |state| {
            // Nobody writes to the file under this lock.
            let state = state
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.keep_file()?;
            state
                .file
                .external_file(region_chunk_index(pos))
                .map_or(Ok(()), |path| copy_damaged(&path).map(|_| ()))
        });
        match kept {
            Ok(()) => {
                let path = self.path.display();
                // A whole region can be damaged, so after the first one only some lines count them.
                match self.damaged.fetch_add(1, Ordering::Relaxed) + 1 {
                    1 => error!(
                        "Chunk {} {} in {path} is damaged and is made anew: {damage}",
                        pos.x, pos.y
                    ),
                    count @ (10 | 100 | 1000) => {
                        error!("{count} chunks in {path} are damaged and are made anew");
                    }
                    _ => debug!("Chunk {} {} in {path} is damaged: {damage}", pos.x, pos.y),
                }
                damage
            }
            Err(err) => ChunkReadingError::IoError(std::io::Error::other(format!(
                "{damage}, and {} can't be copied: {err}",
                self.path.display()
            ))),
        }
    }

    fn decode(
        &self,
        pos: Vector2<i32>,
        raw: Result<Option<R::Raw>, ChunkReadingError>,
    ) -> LoadedData<Arc<D>, ChunkReadingError> {
        let Some(raw) = raw.transpose() else {
            return LoadedData::Missing(pos);
        };
        let chunk = raw.and_then(|raw| {
            let nbt = R::decode_chunk(raw)?;
            // Keep a hash a concurrent save already recorded.
            let _ = self.hashes[region_chunk_index(pos)].compare_exchange(
                0,
                xxh64(&nbt, 0),
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            D::from_bytes(&nbt, pos)
        });
        match chunk {
            Ok(chunk) => LoadedData::Loaded(Arc::new(chunk)),
            Err(err) if err.is_damage() && !err.is_missing_biome() => {
                LoadedData::Error((pos, self.keep_damaged(pos, err)))
            }
            Err(err) => LoadedData::Error((pos, err)),
        }
    }

    async fn read_pending(
        &self,
        chunks: &mut Vec<Vector2<i32>>,
    ) -> Vec<LoadedData<Arc<D>, ChunkReadingError>> {
        let pending_chunks = {
            let pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut pending_chunks = Vec::new();
            chunks.retain(|pos| {
                pending.get(&region_chunk_index(*pos)).is_none_or(|chunk| {
                    pending_chunks.push((*pos, chunk.clone()));
                    false
                })
            });
            pending_chunks
        };
        if pending_chunks.is_empty() {
            return Vec::new();
        }
        let positions: Vec<_> = pending_chunks.iter().map(|(pos, _)| *pos).collect();
        run_cpu(move || {
            pending_chunks
                .into_par_iter()
                .map(|(pos, chunk)| {
                    // Loading consumes entity and block-entity NBT; keep the retry source intact.
                    let loaded = R::serialize_chunk(&*chunk)
                        .map_err(|err| {
                            ChunkReadingError::IoError(std::io::Error::other(err.to_string()))
                        })
                        .and_then(|nbt| D::from_bytes(&nbt, pos));
                    match loaded {
                        Ok(chunk) => LoadedData::Loaded(Arc::new(chunk)),
                        Err(err) => LoadedData::Error((pos, err)),
                    }
                })
                .collect()
        })
        .await
        .unwrap_or_else(|err| {
            positions
                .into_iter()
                .map(|pos| {
                    LoadedData::Error((
                        pos,
                        ChunkReadingError::IoError(std::io::Error::other(err.to_string())),
                    ))
                })
                .collect()
        })
    }

    fn lock_pending(&self) -> std::sync::MutexGuard<'_, FxHashMap<usize, Arc<D>>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn save_pending(self: &Arc<Self>, config: R::Config) -> Result<(), ChunkWritingError> {
        let _save = self.save_lock.lock().await;
        if self.lock_pending().is_empty() {
            return Ok(());
        }
        self.open().await.map_err(|err| match err {
            ChunkReadingError::IoError(err) => ChunkWritingError::IoError(err),
            err => ChunkWritingError::IoError(std::io::Error::other(err.to_string())),
        })?;
        let chunks = std::mem::take(&mut *self.lock_pending());
        let retry = chunks.clone();
        let entry = self.clone();
        let encoded = run_cpu(move || {
            chunks
                .into_par_iter()
                .map(|(index, chunk)| {
                    // A mutation during serialization must mark the chunk dirty again.
                    chunk.mark_dirty(false);
                    let nbt = R::serialize_chunk(&*chunk)
                        .map_err(|err| ChunkWritingError::ChunkSerializingError(err.to_string()))?;
                    let hash = xxh64(&nbt, 0);
                    if entry.hashes[index].load(Ordering::Relaxed) == hash {
                        return Ok(None);
                    }
                    R::encode_chunk(nbt, &config).map(|chunk| Some((index, hash, chunk)))
                })
                .collect::<Vec<_>>()
        })
        .await;
        let entry = self.clone();
        let staged = match encoded {
            Ok(encoded) => {
                run_io(move || {
                    let Some(state) = entry.state() else {
                        return Ok(());
                    };
                    let mut state = state
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let written = encoded.iter().flatten().flatten();
                    entry
                        .keep_lost(&state, written.map(|(index, ..)| *index))
                        .map_err(ChunkWritingError::IoError)?;
                    let mut error = None;
                    let mut staged = false;
                    for chunk in encoded {
                        match chunk {
                            Ok(Some((index, hash, chunk))) => {
                                state.file.stage_chunk(index, chunk);
                                entry.hashes[index].store(hash, Ordering::Relaxed);
                                staged = true;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                error.get_or_insert(err);
                            }
                        }
                    }
                    if staged {
                        state.needs_sync = true;
                        state.staged_since.get_or_insert_with(Instant::now);
                        if R::FLUSH_DELAY.is_zero() {
                            state
                                .file
                                .flush(false)
                                .map_err(ChunkWritingError::IoError)?;
                            state.staged_since = None;
                        }
                    }
                    error.map_or(Ok(()), Err)
                })
                .await
            }
            Err(err) => Err(err),
        };
        let result = staged.unwrap_or_else(|_| {
            Err(ChunkWritingError::IoError(std::io::Error::other(
                "chunk save task failed",
            )))
        });
        if result.is_err() {
            let mut pending = self.lock_pending();
            for (index, chunk) in retry {
                chunk.mark_dirty(true);
                // A later save may already have queued a newer chunk at this position.
                pending.entry(index).or_insert(chunk);
            }
        }
        result
    }
}

/// Loads and saves chunks of one storage (block chunks or entity chunks) through a cache of open
/// region files.
///
/// Saving only touches the chunks that changed: the region stays open between saves, chunks
/// whose NBT did not change are skipped, and the region format decides how much of the file a
/// flush rewrites. All file access and compression runs on blocking or Rayon threads.
pub struct ChunkFileManager<R: RegionFile, D> {
    regions: Mutex<RegionCache<R, D>>,
    config: R::Config,
    created: Instant,
}

type RegionCache<R, D> = FxHashMap<Vector2<i32>, Arc<RegionEntry<R, D>>>;

impl<R: RegionFile, D: SingleChunkDataSerializer> ChunkFileManager<R, D> {
    pub fn new(config: R::Config) -> Self {
        Self {
            regions: Mutex::new(FxHashMap::default()),
            config,
            created: Instant::now(),
        }
    }

    fn now(&self) -> u64 {
        self.created.elapsed().as_millis() as u64
    }

    fn entry(&self, region: Vector2<i32>, path: PathBuf) -> Arc<RegionEntry<R, D>> {
        let now = self.now();
        let mut regions = self
            .regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = regions
            .entry(region)
            .or_insert_with(|| Arc::new(RegionEntry::new(now, path, region)));
        entry.last_used.store(now, Ordering::Relaxed);
        entry.clone()
    }

    fn entries(&self) -> Vec<Arc<RegionEntry<R, D>>> {
        self.regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Idle or over-capacity regions with no staged chunks or operation in flight.
    fn eviction_candidates(&self) -> Vec<Arc<RegionEntry<R, D>>> {
        let now = self.now();
        let idle_ms = REGION_IDLE_TIMEOUT.as_millis() as u64;
        let regions = self
            .regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // The map holds the only reference while nothing uses the entry, and new references are
        // only handed out under this lock.
        let mut closable: Vec<_> = regions
            .values()
            .filter(|entry| Arc::strong_count(entry) == 1 && !entry.has_pending_writes(false))
            .map(|entry| (entry, entry.last_used.load(Ordering::Relaxed)))
            .collect();
        closable.sort_unstable_by_key(|(_, last_used)| *last_used);

        let over_capacity = regions.len().saturating_sub(R::CACHE_CAPACITY);
        closable
            .into_iter()
            .enumerate()
            .take_while(|(i, (_, last_used))| {
                *i < over_capacity || now.saturating_sub(*last_used) >= idle_ms
            })
            .map(|(_, (entry, _))| entry.clone())
            .collect()
    }

    fn close_flushed(&self, flushed: Vec<Arc<RegionEntry<R, D>>>) {
        let mut regions = self
            .regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in flushed {
            // A save may have finished after the sync and released its reference.
            if Arc::strong_count(&entry) == 2 && !entry.has_pending_writes(true) {
                regions.remove(&entry.region);
            }
        }
    }

    async fn sync_regions(&self, positions: &[Vector2<i32>]) -> Result<(), ChunkWritingError> {
        let regions: rustc_hash::FxHashSet<_> = positions.iter().copied().map(region_of).collect();
        let mut entries = self.entries();
        entries.retain(|entry| regions.contains(&entry.region));
        self.sync_entries(entries).await
    }

    async fn sync_changed(&self) -> Result<(), ChunkWritingError> {
        // All of them: a save that still runs shows neither pending nor written chunks.
        self.sync_entries(self.entries()).await
    }

    /// Writes and syncs all of them, and returns the first error.
    async fn sync_entries(
        &self,
        entries: Vec<Arc<RegionEntry<R, D>>>,
    ) -> Result<(), ChunkWritingError> {
        let mut result = Ok(());
        for entry in &entries {
            result = result.and(entry.save_pending(self.config.clone()).await);
        }
        let synced = run_io(move || {
            entries
                .iter()
                .map(|entry| entry.flush(true, false))
                .fold(Ok(()), Result::and)
        })
        .await
        .map_err(|err| ChunkWritingError::IoError(std::io::Error::other(err.to_string())))?;
        result.and(synced.map_err(ChunkWritingError::IoError))
    }

    async fn flush_entries(
        &self,
        mut entries: Vec<Arc<RegionEntry<R, D>>>,
        sync: bool,
    ) -> Vec<Arc<RegionEntry<R, D>>> {
        if entries.is_empty() {
            return entries;
        }
        join_all(entries.iter().map(|entry| async {
            if let Err(err) = entry.save_pending(self.config.clone()).await {
                write_failed(format_args!("Failed saving pending chunks: {err}"));
            }
        }))
        .await;
        run_io(move || {
            entries.retain(|entry| match entry.flush(sync, !sync) {
                Ok(()) => sync,
                Err(err) => {
                    write_failed(format_args!("Failed writing region file: {err}"));
                    false
                }
            });
            entries
        })
        .await
        .unwrap_or_else(|_| {
            write_failed(format_args!("Region flush task failed"));
            Vec::new()
        })
    }
}

impl<R, D> FileIO for ChunkFileManager<R, D>
where
    R: RegionFile,
    D: SingleChunkDataSerializer + PathFromLevelFolder,
{
    type Data = Arc<D>;

    async fn fetch_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunk_coords: &'a [Vector2<i32>],
        stream: mpsc::Sender<LoadedData<Self::Data, ChunkReadingError>>,
    ) {
        let mut regions_chunks: FxHashMap<Vector2<i32>, Vec<Vector2<i32>>> = FxHashMap::default();
        for at in chunk_coords {
            regions_chunks.entry(region_of(*at)).or_default().push(*at);
        }

        let region_tasks = regions_chunks.into_iter().map(|(region, chunks)| {
            let stream = stream.clone();
            async move {
                let path = D::file_path(folder, &R::file_name(region));
                let entry = self.entry(region, path.clone());
                let save = entry.save_lock.lock().await;
                let mut disk_chunks = chunks;
                for loaded in entry.read_pending(&mut disk_chunks).await {
                    if stream.send(loaded).await.is_err() {
                        return;
                    }
                }
                if disk_chunks.is_empty() {
                    return;
                }
                if let Err(err) = entry.open().await {
                    error!("Failed to open region file {}: {err}", path.display());
                    for pos in disk_chunks {
                        let err = match err {
                            ChunkReadingError::UnsupportedRegionVersion(version) => {
                                ChunkReadingError::UnsupportedRegionVersion(version)
                            }
                            // Not as damage, whatever it is: the file may be fine the next time.
                            _ => ChunkReadingError::IoError(std::io::Error::other(
                                "region file could not be opened",
                            )),
                        };
                        if stream.send(LoadedData::Error((pos, err))).await.is_err() {
                            return;
                        }
                    }
                    return;
                }

                let read_entry = entry.clone();
                let positions = disk_chunks.clone();
                let Ok(raw_chunks) = run_io(move || {
                    let Some(state) = read_entry.state() else {
                        return Vec::new();
                    };
                    let state = state
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    disk_chunks
                        .into_iter()
                        .map(|pos| (pos, state.file.read_chunk(region_chunk_index(pos))))
                        .collect::<Vec<_>>()
                })
                .await
                else {
                    error!("Region read task failed for {}", path.display());
                    for pos in positions {
                        let err = ChunkReadingError::IoError(std::io::Error::other(
                            "region read task failed",
                        ));
                        if stream.send(LoadedData::Error((pos, err))).await.is_err() {
                            return;
                        }
                    }
                    return;
                };
                drop(save);

                let (tx, mut rx) = mpsc::channel(raw_chunks.len().max(1));
                rayon::spawn(move || {
                    raw_chunks.into_par_iter().for_each(|(pos, nbt)| {
                        let loaded = entry.decode(pos, nbt);
                        let _ = tx.blocking_send(loaded);
                    });
                });

                while let Some(item) = rx.recv().await {
                    if stream.send(item).await.is_err() {
                        return;
                    }
                }
            }
        });

        join_all(region_tasks).await;
    }

    async fn save_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunks_data: Vec<(Vector2<i32>, Self::Data)>,
    ) -> Result<(), ChunkWritingError> {
        let mut entries = FxHashMap::default();
        for (pos, chunk) in chunks_data {
            if chunk.is_dirty() {
                let region = region_of(pos);
                let entry = entries.entry(region).or_insert_with(|| {
                    self.entry(region, D::file_path(folder, &R::file_name(region)))
                });
                entry
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(region_chunk_index(pos), chunk);
            }
        }

        let results = join_all(
            entries
                .values()
                .map(|entry| entry.save_pending(self.config.clone())),
        )
        .await;
        results.into_iter().find(Result::is_err).unwrap_or(Ok(()))
    }

    async fn flush_due(&self) {
        self.flush_entries(self.entries(), false).await;
        let flushed = self.flush_entries(self.eviction_candidates(), true).await;
        self.close_flushed(flushed);
    }

    async fn flush_all(&self) {
        let flushed = self.flush_entries(self.entries(), true).await;
        self.close_flushed(flushed);
    }

    async fn is_chunk_generated(&self, folder: &LevelFolder, coord: Vector2<i32>) -> bool {
        let region = region_of(coord);
        let index = region_chunk_index(coord);
        let path = D::file_path(folder, &R::file_name(region));

        let cached = self
            .regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&region)
            .cloned();

        let entry = if let Some(entry) = cached {
            if entry
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&index)
            {
                return true;
            }
            if entry.state().is_none() && !path.exists() {
                return false;
            }
            entry
        } else {
            if !path.exists() {
                return false;
            }
            self.entry(region, path)
        };

        let _save = entry.save_lock.lock().await;
        if entry
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&index)
        {
            return true;
        }
        if entry.open().await.is_err() {
            return false;
        }
        entry.state().is_some_and(|state| {
            state
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .file
                .has_chunk(index)
        })
    }

    async fn delete_chunk(&self, folder: &LevelFolder, coord: Vector2<i32>) -> bool {
        let region = region_of(coord);
        let index = region_chunk_index(coord);
        let path = D::file_path(folder, &R::file_name(region));

        let cached = self
            .regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&region)
            .cloned();

        let entry = if let Some(entry) = cached {
            entry
        } else {
            if !path.exists() {
                return false;
            }
            self.entry(region, path.clone())
        };

        let _save = entry.save_lock.lock().await;
        let removed_pending = entry
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&index)
            .is_some();
        entry.hashes[index].store(0, Ordering::Relaxed);

        if entry.state().is_none() && !path.exists() {
            return removed_pending;
        }
        if let Err(err) = entry.open().await {
            error!("Failed to open region file {}: {err}", path.display());
            return removed_pending;
        }

        let delete_entry = entry.clone();
        let deleted_from_file = run_io(move || {
            let Some(state) = delete_entry.state() else {
                return false;
            };
            let mut state = state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = delete_entry
                .keep_lost(
                    &state,
                    state.file.has_chunk(index).then_some(index).into_iter(),
                )
                .and_then(|()| state.file.delete_chunk(index));
            state.needs_sync |= !matches!(result, Ok(false));
            match result {
                Ok(deleted) => {
                    if deleted && state.file.has_staged() {
                        state.staged_since.get_or_insert_with(Instant::now);
                    }
                    deleted
                }
                Err(err) => {
                    error!("Failed deleting chunk at index {index}: {err}");
                    false
                }
            }
        })
        .await
        .unwrap_or(false);

        removed_pending || deleted_from_file
    }
}

pub enum LevelFileIO<D> {
    Linear(ChunkFileManager<LinearV2File, D>),
    Anvil(ChunkFileManager<AnvilRegion, D>),
    Pump(ChunkFileManager<PumpFile, D>),
}

impl<D: SingleChunkDataSerializer> LevelFileIO<D> {
    pub(crate) async fn sync_regions(
        &self,
        positions: &[Vector2<i32>],
    ) -> Result<(), ChunkWritingError> {
        match self {
            Self::Linear(io) => io.sync_regions(positions).await,
            Self::Anvil(io) => io.sync_regions(positions).await,
            Self::Pump(io) => io.sync_regions(positions).await,
        }
    }

    /// Everything saved so far is on the disk after this.
    pub(crate) async fn sync_changed(&self) -> Result<(), ChunkWritingError> {
        match self {
            Self::Linear(io) => io.sync_changed().await,
            Self::Anvil(io) => io.sync_changed().await,
            Self::Pump(io) => io.sync_changed().await,
        }
    }
}

impl<D> FileIO for LevelFileIO<D>
where
    D: SingleChunkDataSerializer + PathFromLevelFolder,
{
    type Data = Arc<D>;

    async fn fetch_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunk_coords: &'a [Vector2<i32>],
        stream: mpsc::Sender<LoadedData<Self::Data, ChunkReadingError>>,
    ) {
        match self {
            Self::Linear(io) => io.fetch_chunks(folder, chunk_coords, stream).await,
            Self::Anvil(io) => io.fetch_chunks(folder, chunk_coords, stream).await,
            Self::Pump(io) => io.fetch_chunks(folder, chunk_coords, stream).await,
        }
    }

    async fn save_chunks<'a>(
        &'a self,
        folder: &'a LevelFolder,
        chunks_data: Vec<(Vector2<i32>, Self::Data)>,
    ) -> Result<(), ChunkWritingError> {
        match self {
            Self::Linear(io) => io.save_chunks(folder, chunks_data).await,
            Self::Anvil(io) => io.save_chunks(folder, chunks_data).await,
            Self::Pump(io) => io.save_chunks(folder, chunks_data).await,
        }
    }

    async fn flush_due(&self) {
        match self {
            Self::Linear(io) => io.flush_due().await,
            Self::Anvil(io) => io.flush_due().await,
            Self::Pump(io) => io.flush_due().await,
        }
    }

    async fn flush_all(&self) {
        match self {
            Self::Linear(io) => io.flush_all().await,
            Self::Anvil(io) => io.flush_all().await,
            Self::Pump(io) => io.flush_all().await,
        }
    }

    async fn is_chunk_generated(&self, folder: &LevelFolder, coord: Vector2<i32>) -> bool {
        match self {
            Self::Linear(io) => io.is_chunk_generated(folder, coord).await,
            Self::Anvil(io) => io.is_chunk_generated(folder, coord).await,
            Self::Pump(io) => io.is_chunk_generated(folder, coord).await,
        }
    }

    async fn delete_chunk(&self, folder: &LevelFolder, coord: Vector2<i32>) -> bool {
        match self {
            Self::Linear(io) => io.delete_chunk(folder, coord).await,
            Self::Anvil(io) => io.delete_chunk(folder, coord).await,
            Self::Pump(io) => io.delete_chunk(folder, coord).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{ChunkEntityData, ChunkSerializingError, io::Dirtiable};
    use bytes::Bytes;
    use pumpkin_config::chunk::AnvilChunkConfig;
    use std::{ops::Range, path::Path, sync::atomic::AtomicBool};

    fn folder(root: &Path) -> LevelFolder {
        LevelFolder {
            root_folder: root.into(),
            dim_folder: root.into(),
            region_folder: root.join("region"),
            entities_folder: root.join("entities"),
            poi_folder: root.join("poi"),
        }
    }

    fn entity_chunk(x: i32) -> ChunkEntityData {
        ChunkEntityData {
            x,
            z: 0,
            data: Mutex::new(Vec::new()),
            live: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
        }
    }

    struct FallibleChunk {
        chunk: ChunkEntityData,
        fail: AtomicBool,
    }

    impl Dirtiable for FallibleChunk {
        fn is_dirty(&self) -> bool {
            self.chunk.is_dirty()
        }

        fn mark_dirty(&self, flag: bool) {
            self.chunk.mark_dirty(flag);
        }
    }

    impl PathFromLevelFolder for FallibleChunk {
        fn file_path(folder: &LevelFolder, file_name: &str) -> PathBuf {
            ChunkEntityData::file_path(folder, file_name)
        }
    }

    impl SingleChunkDataSerializer for FallibleChunk {
        fn to_bytes(&self) -> Result<Bytes, ChunkSerializingError> {
            if self.fail.load(Ordering::Relaxed) {
                return Err(ChunkSerializingError::ErrorSerializingChunk(
                    pumpkin_nbt::Error::SerdeError("serialization failed".into()),
                ));
            }
            self.chunk.to_bytes()
        }

        fn from_bytes(bytes: &Bytes, pos: Vector2<i32>) -> Result<Self, ChunkReadingError> {
            Ok(Self {
                chunk: ChunkEntityData::from_bytes(bytes, pos)?,
                fail: AtomicBool::new(false),
            })
        }

        fn position(&self) -> (i32, i32) {
            self.chunk.position()
        }
    }

    #[tokio::test]
    async fn writes_after_sync_keep_region_open_until_next_sync() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        let manager =
            ChunkFileManager::<AnvilRegion, ChunkEntityData>::new(AnvilChunkConfig::default());
        let save = |x| {
            manager.save_chunks(
                &folder,
                vec![(Vector2::new(x, 0), Arc::new(entity_chunk(x)))],
            )
        };

        save(0).await.unwrap();
        let flushed = manager.flush_entries(manager.entries(), true).await;
        save(1).await.unwrap();
        manager.close_flushed(flushed);
        assert_eq!(manager.entries().len(), 1);

        let flushed = manager.flush_entries(manager.entries(), true).await;
        assert!(manager.delete_chunk(&folder, Vector2::new(1, 0)).await);
        manager.close_flushed(flushed);
        assert_eq!(manager.entries().len(), 1);

        manager.flush_all().await;
        assert!(manager.entries().is_empty());
    }

    #[tokio::test]
    async fn failed_idle_sync_keeps_region_open_for_retry() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        let mut manager = ChunkFileManager::<LinearV2File, ChunkEntityData>::new(());
        let pos = Vector2::new(0, 0);
        manager
            .save_chunks(&folder, vec![(pos, Arc::new(entity_chunk(0)))])
            .await
            .unwrap();
        // Write the staged chunk, as a periodic flush would once it is due.
        manager.entries()[0].flush(false, false).unwrap();
        manager.created -= REGION_IDLE_TIMEOUT;

        let path = folder.entities_folder.join(LinearV2File::file_name(pos));
        let moved = dir.path().join("moved");
        std::fs::rename(&path, &moved).unwrap();
        manager.flush_due().await;
        assert_eq!(manager.entries().len(), 1);

        std::fs::rename(moved, path).unwrap();
        manager.flush_due().await;
        assert!(manager.entries().is_empty());
    }

    #[tokio::test]
    async fn failed_region_open_retries_unloaded_chunks() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        let entities = &folder.entities_folder;
        std::fs::write(entities, b"not a directory").unwrap();
        let manager =
            ChunkFileManager::<AnvilRegion, ChunkEntityData>::new(AnvilChunkConfig::default());
        let chunk = Arc::new(entity_chunk(0));
        let mut entity = pumpkin_nbt::compound::NbtCompound::new();
        entity.put_string("id", "minecraft:item".into());
        entity.put_int("Age", 123);
        chunk.data.lock().unwrap().push(entity.clone());
        assert!(
            manager
                .save_chunks(&folder, vec![(Vector2::new(0, 0), chunk.clone())])
                .await
                .is_err()
        );
        assert!(chunk.is_dirty());
        drop(chunk);
        std::fs::remove_file(entities).unwrap();
        std::fs::create_dir(entities).unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        manager
            .fetch_chunks(&folder, &[Vector2::new(0, 0)], tx)
            .await;
        let Some(LoadedData::Loaded(chunk)) = rx.recv().await else {
            panic!("pending chunk was not returned");
        };
        assert_eq!(
            std::mem::take(&mut *chunk.data.lock().unwrap()),
            vec![entity.clone()]
        );
        drop(chunk);
        manager.flush_all().await;

        let reopened = AnvilRegion::open(&entities.join("r.0.0.mca"), Vector2::new(0, 0)).unwrap();
        let nbt = AnvilRegion::decode_chunk(reopened.read_chunk(0).unwrap().unwrap()).unwrap();
        let chunk = ChunkEntityData::from_bytes(&nbt, Vector2::new(0, 0)).unwrap();
        assert_eq!(*chunk.data.lock().unwrap(), vec![entity]);
    }

    #[tokio::test]
    async fn serialization_failure_preserves_the_rest_of_the_batch() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        let manager =
            ChunkFileManager::<AnvilRegion, FallibleChunk>::new(AnvilChunkConfig::default());
        let chunks = [false, true].map(|fail| {
            Arc::new(FallibleChunk {
                chunk: entity_chunk(i32::from(fail)),
                fail: AtomicBool::new(fail),
            })
        });
        assert!(
            manager
                .save_chunks(
                    &folder,
                    chunks
                        .iter()
                        .enumerate()
                        .map(|(index, chunk)| (Vector2::new(index as i32, 0), chunk.clone()))
                        .collect(),
                )
                .await
                .is_err()
        );
        let path = folder.entities_folder.join("r.0.0.mca");
        let region = AnvilRegion::open(&path, Vector2::new(0, 0)).unwrap();
        assert!(region.read_chunk(0).unwrap().is_some());
        assert!(chunks[1].is_dirty());
        chunks[1].fail.store(false, Ordering::Relaxed);
        drop(chunks);
        manager.flush_all().await;
        let region = AnvilRegion::open(&path, Vector2::new(0, 0)).unwrap();
        assert!(region.read_chunk(1).unwrap().is_some());
    }

    #[tokio::test]
    async fn chunk_generated_and_deleted_across_lifecycle() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        let manager =
            ChunkFileManager::<AnvilRegion, ChunkEntityData>::new(AnvilChunkConfig::default());
        let pos = Vector2::new(3, 5);
        let other_pos = Vector2::new(4, 5);

        assert!(!manager.is_chunk_generated(&folder, pos).await);
        assert!(!folder.entities_folder.join("r.0.0.mca").exists());
        assert!(!manager.delete_chunk(&folder, pos).await);

        let chunk = Arc::new(ChunkEntityData {
            x: pos.x,
            z: pos.y,
            data: Mutex::new(Vec::new()),
            live: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
        });
        manager
            .save_chunks(&folder, vec![(pos, chunk)])
            .await
            .unwrap();

        assert!(manager.is_chunk_generated(&folder, pos).await);
        assert!(!manager.is_chunk_generated(&folder, other_pos).await);

        assert!(manager.delete_chunk(&folder, pos).await);
        assert!(!manager.is_chunk_generated(&folder, pos).await);
        assert!(!manager.delete_chunk(&folder, pos).await);

        let reopened = AnvilRegion::open(
            &folder.entities_folder.join("r.0.0.mca"),
            Vector2::new(0, 0),
        )
        .unwrap();
        assert!(!reopened.has_chunk(region_chunk_index(pos)));
    }

    /// The disk may still have the header from before the last write.
    fn check_power_loss<R: RegionFile>(header_len: usize, config: &R::Config) {
        let dir = tempfile::TempDir::new().unwrap();
        let region = Vector2::new(0, 0);
        let path = dir.path().join(R::file_name(region));
        let mut file = R::open(&path, region).unwrap();
        let write = |file: &mut R, value: u8| {
            for index in 0..4 {
                let chunk = R::encode_chunk(vec![value; 500].into(), config);
                file.stage_chunk(index, chunk.unwrap_or_else(|_| panic!()));
            }
            file.flush(false).unwrap();
        };
        write(&mut file, 1);
        for value in 1..5 {
            let header = std::fs::read(&path).unwrap()[..header_len].to_vec();
            if value < 4 {
                write(&mut file, value + 1);
            } else {
                file.delete_chunk(2).unwrap();
                file.delete_chunk(3).unwrap();
            }
            let mut on_disk = std::fs::read(&path).unwrap();
            on_disk[..header_len].copy_from_slice(&header);
            let after = dir.path().join("after");
            std::fs::write(&after, on_disk).unwrap();
            let after = R::open(&after, region).unwrap();
            for index in 0..4 {
                let raw = after.read_chunk(index).unwrap().unwrap();
                let chunk = R::decode_chunk(raw).unwrap();
                assert!(chunk == vec![value; 500], "chunk {index} of write {value}");
            }
        }
    }

    /// The table of the file is damaged: chunk 0 points at the data of chunk 1.
    fn check_shared_data<R: RegionFile>(entry: fn(usize) -> Range<usize>, config: &R::Config) {
        let dir = tempfile::TempDir::new().unwrap();
        let region = Vector2::new(0, 0);
        let path = dir.path().join(R::file_name(region));
        let write = |file: &mut R, index: usize, value: u8| {
            let chunk = R::encode_chunk(vec![value; 500].into(), config);
            file.stage_chunk(index, chunk.unwrap_or_else(|_| panic!()));
            file.flush(true).unwrap();
        };
        let mut file = R::open(&path, region).unwrap();
        write(&mut file, 0, 0);
        write(&mut file, 1, 1);
        drop(file);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.copy_within(entry(1), entry(0).start);
        std::fs::write(&path, bytes).unwrap();

        let mut file = R::open(&path, region).unwrap();
        let mut expected = [1; 8];
        for (value, index) in [0, 2, 3, 1, 4, 5, 6, 7].into_iter().enumerate() {
            let value = value as u8 + 10;
            write(&mut file, index, value);
            expected[index] = value;
            for (index, value) in expected.iter().enumerate() {
                if let Some(raw) = file.read_chunk(index).unwrap() {
                    let chunk = R::decode_chunk(raw).unwrap();
                    assert!(chunk == vec![*value; 500], "chunk {index}, not {value}");
                }
            }
        }
    }

    #[test]
    fn data_that_another_chunk_points_at_is_not_overwritten() {
        check_shared_data::<PumpFile>(|index| 256 + 8 * index..264 + 8 * index, &());
        check_shared_data::<AnvilRegion>(
            |index| 4 * index..4 + 4 * index,
            &AnvilChunkConfig::default(),
        );
    }

    #[test]
    fn a_power_loss_keeps_the_chunks_of_the_old_header() {
        check_power_loss::<PumpFile>(33 * 256, &());
        check_power_loss::<AnvilRegion>(2 * 4096, &AnvilChunkConfig::default());
    }

    #[tokio::test]
    async fn a_file_with_lost_chunks_is_copied_before_a_write() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        std::fs::create_dir_all(&folder.entities_folder).unwrap();
        let pos = Vector2::new(0, 0);
        let path = folder.entities_folder.join("r.0.0.pump");
        let mut file = PumpFile::open(&path, pos).unwrap();
        file.stage_chunk(0, PumpFile::encode_chunk(vec![1; 500].into(), &()).unwrap());
        file.flush(true).unwrap();
        drop(file);
        // The entry of the chunk points behind the end of the file.
        let mut damaged = std::fs::read(&path).unwrap();
        damaged[256] = 1;
        std::fs::write(&path, &damaged).unwrap();

        let manager = ChunkFileManager::<PumpFile, ChunkEntityData>::new(());
        for x in 1..3 {
            let chunk = Arc::new(entity_chunk(x));
            let saved = manager.save_chunks(&folder, vec![(Vector2::new(x, 0), chunk)]);
            saved.await.unwrap();
        }
        let copies: Vec<_> = std::fs::read_dir(&folder.entities_folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|copy| *copy != path)
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read(&copies[0]).unwrap(), damaged);
    }

    #[tokio::test]
    async fn a_damaged_linear_file_is_only_copied_when_the_damage_is_replaced() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = folder(dir.path());
        std::fs::create_dir_all(&folder.entities_folder).unwrap();
        let path = folder.entities_folder.join("r.0.0.linear");
        let mut file = LinearV2File::open(&path, Vector2::new(0, 0)).unwrap();
        file.stage_chunk(0, vec![1; 500].into());
        file.flush(true).unwrap();
        drop(file);
        // The stored hash of the first bucket, which holds the chunks from 0 to 15.
        let mut damaged = std::fs::read(&path).unwrap();
        damaged[26 + 128 + 1 + 5] ^= 1;
        std::fs::write(&path, &damaged).unwrap();

        for (x, copies) in [(20, 0), (21, 0), (1, 1), (2, 1)] {
            let manager = ChunkFileManager::<LinearV2File, ChunkEntityData>::new(());
            let chunk = Arc::new(entity_chunk(x));
            let saved = manager.save_chunks(&folder, vec![(Vector2::new(x, 0), chunk)]);
            saved.await.unwrap();
            manager.sync_changed().await.unwrap();
            let files = std::fs::read_dir(&folder.entities_folder).unwrap();
            assert_eq!(files.count(), 1 + copies, "after chunk {x}");
        }
    }

    #[test]
    fn a_region_of_another_version_is_left_alone() {
        let dir = tempfile::TempDir::new().unwrap();
        let region = Vector2::new(0, 0);
        let path = dir.path().join("r.0.0.pump");
        let mut bytes = vec![0; 9000];
        bytes[..8].copy_from_slice(b"PUMP\0\0\0\x02");
        std::fs::write(&path, &bytes).unwrap();
        let error = open_region::<PumpFile>(&path, region).err().unwrap();
        assert!(error.is_unsupported_version());

        let path = dir.path().join("r.0.0.linear");
        let mut file = LinearV2File::open(&path, region).unwrap();
        file.stage_chunk(0, vec![1; 500].into());
        file.flush(true).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[8] = 1;
        std::fs::write(&path, &bytes).unwrap();
        let error = open_region::<LinearV2File>(&path, region).err().unwrap();
        assert!(error.is_unsupported_version());
        assert!(path.exists());
    }
}
