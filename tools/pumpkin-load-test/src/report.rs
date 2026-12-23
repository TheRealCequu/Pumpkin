use std::time::Duration;

use serde::Serialize;

#[derive(Serialize)]
pub struct Summary {
    pub seconds: f64,
    pub bots: usize,
    pub disconnected: usize,
    /// Over the bots, one value each.
    pub tps: Spread,
    /// Over the samples of all bots.
    pub tick_interval_ms: Percentiles,
    pub tick_latency_ms: Percentiles,
    pub per_bot: Vec<BotReport>,
}

impl Summary {
    pub fn new(seconds: f64, reports: Vec<BotReport>) -> Self {
        let tps: Vec<f64> = reports.iter().map(|report| report.tps).collect();
        let intervals = reports.iter().flat_map(|report| &report.tick_intervals);
        let latencies = reports.iter().flat_map(|report| &report.latencies);
        Self {
            seconds,
            bots: reports.len(),
            disconnected: reports
                .iter()
                .filter(|report| report.disconnect.is_some())
                .count(),
            tps: Spread::new(&tps),
            tick_interval_ms: Percentiles::new(intervals.copied().collect()),
            tick_latency_ms: Percentiles::new(latencies.copied().collect()),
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
    /// Ticks of this player per second, from the answers to the tick pings.
    pub tps: f64,
    pub ticks: usize,
    pub tick_interval_ms: Percentiles,
    /// Round trip of a request sent at any point of a tick and answered by the player's next one.
    pub tick_latency_ms: Percentiles,
    pub unanswered_probes: usize,
    /// Advance of the world clock in the time packets, which is not tied to this player's tick.
    pub clock_tps: Option<f64>,
    /// Ticks the bot itself ran per second. Below 20 the bot process was starved.
    pub client_tps: f64,
    pub chunks: u64,
    pub teleports: u32,
    pub deaths: u32,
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
    pub fn new(mut samples: Vec<Duration>) -> Self {
        samples.sort_unstable();
        let at = |percent: usize| {
            samples
                .get(samples.len() * percent / 100)
                .or(samples.last())
                .map_or(0.0, |sample| sample.as_secs_f64() * 1000.0)
        };
        Self {
            p50: at(50),
            p95: at(95),
            p99: at(99),
            max: at(100),
            samples: samples.len(),
        }
    }
}
