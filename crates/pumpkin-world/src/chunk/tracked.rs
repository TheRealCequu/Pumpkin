use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{
    LockResult, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
    TryLockError, TryLockResult,
};

/// What a tracked lock held at one moment. Two equal versions mean the same content.
pub type Version = u64;

/// Versions one lock has before it runs into those of the next one.
const VERSIONS_PER_LOCK: u64 = 1 << 32;

struct Counter(AtomicU64);

impl Counter {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(AtomicU64::new(
            NEXT.fetch_add(1, Ordering::Relaxed)
                .wrapping_mul(VERSIONS_PER_LOCK),
        ))
    }

    fn get(&self) -> Version {
        self.0.load(Ordering::Acquire)
    }

    /// Called with the lock held and before the first change. A reader of the new version then
    /// waits for the lock and sees every change of this holder.
    fn advance(&self, changed: &mut bool) {
        if !*changed {
            *changed = true;
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// A `Mutex` with a version that moves on whenever the content is borrowed mutably.
///
/// Read [`Self::version`] before the content. A copy of the content is still current as long as
/// the version is the same.
pub struct TrackedMutex<T> {
    lock: Mutex<T>,
    version: Counter,
}

/// A `RwLock` that keeps a version like [`TrackedMutex`].
pub struct TrackedRwLock<T> {
    lock: RwLock<T>,
    version: Counter,
}

pub struct TrackedGuard<'a, G> {
    guard: G,
    version: &'a Counter,
    changed: bool,
}

pub type TrackedMutexGuard<'a, T> = TrackedGuard<'a, MutexGuard<'a, T>>;
pub type TrackedWriteGuard<'a, T> = TrackedGuard<'a, RwLockWriteGuard<'a, T>>;

impl<'a, G> TrackedGuard<'a, G> {
    fn track(guard: LockResult<G>, version: &'a Counter) -> LockResult<Self> {
        let track = |guard| Self {
            guard,
            version,
            changed: false,
        };
        guard
            .map(track)
            .map_err(|error| PoisonError::new(track(error.into_inner())))
    }
}

impl<G: Deref> Deref for TrackedGuard<'_, G> {
    type Target = G::Target;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl<G: DerefMut> DerefMut for TrackedGuard<'_, G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.version.advance(&mut self.changed);
        &mut self.guard
    }
}

impl<T> TrackedMutex<T> {
    #[must_use]
    pub fn new(value: T) -> Self {
        Self {
            lock: Mutex::new(value),
            version: Counter::new(),
        }
    }

    pub fn lock(&self) -> LockResult<TrackedMutexGuard<'_, T>> {
        TrackedGuard::track(self.lock.lock(), &self.version)
    }

    pub fn try_lock(&self) -> TryLockResult<TrackedMutexGuard<'_, T>> {
        match self.lock.try_lock() {
            Err(TryLockError::WouldBlock) => Err(TryLockError::WouldBlock),
            Err(TryLockError::Poisoned(error)) => {
                Ok(TrackedGuard::track(Err(error), &self.version)?)
            }
            Ok(guard) => Ok(TrackedGuard::track(Ok(guard), &self.version)?),
        }
    }

    pub fn into_inner(self) -> LockResult<T> {
        self.lock.into_inner()
    }

    pub fn version(&self) -> Version {
        self.version.get()
    }
}

impl<T> TrackedRwLock<T> {
    #[must_use]
    pub fn new(value: T) -> Self {
        Self {
            lock: RwLock::new(value),
            version: Counter::new(),
        }
    }

    pub fn read(&self) -> LockResult<RwLockReadGuard<'_, T>> {
        self.lock.read()
    }

    pub fn write(&self) -> LockResult<TrackedWriteGuard<'_, T>> {
        TrackedGuard::track(self.lock.write(), &self.version)
    }

    pub fn into_inner(self) -> LockResult<T> {
        self.lock.into_inner()
    }

    pub fn version(&self) -> Version {
        self.version.get()
    }
}

impl<T: Default> Default for TrackedMutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: fmt::Debug> fmt::Debug for TrackedMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.lock.fmt(f)
    }
}
