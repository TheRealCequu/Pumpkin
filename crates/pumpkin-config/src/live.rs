use std::fmt;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, PoisonError};

/// A value that can be replaced while others read it, and that reads like the value itself.
///
/// `config.networking.java.motd` works on a `Live<AdvancedConfiguration>` as on the plain struct,
/// and costs one load of a pointer more. A replaced value stays in memory until the `Live` is
/// dropped, so a reference that was taken before a change stays valid and keeps the old value.
/// That suits settings, which people change by hand. It doesn't suit values that change all the
/// time.
pub struct Live<T> {
    /// The newest of `versions`.
    current: AtomicPtr<T>,
    /// Every value there ever was. They come from [`Box::into_raw`], and only `drop` frees them.
    versions: Mutex<Vec<NonNull<T>>>,
}

// SAFETY: a `Live` owns its values like a `Vec<T>` does, the raw pointers only take the automatic
// implementation away. Sending it sends the values.
unsafe impl<T: Send> Send for Live<T> {}
// SAFETY: a shared `Live` hands out `&T` on every thread, which needs `T: Sync`, and `store` takes
// a value from one thread that another one may drop, which needs `T: Send`.
unsafe impl<T: Send + Sync> Sync for Live<T> {}

impl<T> Live<T> {
    /// Starts with this value.
    #[must_use]
    pub fn new(value: T) -> Self {
        let value = NonNull::from(Box::leak(Box::new(value)));
        Self {
            current: AtomicPtr::new(value.as_ptr()),
            versions: Mutex::new(vec![value]),
        }
    }

    /// Replaces the value. Reads that start from now on see the new one.
    pub fn store(&self, value: T) {
        let value = NonNull::from(Box::leak(Box::new(value)));
        // The lock also puts the stores in order: the last one in the list is the current one.
        let mut versions = self.versions.lock().unwrap_or_else(PoisonError::into_inner);
        versions.push(value);
        // `Release` pairs with the `Acquire` in `deref`: who sees the pointer sees the value.
        self.current.store(value.as_ptr(), Ordering::Release);
    }
}

impl<T> Deref for Live<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: `current` always points to a value from `versions`. Nothing changes such a value
        // or gives it away, and it is only freed in `drop`, which needs the `Live` for itself and so
        // can't run while the returned reference, which borrows the `Live`, is in use.
        unsafe { &*self.current.load(Ordering::Acquire) }
    }
}

impl<T> Drop for Live<T> {
    fn drop(&mut self) {
        let versions = self
            .versions
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        for version in versions.drain(..) {
            // SAFETY: every pointer in the list comes from a leaked box and is in there once.
            drop(unsafe { Box::from_raw(version.as_ptr()) });
        }
    }
}

impl<T> From<T> for Live<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: Default> Default for Live<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: fmt::Debug> fmt::Debug for Live<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::Live;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn readers_keep_their_value_and_nothing_is_freed_twice_or_never() {
        struct Counted {
            text: String,
            copy: String,
            dropped: Arc<AtomicUsize>,
        }
        impl Drop for Counted {
            fn drop(&mut self) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let value = |number: usize| Counted {
            text: number.to_string(),
            copy: number.to_string(),
            dropped: dropped.clone(),
        };

        let live = Live::new(value(0));
        let first: &Counted = &live;
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let mut last = 0;
                    while last < 1000 {
                        let now: &Counted = &live;
                        assert_eq!(now.text, now.copy);
                        let number = now.text.parse().unwrap();
                        assert!(number >= last, "went back from {last} to {number}");
                        last = number;
                    }
                });
            }
            scope.spawn(|| (1..=1000).for_each(|number| live.store(value(number))));
        });

        assert_eq!(
            first.text, "0",
            "a value was freed or changed under a reader"
        );
        assert_eq!(live.text, "1000");
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        drop(live);
        assert_eq!(dropped.load(Ordering::Relaxed), 1001);
    }
}
