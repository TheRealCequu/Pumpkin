//! Looks for the highest number of players that the server keeps up with.

/// Stops when the answer is known this well.
const PRECISION: f64 = 0.08;
/// How far beyond the full load the next guess goes, and how far it goes at least and at most.
/// Far too many players take minutes to join.
const BEYOND: f64 = 1.15;
const STEP: std::ops::RangeInclusive<f64> = 1.2..=4.0;
/// Measurements that have to agree on the result.
const CONFIRMATIONS: u32 = 2;
/// Failures that make a number too many. A single one can be a hiccup of the machine.
const FAILURES: u32 = 2;
/// Goes down by this share when a number that worked does not work again.
const RETREAT: f64 = 0.85;
/// A server whose numbers jump forever still has to come to an end.
const MOST_STEPS: u32 = 40;

pub struct Search {
    max: u32,
    /// The highest number that is possible for another reason, such as the memory.
    capped: bool,
    step: u32,
    /// The highest number that worked.
    passed: u32,
    confirmed: u32,
    /// Numbers that did not work and how often.
    failed: Vec<(u32, u32)>,
    current: u32,
    steps: u32,
    /// Players a number is rounded to, so that all groups are full.
    group: u32,
}

impl Search {
    pub fn new(start: u32, max: u32, group: u32) -> Self {
        Self {
            max: (max / group).max(1) * group,
            capped: false,
            step: start,
            passed: 0,
            confirmed: 0,
            failed: Vec::new(),
            current: 0,
            steps: 0,
            group,
        }
    }

    /// What to measure next, `None` when the result is clear.
    pub fn next(&mut self) -> Option<u32> {
        self.steps += 1;
        if self.steps > MOST_STEPS {
            return None;
        }
        self.current = match self.lowest_failed() {
            Some((failed, times)) => {
                let gap = failed - self.passed;
                let close = f64::from(gap) <= f64::from(failed) * PRECISION;
                if gap > self.group && !close {
                    let middle = self.passed + gap / 2;
                    // Rounding up could lead back to the failed number.
                    (middle.div_ceil(self.group) * self.group).min(failed - self.group)
                } else if times < FAILURES {
                    failed
                } else {
                    self.confirm()?
                }
            }
            None if self.passed >= self.max => self.confirm()?,
            None => (self.step.div_ceil(self.group) * self.group).min(self.max),
        };
        Some(self.current)
    }

    fn lowest_failed(&self) -> Option<(u32, u32)> {
        let possible = self
            .failed
            .iter()
            .filter(|(players, _)| *players <= self.max);
        possible.min().copied()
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
            // What failed with fewer players was a hiccup.
            self.failed.retain(|(players, _)| *players > self.passed);
            let step = (BEYOND / load.max(f64::EPSILON)).clamp(*STEP.start(), *STEP.end());
            self.step = (f64::from(self.current) * step).ceil() as u32;
            return;
        }
        match self
            .failed
            .iter_mut()
            .find(|(players, _)| *players == self.current)
        {
            Some((_, times)) => *times += 1,
            None => self.failed.push((self.current, 1)),
        }
        if self.current == self.passed {
            self.confirmed = 0;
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
        self.capped = true;
    }

    /// Whether the reason of [`Self::cap`] is what ended the search.
    pub const fn is_capped(&self) -> bool {
        self.capped && self.passed >= self.max
    }

    pub const fn result(&self) -> u32 {
        self.passed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kept: impl Fn(u32, u32) -> bool, load: f64, max: u32, group: u32) -> (u32, u32) {
        let mut search = Search::new(25, max, group);
        let mut steps = 0;
        while let Some(players) = search.next() {
            assert!(players > 0 && players <= max && players.is_multiple_of(group));
            search.record(kept(players, steps), f64::from(players) / load);
            steps += 1;
        }
        (search.result(), steps)
    }

    #[test]
    fn finds_the_capacity_closely_and_never_above_it() {
        for group in [1, 5] {
            for capacity in [0, 4, 5, 30, 119, 340, 800, 999, 1000, 5000] {
                let kept = |players, _| players <= capacity;
                let (found, steps) = run(kept, f64::from(capacity.max(1)), 1000, group);
                assert!(found <= capacity, "{found} of {capacity}");
                let wanted = f64::from(capacity.min(1000)) * 0.9 - f64::from(group);
                assert!(f64::from(found) >= wanted, "{found} of {capacity}");
                assert!(steps <= 14, "{steps} steps for {capacity}");
            }
        }
    }

    #[test]
    fn neither_luck_nor_a_hiccup_is_the_result() {
        // The first measurements are too good, then the server only takes 200.
        let kept = |players, step| players <= if step < 5 { 400 } else { 200 };
        let (found, _) = run(kept, 400.0, 1000, 5);
        assert!(found <= 200 && found > 150, "{found}");
        // One measurement goes wrong.
        for hiccup in 0..12 {
            let kept = |players, step| players <= 200 && step != hiccup;
            let (found, _) = run(kept, 200.0, 1000, 5);
            assert!((165..=200).contains(&found), "{found} with step {hiccup}");
        }
    }
}
