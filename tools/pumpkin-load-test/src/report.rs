use std::time::Duration;

use serde::Serialize;

#[derive(Serialize)]
pub struct Summary {
    pub seconds: f64,
    /// Until all bots were in the game.
    pub join_seconds: f64,
    pub bots: usize,
    pub disconnected: usize,
    /// Over the bots that measure, one value each.
    pub tps: Spread,
    /// Over the time of all bots that measure.
    pub tick_interval_ms: Percentiles,
    /// Over the probes of all bots that measure.
    pub tick_latency_ms: Percentiles,
    /// Over the bots that stayed, one value each. Below 20 the bot process was starved.
    pub client_tps: Spread,
    /// Over the time of all bots. Far from 50 the bot process was starved.
    pub client_tick_interval_ms: Percentiles,
    /// Of all bots together, on the wire.
    pub received_bytes_per_second: f64,
    pub received_packets_per_second: f64,
    pub received_moves_per_second: f64,
    pub sent_bytes_per_second: f64,
    pub per_bot: Vec<BotReport>,
}

impl Summary {
    pub fn new(seconds: f64, join_seconds: f64, reports: Vec<BotReport>) -> Self {
        let ticks: Vec<_> = reports
            .iter()
            .filter_map(|bot| bot.ticks.as_ref())
            .collect();
        let tps: Vec<f64> = ticks.iter().map(|ticks| ticks.tps).collect();
        let client_tps: Vec<f64> = reports.iter().filter_map(|bot| bot.client_tps).collect();
        let intervals = ticks.iter().flat_map(|ticks| &ticks.tick_intervals);
        let latencies = ticks.iter().flat_map(|ticks| &ticks.latencies);
        let client_intervals = reports.iter().flat_map(|bot| &bot.client_tick_intervals);
        let per_second =
            |count: fn(&BotReport) -> u64| reports.iter().map(count).sum::<u64>() as f64 / seconds;
        Self {
            seconds,
            join_seconds,
            bots: reports.len(),
            disconnected: reports
                .iter()
                .filter(|report| report.disconnect.is_some())
                .count(),
            tps: Spread::new(&tps),
            tick_interval_ms: Percentiles::by_time(intervals.copied().collect()),
            tick_latency_ms: Percentiles::new(latencies.copied().collect()),
            client_tps: Spread::new(&client_tps),
            client_tick_interval_ms: Percentiles::by_time(client_intervals.copied().collect()),
            received_bytes_per_second: per_second(|report| report.received_bytes),
            received_packets_per_second: per_second(|report| report.received_packets),
            received_moves_per_second: per_second(|report| report.received_moves),
            sent_bytes_per_second: per_second(|report| report.sent_bytes),
            per_bot: reports,
        }
    }
}

#[derive(Default, Serialize)]
pub struct BotReport {
    #[serde(skip)]
    pub index: u64,
    pub name: String,
    /// Why the connection ended before the measurement did.
    pub disconnect: Option<String>,
    /// Where the bot stood at the end.
    pub position: [f64; 3],
    #[serde(flatten)]
    pub ticks: Option<TickReport>,
    /// Ticks the bot itself ran per second. `None` if it lost the connection.
    pub client_tps: Option<f64>,
    /// Chunks the bot had got around its place before the measurement.
    pub view_chunks: u64,
    /// Chunks that arrived during the measurement.
    pub chunks: u64,
    pub teleports: u32,
    pub deaths: u32,
    pub received_bytes: u64,
    pub received_packets: u64,
    /// Steps of the other players in view.
    pub received_moves: u64,
    pub sent_bytes: u64,
    #[serde(skip)]
    pub client_tick_intervals: Vec<Duration>,
}

/// What a bot that measures saw of the server's ticks. A lost connection means no more ticks.
#[derive(Serialize)]
pub struct TickReport {
    /// Ticks of this player per second. Catch-up ticks that follow each other faster than the
    /// bot acts count as one.
    pub tps: f64,
    pub ticks: usize,
    pub tick_interval_ms: Percentiles,
    /// Round trip of a request sent at any point of a tick and answered by the player's next one.
    pub tick_latency_ms: Percentiles,
    pub unanswered_probes: usize,
    /// The same from the time packets, which count every tick. On Phynix that is the tick of the
    /// world, not the one of this player.
    pub clock_tps: f64,
    #[serde(skip)]
    pub tick_intervals: Vec<Duration>,
    #[serde(skip)]
    pub latencies: Vec<Duration>,
}

#[derive(Default, Serialize)]
pub struct Spread {
    pub min: f64,
    pub mean: f64,
    pub max: f64,
}

impl Spread {
    fn new(values: &[f64]) -> Self {
        Self {
            min: values.iter().copied().reduce(f64::min).unwrap_or_default(),
            mean: values.iter().sum::<f64>() / values.len().max(1) as f64,
            max: values.iter().copied().reduce(f64::max).unwrap_or_default(),
        }
    }
}

#[derive(Default, Serialize)]
pub struct Percentiles {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub samples: usize,
}

impl Percentiles {
    pub fn new(samples: Vec<Duration>) -> Self {
        Self::weighted(samples, |_| 1.0)
    }

    /// For samples that follow each other: 95 % of the time belongs to samples up to `p95`. One
    /// tick of a second is as much of it as twenty normal ones.
    pub fn by_time(samples: Vec<Duration>) -> Self {
        Self::weighted(samples, Duration::as_secs_f64)
    }

    fn weighted(mut samples: Vec<Duration>, weight: fn(&Duration) -> f64) -> Self {
        samples.sort_unstable();
        let total: f64 = samples.iter().map(weight).sum();
        let at = |share: f64| {
            let mut passed = 0.0;
            samples
                .iter()
                .find(|sample| {
                    passed += weight(sample);
                    passed > total * share
                })
                .or(samples.last())
                .map_or(0.0, |sample| sample.as_secs_f64() * 1000.0)
        };
        Self {
            p50: at(0.5),
            p95: at(0.95),
            p99: at(0.99),
            max: at(1.0),
            samples: samples.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_region_counts_as_much_as_the_others() {
        let ticks = |count, ms| vec![Duration::from_millis(ms); count];
        // One of ten players at 2 TPS for a minute, the others at 20.
        let samples = [ticks(9 * 1200, 50), ticks(120, 500)].concat();
        let percentiles = Percentiles::by_time(samples);
        assert_eq!([percentiles.p50, percentiles.p95], [50.0, 500.0]);
    }
}
