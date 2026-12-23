//! What a region tick spends its time on.

use std::{
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use super::RegionState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Phase {
    Packets,
    Activation,
    Chunks,
    BlockEvents,
    Players,
    Entities,
    Tracker,
    BlockEntities,
    Idle,
}

impl Phase {
    pub const ALL: [Self; 8] = [
        Self::Packets,
        Self::Activation,
        Self::Chunks,
        Self::BlockEvents,
        Self::Players,
        Self::Entities,
        Self::Tracker,
        Self::BlockEntities,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Packets => "player packets",
            Self::Activation => "new chunks and raids",
            Self::Chunks => "scheduled ticks and spawning",
            Self::BlockEvents => "block events",
            Self::Players => "players",
            Self::Entities => "entities",
            Self::Tracker => "entity tracker",
            Self::BlockEntities => "block entities",
            Self::Idle => "nothing",
        }
    }
}

/// The current phase of a region and the average time each one takes, in nanoseconds.
pub(super) struct PhaseTimes {
    current: AtomicU8,
    averages: [AtomicU64; Phase::ALL.len()],
}

impl Default for PhaseTimes {
    fn default() -> Self {
        Self {
            current: AtomicU8::new(Phase::Idle as u8),
            averages: Default::default(),
        }
    }
}

/// Weighted towards the last second.
pub(super) fn add_sample(average: &AtomicU64, duration: Duration) {
    let sample = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
    let old = average.load(Ordering::Relaxed);
    average.store(old - old / 20 + sample / 20, Ordering::Relaxed);
}

/// Measures the phases of one tick, one after another.
pub struct PhaseTimer<'a> {
    region: &'a RegionState,
    phase: Phase,
    since: Instant,
}

impl<'a> PhaseTimer<'a> {
    pub fn start(region: &'a RegionState, phase: Phase) -> Self {
        region.phases.current.store(phase as u8, Ordering::Relaxed);
        Self {
            region,
            phase,
            since: Instant::now(),
        }
    }

    pub fn next(&mut self, phase: Phase) {
        self.finish();
        *self = Self::start(self.region, phase);
    }

    fn finish(&self) {
        if let Some(average) = self.region.phases.averages.get(self.phase as usize) {
            add_sample(average, self.since.elapsed());
        }
        self.region
            .phases
            .current
            .store(Phase::Idle as u8, Ordering::Relaxed);
    }
}

impl Drop for PhaseTimer<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

impl RegionState {
    #[must_use]
    pub fn phase_time(&self, phase: Phase) -> Duration {
        self.phases
            .averages
            .get(phase as usize)
            .map_or(Duration::ZERO, |average| {
                Duration::from_nanos(average.load(Ordering::Relaxed))
            })
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        let current = self.phases.current.load(Ordering::Relaxed);
        Phase::ALL
            .into_iter()
            .find(|phase| *phase as u8 == current)
            .unwrap_or(Phase::Idle)
    }
}
