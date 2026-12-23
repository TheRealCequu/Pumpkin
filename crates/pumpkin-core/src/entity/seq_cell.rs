use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering, fence};

use crossbeam::utils::Backoff;
use pumpkin_util::math::{
    boundingbox::BoundingBox, position::BlockPos, vector2::Vector2, vector3::Vector3,
};

/// A value made of parts that each fit a native atomic.
pub trait Parts: Copy {
    type Atomics: Default + Send + Sync;

    fn read(atomics: &Self::Atomics) -> Self;
    fn write(self, atomics: &Self::Atomics);
}

impl Parts for f64 {
    type Atomics = AtomicU64;

    fn read(atomics: &AtomicU64) -> Self {
        Self::from_bits(atomics.load(Ordering::Relaxed))
    }

    fn write(self, atomics: &AtomicU64) {
        atomics.store(self.to_bits(), Ordering::Relaxed);
    }
}

impl Parts for i32 {
    type Atomics = AtomicI32;

    fn read(atomics: &AtomicI32) -> Self {
        atomics.load(Ordering::Relaxed)
    }

    fn write(self, atomics: &AtomicI32) {
        atomics.store(self, Ordering::Relaxed);
    }
}

impl<T: Parts> Parts for Option<T> {
    type Atomics = (AtomicBool, T::Atomics);

    fn read((is_some, value): &Self::Atomics) -> Self {
        is_some.load(Ordering::Relaxed).then(|| T::read(value))
    }

    fn write(self, (is_some, value): &Self::Atomics) {
        is_some.store(self.is_some(), Ordering::Relaxed);
        if let Some(new) = self {
            new.write(value);
        }
    }
}

impl<T: Parts> Parts for Vector2<T> {
    type Atomics = [T::Atomics; 2];

    fn read([x, y]: &Self::Atomics) -> Self {
        Self {
            x: T::read(x),
            y: T::read(y),
        }
    }

    fn write(self, [x, y]: &Self::Atomics) {
        self.x.write(x);
        self.y.write(y);
    }
}

impl<T: Parts> Parts for Vector3<T> {
    type Atomics = [T::Atomics; 3];

    fn read([x, y, z]: &Self::Atomics) -> Self {
        Self::new(T::read(x), T::read(y), T::read(z))
    }

    fn write(self, [x, y, z]: &Self::Atomics) {
        self.x.write(x);
        self.y.write(y);
        self.z.write(z);
    }
}

impl Parts for BlockPos {
    type Atomics = <Vector3<i32> as Parts>::Atomics;

    fn read(atomics: &Self::Atomics) -> Self {
        Self(Vector3::read(atomics))
    }

    fn write(self, atomics: &Self::Atomics) {
        self.0.write(atomics);
    }
}

impl Parts for BoundingBox {
    type Atomics = [<Vector3<f64> as Parts>::Atomics; 2];

    fn read([min, max]: &Self::Atomics) -> Self {
        Self {
            min: Vector3::read(min),
            max: Vector3::read(max),
        }
    }

    fn write(self, [min, max]: &Self::Atomics) {
        self.min.write(min);
        self.max.write(max);
    }
}

/// An `AtomicCell` for values that no native atomic fits.
///
/// Crossbeam guards all such values of the process with the same 67 locks, so that regions with
/// nothing in common slow each other down. This one has a sequence lock of its own.
pub struct SeqCell<T: Parts> {
    /// Odd while a thread writes.
    sequence: AtomicU64,
    value: T::Atomics,
}

impl<T: Parts> SeqCell<T> {
    #[must_use]
    pub fn new(value: T) -> Self {
        let atomics = T::Atomics::default();
        value.write(&atomics);
        Self {
            sequence: AtomicU64::new(0),
            value: atomics,
        }
    }

    #[must_use]
    pub fn load(&self) -> T {
        let backoff = Backoff::new();
        loop {
            let sequence = self.sequence.load(Ordering::Acquire);
            if sequence.is_multiple_of(2) {
                let value = T::read(&self.value);
                // Whoever read a part of a newer value sees its sequence below.
                fence(Ordering::Acquire);
                if self.sequence.load(Ordering::Relaxed) == sequence {
                    return value;
                }
            }
            backoff.snooze();
        }
    }

    pub fn store(&self, value: T) {
        self.edit(|atomics| value.write(atomics));
    }

    /// Stores `value` and returns the previous one.
    pub fn swap(&self, value: T) -> T {
        self.edit(|atomics| {
            let previous = T::read(atomics);
            value.write(atomics);
            previous
        })
    }

    fn edit<R>(&self, edit: impl FnOnce(&T::Atomics) -> R) -> R {
        let backoff = Backoff::new();
        let mut sequence = self.sequence.load(Ordering::Relaxed);
        while !sequence.is_multiple_of(2)
            || self
                .sequence
                .compare_exchange_weak(sequence, sequence + 1, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
        {
            backoff.snooze();
            sequence = self.sequence.load(Ordering::Relaxed);
        }
        // Publishes the odd sequence before any part of the value, see `Self::load`.
        fence(Ordering::Release);
        let result = edit(&self.value);
        self.sequence.store(sequence + 2, Ordering::Release);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_never_see_half_a_value_or_lose_one() {
        const WRITERS: u32 = 3;
        const WRITES: u32 = 50_000;

        let value = |n: u32| {
            BoundingBox::new(
                Vector3::default(),
                Vector3::default().add_raw(f64::from(n), f64::from(n), f64::from(n)),
            )
        };
        let number = |value: BoundingBox| {
            let Vector3 { x, y, z } = value.max;
            assert!(x == y && y == z, "{value:?}");
            x as u32
        };
        let cell = SeqCell::new(value(0));
        let mut seen: Vec<u32> = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..WRITERS)
                .map(|writer| {
                    let cell = &cell;
                    scope.spawn(move || {
                        (1..=WRITES)
                            .map(|n| number(cell.swap(value(writer * WRITES + n))))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            while !writers
                .iter()
                .all(std::thread::ScopedJoinHandle::is_finished)
            {
                number(cell.load());
            }
            writers
                .into_iter()
                .flat_map(|writer| writer.join().unwrap())
                .collect()
        });
        seen.push(number(cell.load()));
        seen.sort_unstable();
        assert!(seen.into_iter().eq(0..=WRITERS * WRITES));
    }
}
