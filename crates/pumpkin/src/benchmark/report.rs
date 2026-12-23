//! What a measurement found, and the words for it.

use std::time::Duration;

use pumpkin_util::text::{TextComponent, flame::SPARK};
use serde::Serialize;

use super::{
    machine::{CpuUse, round},
    server::ServerReport,
    session::SessionOptions,
};

/// 20 TPS with the inaccuracy of a short measurement.
const KEPT: f64 = 0.975;
/// When the simulated players run less than this share of their ticks, they had too little CPU time
/// themselves.
const CLIENT_TICKS: f64 = 0.95;
/// The share of the cores in use from which on the whole CPU is the limit.
const CPU_FULL: f64 = 0.85;
/// The share of its time that a tick takes from which on it is the limit.
const THREAD_FULL: f64 = 0.8;

/// How the players are spread over the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Spread {
    /// Groups of five that are far away from each other
    Groups,
    /// Everybody in one place
    Together,
    /// Everybody far away from everybody else
    Alone,
}

impl Spread {
    /// Players of one place.
    pub const fn group(self) -> u32 {
        match self {
            Self::Groups => 5,
            Self::Together => u32::MAX,
            Self::Alone => 1,
        }
    }

    /// Blocks around the middle of a place where its players walk.
    pub const fn radius(self) -> i32 {
        match self {
            Self::Together => 48,
            Self::Groups | Self::Alone => 32,
        }
    }

    pub const fn words(self) -> &'static str {
        match self {
            Self::Groups => "spread over the map in groups of 5",
            Self::Together => "in one place",
            Self::Alone => "spread over the map, everybody alone",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Every region with players and the server tick had full speed.
    Kept,
    TooSlow,
    /// The simulated players had no CPU time left.
    PlayersStarved,
    /// The measurement could not be finished.
    Broken(String),
}

/// The length of ticks in milliseconds.
#[derive(Clone, Default, Serialize)]
pub struct Numbers {
    pub tps: f64,
    pub mspt_median: f64,
    pub mspt_95: f64,
    pub mspt_99: f64,
    pub mspt_max: f64,
}

#[derive(Clone, Serialize)]
pub struct Region {
    pub x: i32,
    pub z: i32,
    pub chunks: usize,
    pub players: usize,
    pub entities: usize,
    #[serde(flatten)]
    pub numbers: Numbers,
}

/// What all simulated players tried while the measurement ran.
#[derive(Clone, Copy, Serialize)]
pub struct Actions {
    pub blocks_placed_and_broken: u64,
    pub chests_opened: u64,
    pub hits: u64,
    pub messages: u64,
    /// Since the test server started.
    pub deaths: u64,
}

/// One measurement with a fixed number of players.
#[derive(Clone, Serialize)]
pub struct Step {
    pub players: u32,
    pub verdict: Verdict,
    pub warm_up_seconds: f64,
    pub measured_seconds: f64,
    /// Share of the time for a tick that the busiest region or the server tick needed.
    pub busiest_thread: f64,
    pub server_tick: Numbers,
    /// Share of the time in which the region threads worked, 0 when regions are off.
    pub region_threads: f64,
    /// The ticks of all regions with players together. `tps` is the one of the slowest.
    pub all_regions: Numbers,
    /// The slowest first.
    pub regions: Vec<Region>,
    pub regions_without_players: usize,
    pub entities: usize,
    pub loaded_chunks: usize,
    pub cpu: Option<CpuUse>,
    pub server_memory_mb: u64,
    pub simulated_players_memory_mb: u64,
    pub sent_kilobytes_per_second_and_player: f64,
    /// As many as the TPS, at most 20, when the simulated players had enough CPU time.
    pub client_ticks_per_second: f64,
    pub ping_ms_median: f64,
    pub ping_ms_99: f64,
    pub actions: Actions,
}

/// What can be seen without asking the server.
pub struct Outside {
    pub cpu: CpuUse,
    pub warm_up_seconds: f64,
    pub server_memory: u64,
    pub players_memory: u64,
    pub kilobytes_per_second_and_player: f64,
    pub client_ticks_per_second: f64,
    pub pings: Vec<Duration>,
    pub actions: Actions,
}

fn percentile(sorted: &[f64], share: f64) -> f64 {
    let index = (sorted.len() as f64 * share).ceil() as usize;
    sorted
        .get(index.saturating_sub(1))
        .copied()
        .map_or(0.0, round)
}

impl Numbers {
    fn new(tps: f64, microseconds: impl Iterator<Item = u32>) -> Self {
        let mut lengths: Vec<_> = microseconds
            .map(|length| f64::from(length) / 1000.0)
            .collect();
        lengths.sort_unstable_by(f64::total_cmp);
        Self {
            tps: round(tps),
            mspt_median: percentile(&lengths, 0.5),
            mspt_95: percentile(&lengths, 0.95),
            mspt_99: percentile(&lengths, 0.99),
            mspt_max: percentile(&lengths, 1.0),
        }
    }
}

impl Step {
    pub const fn empty(players: u32) -> Self {
        const NOTHING: Numbers = Numbers {
            tps: 0.0,
            mspt_median: 0.0,
            mspt_95: 0.0,
            mspt_99: 0.0,
            mspt_max: 0.0,
        };
        Self {
            players,
            verdict: Verdict::TooSlow,
            warm_up_seconds: 0.0,
            measured_seconds: 0.0,
            busiest_thread: 0.0,
            region_threads: 0.0,
            server_tick: NOTHING,
            all_regions: NOTHING,
            regions: Vec::new(),
            regions_without_players: 0,
            entities: 0,
            loaded_chunks: 0,
            cpu: None,
            server_memory_mb: 0,
            simulated_players_memory_mb: 0,
            sent_kilobytes_per_second_and_player: 0.0,
            client_ticks_per_second: 0.0,
            ping_ms_median: 0.0,
            ping_ms_99: 0.0,
            actions: Actions {
                blocks_placed_and_broken: 0,
                chests_opened: 0,
                hits: 0,
                messages: 0,
                deaths: 0,
            },
        }
    }

    pub fn new(
        options: &SessionOptions,
        players: u32,
        report: ServerReport,
        outside: Outside,
    ) -> Self {
        let seconds = report.seconds;
        let (with_players, others): (Vec<_>, Vec<_>) = report
            .regions
            .into_iter()
            .partition(|region| region.players > 0);
        let region_threads = with_players
            .iter()
            .chain(&others)
            .map(|region| region.ticks.busy())
            .sum::<f64>()
            / report.region_threads as f64;
        let slowest = with_players
            .iter()
            .map(|region| region.ticks.tps())
            .fold(report.server_tick.tps(), f64::min);
        let busiest = with_players
            .iter()
            .map(|region| region.ticks.busy())
            .fold(report.server_tick.busy(), f64::max);
        let all_regions = Numbers::new(
            with_players
                .iter()
                .map(|region| region.ticks.tps())
                .reduce(f64::min)
                .unwrap_or_default(),
            with_players
                .iter()
                .flat_map(|region| region.ticks.microseconds.iter().copied()),
        );
        let mut regions: Vec<_> = with_players
            .into_iter()
            .map(|region| Region {
                x: region.x,
                z: region.z,
                chunks: region.chunks,
                players: region.players,
                entities: region.entities,
                numbers: Numbers::new(region.ticks.tps(), region.ticks.microseconds.into_iter()),
            })
            .collect();
        regions.sort_by(|a, b| {
            let by_tps = a.numbers.tps.total_cmp(&b.numbers.tps);
            by_tps.then(b.numbers.mspt_95.total_cmp(&a.numbers.mspt_95))
        });
        let verdict = if slowest < options.target_tps * KEPT {
            Verdict::TooSlow
        } else if outside.client_ticks_per_second < options.target_tps.min(20.0) * CLIENT_TICKS {
            Verdict::PlayersStarved
        } else {
            Verdict::Kept
        };
        let mut pings: Vec<_> = outside
            .pings
            .iter()
            .map(|ping| ping.as_secs_f64() * 1000.0)
            .collect();
        pings.sort_unstable_by(f64::total_cmp);
        Self {
            players,
            verdict,
            warm_up_seconds: round(outside.warm_up_seconds),
            measured_seconds: round(seconds),
            busiest_thread: round(busiest),
            region_threads: round(region_threads),
            server_tick: Numbers::new(
                report.server_tick.tps(),
                report.server_tick.microseconds.into_iter(),
            ),
            all_regions,
            regions,
            regions_without_players: others.len(),
            entities: report.entities,
            loaded_chunks: report.loaded_chunks,
            cpu: Some(outside.cpu),
            server_memory_mb: outside.server_memory >> 20,
            simulated_players_memory_mb: outside.players_memory >> 20,
            sent_kilobytes_per_second_and_player: round(outside.kilobytes_per_second_and_player),
            client_ticks_per_second: round(outside.client_ticks_per_second),
            ping_ms_median: percentile(&pings, 0.5),
            ping_ms_99: percentile(&pings, 0.99),
            actions: outside.actions,
        }
    }

    pub const fn is_finished(&self) -> bool {
        !matches!(self.verdict, Verdict::Broken(_))
    }

    pub fn is_kept(&self) -> bool {
        self.verdict == Verdict::Kept
    }

    /// TPS and MSPT of the slowest place, which is the server tick when there are no regions.
    pub const fn slowest(&self) -> &Numbers {
        match self.regions.as_slice() {
            // At the same speed the region is the interesting one.
            [first, ..] if first.numbers.tps * KEPT <= self.server_tick.tps => &first.numbers,
            _ => &self.server_tick,
        }
    }

    /// Share of all cores in use, by whoever.
    fn cpu_share(&self) -> f64 {
        self.cpu.as_ref().map_or(0.0, |cpu| {
            let others = [
                cpu.other_programs,
                cpu.taken_by_host,
                cpu.held_back_by_limit,
            ];
            let others: f64 = others.into_iter().flatten().sum();
            (cpu.server + cpu.simulated_players + others) / cpu.cores
        })
    }

    pub fn load(&self) -> f64 {
        self.busiest_thread
            .max(self.region_threads)
            .max(self.cpu_share())
    }

    pub fn line(&self) -> TextComponent {
        let line = text(match self.verdict {
            Verdict::Kept => "  Kept: ",
            Verdict::TooSlow => "  Too slow: ",
            Verdict::PlayersStarved | Verdict::Broken(_) => "  Too much: ",
        })
        .add_child(number(self.players))
        .add_child(text(" players"));
        if let Verdict::Broken(reason) = &self.verdict {
            return line.add_child(TextComponent::text(format!(", {reason}")));
        }
        let slowest = self.slowest();
        let line = line
            .add_child(text(", "))
            .add_child(number(format!("{:.1}", slowest.tps)))
            .add_child(text(" TPS, "))
            .add_child(number(format!("{:.1}", slowest.mspt_median)))
            .add_child(text(" ms per tick (95%: "))
            .add_child(number(format!("{:.1}", slowest.mspt_95)))
            .add_child(text(" ms)"));
        match &self.cpu {
            Some(cpu) => line
                .add_child(text(", "))
                .add_child(number(format!("{:.1}", cpu.server)))
                .add_child(text(" of "))
                .add_child(number(cpu.cores))
                .add_child(text(" cores")),
            None => line,
        }
    }
}

/// Why there can't be more players.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Cpu,
    /// The tick of a single region takes too long while cores are idle.
    OneRegion,
    /// The same without regions.
    ServerTick,
    /// All region threads are full, but there are cores left.
    RegionThreads,
    Memory,
    /// The highest number that was allowed is no problem.
    NotReached,
    Unknown,
}

impl Limit {
    /// From the measurement that was too much.
    pub fn of(step: &Step) -> Self {
        if step.cpu_share() >= CPU_FULL {
            Self::Cpu
        } else if step.region_threads >= CPU_FULL {
            Self::RegionThreads
        } else if step.busiest_thread >= THREAD_FULL {
            if step.regions.is_empty() {
                Self::ServerTick
            } else {
                Self::OneRegion
            }
        } else {
            Self::Unknown
        }
    }

    const fn words(self, spread: Spread) -> &'static str {
        match (self, spread) {
            (Self::Cpu, _) => "The limit is the CPU.",
            (Self::OneRegion, Spread::Together) => {
                "The limit is how fast a single region ticks: players in one place share a region, and it can't use all CPU cores."
            }
            (Self::OneRegion, _) => {
                "The limit is how fast a single region ticks, it can't use all CPU cores."
            }
            (Self::ServerTick, _) => {
                "The limit is how fast the server ticks. Without regions it can't use all CPU cores."
            }
            (Self::RegionThreads, _) => {
                "The limit is the CPU: all region threads are busy. If CPU cores are left, more threads in the settings can help."
            }
            (Self::Memory, _) => "The limit is the memory.",
            (Self::NotReached, _) => "It would keep more, that was the highest number tried.",
            (Self::Unknown, _) => "What the limit is could not be seen.",
        }
    }
}

/// Everything about one spread.
#[derive(Serialize)]
pub struct Run {
    pub spread: Spread,
    /// The highest number of players at full speed, `None` when the number was given.
    pub keeps: Option<u32>,
    pub limit: Option<Limit>,
    pub steps: Vec<Step>,
}

/// The sentences for people.
pub fn summary(runs: &[Run], tps: f64) -> Vec<TextComponent> {
    let mut sentences = Vec::new();
    let found: Vec<_> = runs
        .iter()
        .filter_map(|run| Some((run, run.keeps?)))
        .collect();
    if let Some((first, rest)) = found.split_first() {
        let mut sentence = text("This server keeps ")
            .add_child(number(tps))
            .add_child(text(" TPS with "));
        sentence = players(sentence, first.1, true)
            .add_child(TextComponent::text(format!(" {}", first.0.spread.words())));
        for (run, count) in rest {
            sentence = players(sentence.add_child(text(", or ")), *count, false)
                .add_child(TextComponent::text(format!(" {}", run.spread.words())));
        }
        sentences.push(sentence.add_child(text(".")));
        let limits: Vec<_> = found
            .iter()
            .filter_map(|(run, _)| Some((run.spread, run.limit?)))
            .collect();
        let same = limits.iter().all(|limit| limit.1 == limits[0].1);
        for (spread, limit) in &limits[..if same {
            limits.len().min(1)
        } else {
            limits.len()
        }] {
            let sentence = if same {
                TextComponent::text(limit.words(*spread))
            } else {
                TextComponent::text(format!(
                    "Players {}: {}",
                    spread.words(),
                    limit.words(*spread)
                ))
            };
            sentences.push(sentence);
        }
    }
    for run in runs.iter().filter(|run| run.keeps.is_none()) {
        let Some(step) = run.steps.first() else {
            continue;
        };
        let finished: Vec<_> = run.steps.iter().filter(|step| step.is_finished()).collect();
        if let (Verdict::Broken(reason), true) = (&step.verdict, finished.is_empty()) {
            let reason = reason.lines().next().unwrap_or_default();
            sentences.push(TextComponent::text(format!(
                "Players {} could not be measured: {reason}.",
                run.spread.words()
            )));
            continue;
        }
        let kept = finished.iter().filter(|step| step.is_kept()).count();
        let start = if kept == finished.len() {
            "This server keeps "
        } else if kept == 0 {
            "This server does not keep "
        } else {
            "This server only sometimes keeps "
        };
        sentences.push(
            text(start)
                .add_child(number(tps))
                .add_child(text(" TPS with "))
                .add_child(number(step.players))
                .add_child(TextComponent::text(format!(
                    " players {}.",
                    run.spread.words()
                ))),
        );
    }
    sentences
}

fn players(sentence: TextComponent, count: u32, with_noun: bool) -> TextComponent {
    if count == 0 {
        return sentence.add_child(text("no players at all"));
    }
    let about = sentence.add_child(text("about ")).add_child(number(count));
    if with_noun {
        about.add_child(text(" players"))
    } else {
        about
    }
}

pub fn text(text: &'static str) -> TextComponent {
    TextComponent::text(text)
}

pub fn number(number: impl std::fmt::Display) -> TextComponent {
    TextComponent::text(format!("{number}")).color_rgb(SPARK)
}
