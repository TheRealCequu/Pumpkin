//! Looks for the highest number of players that the server keeps up with.

/// Stops when the answer is known this well.
const PRECISION: f64 = 0.08;
/// How far beyond the full load the next guess goes, and how far it goes at least and at most.
/// Far too many players take minutes to join.
const BEYOND: f64 = 1.15;
const STEP: std::ops::RangeInclusive<f64> = 1.2..=4.0;
/// Measurements that have to agree on the result.
const CONFIRMATIONS: u32 = 2;
/// Goes down by this share when a number that worked does not work again.
const RETREAT: f64 = 0.85;

pub struct Search {
    max: u32,
    step: u32,
    /// The highest number that worked and the lowest that did not.
    passed: u32,
    failed: Option<u32>,
    confirmed: u32,
    current: u32,
    /// Players a number is rounded to, so that all groups are full.
    group: u32,
}

impl Search {
    pub fn new(start: u32, max: u32, group: u32) -> Self {
        let max = (max / group).max(1) * group;
        Self {
            max,
            step: start,
            passed: 0,
            failed: None,
            confirmed: 0,
            current: 0,
            group,
        }
    }

    /// What to measure next, `None` when the result is clear.
    pub fn next(&mut self) -> Option<u32> {
        let next = match self.failed {
            None if self.passed >= self.max => self.confirm()?,
            None => self.step.min(self.max),
            Some(failed) => {
                let gap = failed - self.passed;
                let close = f64::from(gap) <= f64::from(failed) * PRECISION;
                if gap <= self.group || close {
                    self.confirm()?
                } else {
                    self.passed + gap / 2
                }
            }
        };
        self.current = if next == self.max || next == self.passed {
            next
        } else {
            (next.div_ceil(self.group) * self.group).min(self.max)
        };
        // Rounding must not lead back to a number that is known.
        if Some(self.current) == self.failed {
            self.current = self.confirm()?;
        }
        Some(self.current)
    }

    fn confirm(&self) -> Option<u32> {
        (self.passed > 0 && self.confirmed < CONFIRMATIONS).then_some(self.passed)
    }

    /// `load` is the share of what the server can do that it needed.
    pub fn record(&mut self, passed: bool, load: f64) {
        if passed {
            if self.current == self.passed {
                self.confirmed += 1;
            } else {
                self.passed = self.current;
                self.confirmed = 0;
            }
            let step = (BEYOND / load.max(f64::EPSILON)).clamp(*STEP.start(), *STEP.end());
            self.step = (f64::from(self.current) * step).ceil() as u32;
            return;
        }
        self.failed = Some(self.current);
        self.confirmed = 0;
        if self.current == self.passed {
            let groups = (f64::from(self.current) * RETREAT) as u32 / self.group;
            // Not measured yet, but `next` does that before it is taken for the result.
            self.passed = (groups * self.group).min(self.current - self.group);
        }
    }

    /// More players than `limit` are out of reach for another reason, such as the memory.
    pub fn cap(&mut self, limit: u32) {
        self.max = (limit / self.group * self.group)
            .max(self.passed)
            .max(self.group);
        if self.failed.is_some_and(|failed| failed > self.max) {
            self.failed = Some(self.max + self.group);
        }
    }

    pub const fn result(&self) -> u32 {
        self.passed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(capacity: impl Fn(u32, u32) -> u32, max: u32, group: u32) -> (u32, u32) {
        let mut search = Search::new(25, max, group);
        let mut steps = 0;
        while let Some(players) = search.next() {
            assert!(players > 0 && players <= max && players.is_multiple_of(group));
            let capacity = capacity(players, steps);
            search.record(
                players <= capacity,
                f64::from(players) / f64::from(capacity.max(1)),
            );
            steps += 1;
            assert!(steps < 30, "no end");
        }
        (search.result(), steps)
    }

    #[test]
    fn finds_the_capacity_closely_and_never_above_it() {
        for group in [1, 5] {
            for capacity in [0, 4, 5, 30, 119, 340, 800, 999, 1000, 5000] {
                let (found, steps) = run(|_, _| capacity, 1000, group);
                assert!(found <= capacity, "{found} of {capacity}");
                let wanted = f64::from(capacity.min(1000)) * 0.9 - f64::from(group);
                assert!(f64::from(found) >= wanted, "{found} of {capacity}");
                assert!(steps <= 14, "{steps} steps for {capacity}");
            }
        }
    }

    #[test]
    fn a_lucky_measurement_is_not_the_result() {
        // The first measurements are too good, then the server only takes 200.
        let (found, _) = run(|_, step| if step < 5 { 400 } else { 200 }, 1000, 5);
        assert!(found <= 200 && found > 150, "{found}");
    }
}
