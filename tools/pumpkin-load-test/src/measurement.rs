use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::report::{Percentiles, TickReport};

/// What a bot notes down from the start of the measurement to its end.
pub struct Measurement {
    pub started: Instant,
    last_tick: Instant,
    tick_intervals: Vec<Duration>,
    clock: Clock,
    last_client_tick: Instant,
    pub client_tick_intervals: Vec<Duration>,
    latencies: Vec<Duration>,
    /// Number and send time of the probes without an answer.
    open_probes: VecDeque<(i32, Instant)>,
    pub chunks: u64,
    pub teleports: u32,
    pub deaths: u32,
    /// Bytes and packets that had arrived before, moves of other players, and bytes that were sent.
    pub before: [u64; 4],
}

/// Counts ticks with the world clock. It only arrives once a second, so the ticks before the first
/// time packet and after the last one are those the bot saw itself.
struct Clock {
    game_time: Option<i64>,
    ticks: i64,
    seen_since: i64,
}

impl Measurement {
    pub const fn new(now: Instant, before: [u64; 4]) -> Self {
        Self {
            started: now,
            last_tick: now,
            tick_intervals: Vec::new(),
            clock: Clock {
                game_time: None,
                ticks: 0,
                seen_since: 0,
            },
            last_client_tick: now,
            client_tick_intervals: Vec::new(),
            latencies: Vec::new(),
            open_probes: VecDeque::new(),
            chunks: 0,
            teleports: 0,
            deaths: 0,
            before,
        }
    }

    pub fn client_ticked(&mut self, now: Instant) {
        self.client_tick_intervals
            .push(now.duration_since(self.last_client_tick));
        self.last_client_tick = now;
    }

    pub fn ticked(&mut self, now: Instant) {
        self.tick_intervals.push(now.duration_since(self.last_tick));
        self.last_tick = now;
        self.clock.seen_since += 1;
    }

    pub fn clock_moved(&mut self, game_time: i64) {
        self.clock.ticks += self
            .clock
            .game_time
            .replace(game_time)
            .map_or(self.clock.seen_since, |before| game_time - before);
        self.clock.seen_since = 0;
    }

    pub fn probe(&mut self, number: i32, now: Instant) {
        self.open_probes.push_back((number, now));
    }

    /// The server answers probes in order, perhaps several at once.
    pub fn answered(&mut self, number: i32, now: Instant) {
        while let Some((_, sent)) = self.open_probes.pop_front_if(|(probe, _)| *probe <= number) {
            self.latencies.push(now.duration_since(sent));
        }
    }

    /// What the server still owes at the end counts for as long as it has been missing: a server
    /// that stopped would otherwise look like the one it was before.
    pub fn ticks(&mut self, now: Instant) -> TickReport {
        let seconds = now.duration_since(self.started).as_secs_f64();
        let ticks = self.tick_intervals.len();
        self.tick_intervals.push(now.duration_since(self.last_tick));
        let unanswered_probes = self.open_probes.len();
        self.answered(i32::MAX, now);
        TickReport {
            tps: ticks as f64 / seconds,
            ticks,
            clock_tps: (self.clock.ticks + self.clock.seen_since) as f64 / seconds,
            tick_interval_ms: Percentiles::by_time(self.tick_intervals.clone()),
            tick_latency_ms: Percentiles::new(self.latencies.clone()),
            unanswered_probes,
            tick_intervals: std::mem::take(&mut self.tick_intervals),
            latencies: std::mem::take(&mut self.latencies),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_stops_keeps_costing_until_the_end() {
        let started = Instant::now();
        let at = |ms: u64| started + Duration::from_millis(ms);
        let mut measurement = Measurement::new(started, [0; 4]);
        for tick in 1..=200 {
            measurement.ticked(at(tick * 50));
            if tick % 20 == 5 {
                measurement.clock_moved(7000 + tick as i64);
            }
        }
        measurement.probe(1, at(9_990));
        measurement.answered(1, at(10_000));
        measurement.probe(2, at(10_120));

        let report = measurement.ticks(at(20_000));
        assert_eq!([report.tps, report.clock_tps], [10.0; 2]);
        assert_eq!(report.tick_interval_ms.p95, 10_000.0);
        assert_eq!(report.tick_latency_ms.max, 9_880.0);
        assert_eq!(report.unanswered_probes, 1);
    }
}
