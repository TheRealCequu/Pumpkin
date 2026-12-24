//! `phynix --benchmark`: how many players this machine keeps at full speed.
//!
//! Three processes can take part. The benchmark itself looks for the number and simulates the
//! players. It starts the same binary again as a test server in a throwaway folder. When it was
//! started with `/phynix benchmark`, the server of the owner is the third and only passes the
//! messages on.

use std::{
    fs,
    io::Write,
    num::NonZero,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use clap::Parser;
use pumpkin_bot_client::player::Scenario;
use pumpkin_config::{LoadConfiguration, PumpkinConfig};
use pumpkin_core::benchmark::{Event, EventKind};
use pumpkin_util::{GameMode, text::TextComponent, world_seed::Seed};
use serde::Serialize;
use tokio::sync::watch;

mod folder;
mod machine;
mod report;
mod search;
pub mod server;
mod session;

use folder::FolderError;
pub use folder::RunFolder;
use machine::Memory;
use report::{Limit, Run, Spread, Step, number, summary, text};
use search::Search;
use session::{EMPTY_SERVER, Failure, Session, SessionOptions};

/// Starts the binary as the test server of a benchmark. Not for people.
pub const SERVER_FLAG: &str = "--benchmark-server";

/// Any seed with enough land around the spawn works, but always the same one.
const SEED: &str = "phynix benchmark";
/// Players of the first measurement.
const START: u32 = 25;
/// The same number again and again, when it was given.
const FIXED_REPEATS: usize = 2;
const FIXED_REPEATS_AT_MOST: usize = 4;
/// Two measurements agree when the slowest ticks differ by less than this share.
const SCATTER: f64 = 0.2;
/// Free space the throwaway world needs.
const DISK: u64 = 500 << 20;
const FARTHEST: NonZero<u8> = NonZero::<u8>::MIN.saturating_add(31);
/// The speeds a short measurement can judge.
const TPS: std::ops::RangeInclusive<f32> = 5.0..=100.0;
/// Cores that other programs use before it is worth a word, as a share of all.
const DISTURBANCE: f64 = 0.1;

/// Measures how many players this machine keeps at full speed, then ends. The world, the players
/// and the settings of your server are never touched.
#[derive(Debug, Eq, Parser, PartialEq)]
#[command(name = "phynix --benchmark", bin_name = "phynix --benchmark")]
pub struct BenchmarkOptions {
    #[arg(long, hide = true)]
    benchmark: bool,
    /// Measures this number of players instead of looking for the highest one
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=5000))]
    players: Option<u32>,
    /// The highest number of players to try
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(5..=5000))]
    max_players: u32,
    /// How the players are spread over the map
    #[arg(
        long,
        value_enum,
        value_delimiter = ',',
        default_value = "groups,together"
    )]
    spread: Vec<Spread>,
    /// Seconds of every measurement
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u64).range(5..=50))]
    time: u64,
    /// What the players do
    #[arg(long, value_enum, default_value = "play")]
    scenario: ScenarioName,
    /// How the world is split, whatever phynix.toml says
    #[arg(long, value_enum)]
    regions: Option<Regions>,
    /// Region threads, 0 picks three quarters of the CPU cores
    #[arg(long)]
    threads: Option<usize>,
    /// Chunks the players see, at most what phynix.toml allows
    #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u8).range(2..=32))]
    view_distance: u8,
    /// Started by a server: messages as JSON, and the end of stdin stops everything
    #[arg(long, hide = true)]
    benchmark_events: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
enum Regions {
    /// Regions that tick on their own
    On,
    /// Everything in one tick
    Off,
    /// The whole world as one region (`whole_worlds`)
    Whole,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
enum ScenarioName {
    /// Walk, look, build, fight, open chests and chat
    Play,
    /// Only walk and look
    Walk,
    /// Only stand
    Stand,
}

/// The file with all numbers.
#[derive(Serialize)]
struct Results<'a> {
    result: Vec<String>,
    notes: Vec<String>,
    how: &'static [&'static str],
    version: &'static str,
    date: String,
    minutes: f64,
    cpu: String,
    cores: f64,
    memory_mb: u64,
    settings: Settings,
    runs: &'a [Run],
}

#[derive(Serialize)]
struct Settings {
    tps: f32,
    scenario: ScenarioName,
    seconds_per_measurement: u64,
    regions: Regions,
    /// 0 is three quarters of the cores.
    region_threads: usize,
    view_distance: u8,
    simulation_distance: u8,
    players_view_distance: u8,
    from_phynix_toml: bool,
}

impl Settings {
    fn of(config: &PumpkinConfig, options: &BenchmarkOptions, from_phynix_toml: bool) -> Self {
        let java = &config.advanced.networking.java;
        Self {
            tps: config.basic.tps,
            scenario: options.scenario,
            seconds_per_measurement: options.time,
            regions: {
                let regions = &config.advanced.region_threading;
                match (regions.whole_worlds.is_empty(), regions.enabled) {
                    (false, _) => Regions::Whole,
                    (true, true) => Regions::On,
                    (true, false) => Regions::Off,
                }
            },
            region_threads: config.advanced.region_threading.threads,
            view_distance: java.view_distance.get(),
            simulation_distance: java.simulation_distance.get(),
            players_view_distance: java.view_distance.get().min(options.view_distance),
            from_phynix_toml,
        }
    }
}

const HOW: &[&str] = &[
    "All players are simulated on the same machine and share its CPU and memory with the server. Real players come over the network, so a real server has the CPU time of 'simulated_players' for itself.",
    "The simulated players log in and play with the packets of a real client. Every place is a copy of the same piece of land in a clear night, with monsters, animals and chests.",
    "'tps' is the number of ticks divided by the time. 'mspt' is how long a tick worked, without the wait for the next one.",
    "A number of players is kept when every region with players and the server tick ran at least 97.5% of the wanted ticks, and when the simulated players had enough CPU time. The result was measured again until it was confirmed.",
    "Every measurement starts when no player got new chunks for two seconds and the number of entities stopped growing. 'actions' is what the players tried, not what the server allowed.",
    "CPU numbers are cores in use: 1.0 is one core at full load. Memory is what the processes held at the end of the measurement.",
    "Not included: encryption, plugins, regular saving, exploring new land and the internet connection.",
];

/// Prints for people, or for the server that started it.
#[derive(Clone, Copy)]
struct Output {
    events: bool,
    color: bool,
}

impl Output {
    fn say(self, kind: EventKind, message: TextComponent) {
        let message = match kind {
            EventKind::Refused | EventKind::Failed => message.embers(),
            EventKind::Progress | EventKind::Done => message.flame(),
        };
        let line = if self.events {
            let event = Event {
                kind,
                text: message,
            };
            serde_json::to_string(&event).unwrap_or_default()
        } else if self.color {
            message.to_pretty_console()
        } else {
            message.get_text()
        };
        // Without a reader the numbers still get into their file.
        let _ = writeln!(std::io::stdout(), "{line}");
    }
}

/// What ends the benchmark early.
struct Abort(EventKind, TextComponent);

/// Returns the exit code.
pub async fn run(options: BenchmarkOptions) -> i32 {
    machine::volunteer_for_out_of_memory();
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let owner = PumpkinConfig::read(&base);
    let output = Output {
        events: options.benchmark_events,
        color: owner
            .as_ref()
            .is_none_or(|owner| owner.advanced.logging.color),
    };
    let stop = watch_for_stop(options.benchmark_events);
    match benchmark(&options, &base, owner, output, stop).await {
        Ok(()) => 0,
        Err(Abort(kind, reason)) => {
            output.say(kind, reason);
            1
        }
    }
}

/// Turns true for a signal, for the line `stop` that panels send, and when the server that
/// started the benchmark is gone.
fn watch_for_stop(owned: bool) -> watch::Receiver<bool> {
    let (sender, receiver) = watch::channel(false);
    let signal = sender.clone();
    tokio::spawn(async move {
        pumpkin_core::STOP_INTERRUPT.cancelled().await;
        let _ = signal.send(true);
    });
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if matches!(line.trim(), "stop" | "/stop") {
                let _ = sender.send(true);
                return;
            }
        }
        if owned {
            let _ = sender.send(true);
        }
    });
    receiver
}

async fn benchmark(
    options: &BenchmarkOptions,
    base: &Path,
    owner: Option<PumpkinConfig>,
    output: Output,
    stop: watch::Receiver<bool>,
) -> Result<(), Abort> {
    let started = Instant::now();
    let memory = machine::memory();
    let reserve = reserve(memory);
    check_machine(base, memory, reserve)?;
    let defaults = why_defaults(base, owner.as_ref());
    let folder = RunFolder::create(base).map_err(|error| folder_error(&error))?;

    let from_phynix_toml = owner.is_some();
    let config = test_config(owner.unwrap_or_default(), options);
    let settings = Settings::of(&config, options, from_phynix_toml);
    check_speed(settings.tps)?;
    toml::to_string_pretty(&config)
        .map_err(std::io::Error::other)
        .and_then(|content| fs::write(folder.server().join(PumpkinConfig::get_path()), content))
        .map_err(|error| failed(format!("The benchmark can't write its settings: {error}")))?;

    output.say(
        EventKind::Progress,
        text("Measuring how many players this machine keeps at ")
            .add_child(number(settings.tps))
            .add_child(text(" TPS. Your world and your settings stay as they are.")),
    );

    let mut runs = Vec::new();
    for &spread in &options.spread {
        output.say(
            EventKind::Progress,
            TextComponent::text(format!("Players {}:", spread.words())),
        );
        let session = SessionOptions {
            folder: &folder.server(),
            spread,
            scenario: match options.scenario {
                ScenarioName::Play => Scenario::Play,
                ScenarioName::Walk => Scenario::Walk,
                ScenarioName::Stand => Scenario::Stand,
            },
            view_distance: settings.players_view_distance as i8,
            target_tps: f64::from(settings.tps),
            reserve,
        };
        let measurements = Measurements {
            options: &session,
            time: Duration::from_secs(options.time),
            session: None,
            first: runs.is_empty(),
            steps: Vec::new(),
            output,
            stop: stop.clone(),
        };
        runs.push(match options.players {
            Some(players) => measurements.fixed(players).await?,
            None => measurements.search(options.max_players).await?,
        });
    }

    let mut result = summary(&runs, f64::from(settings.tps));
    result.push(text(
        "Without plugins and without new land being generated: both can cost a lot on a real server.",
    ));
    let mut notes = notes(&runs, &config);
    notes.extend(defaults);
    let plain = |texts: &[TextComponent]| {
        texts
            .iter()
            .map(|text| text.clone().get_text())
            .collect::<Vec<_>>()
    };
    let results = Results {
        result: plain(&result),
        notes: plain(&notes),
        how: HOW,
        version: env!("CARGO_PKG_VERSION"),
        date: now(),
        minutes: machine::round(started.elapsed().as_secs_f64() / 60.0),
        cpu: machine::cpu_name(),
        cores: machine::cpu_limit(),
        memory_mb: memory.limit >> 20,
        settings,
        runs: &runs,
    };
    let saved = save(base, &results);
    for note in notes {
        output.say(EventKind::Progress, note);
    }
    for sentence in result {
        output.say(EventKind::Done, sentence);
    }
    let path = saved.map_err(|error| {
        failed(format!(
            "The file with all numbers can't be written: {error}"
        ))
    })?;
    output.say(
        EventKind::Done,
        text("All numbers and how they were measured: ").add_child(number(path.display())),
    );
    Ok(())
}

/// Memory in bytes that stays free for everything else, above all for a running server.
fn reserve(memory: Memory) -> u64 {
    (memory.limit / 10).clamp(256 << 20, 1 << 30)
}

fn check_machine(base: &Path, memory: Memory, reserve: u64) -> Result<(), Abort> {
    let needed = EMPTY_SERVER + (300 << 20) + reserve;
    if memory.free < needed {
        return Err(Abort(
            EventKind::Refused,
            text("The benchmark needs ")
                .add_child(number(format!("{} MB", needed >> 20)))
                .add_child(text(" of free memory, but there are only "))
                .add_child(number(format!("{} MB", memory.free >> 20)))
                .add_child(text(". Stop the server first or give it more memory.")),
        ));
    }
    if let Some(free) = machine::free_disk(base).filter(|free| *free < DISK) {
        return Err(Abort(
            EventKind::Refused,
            text("The benchmark needs ")
                .add_child(number(format!("{} MB", DISK >> 20)))
                .add_child(text(" of free disk space, but there are only "))
                .add_child(number(format!("{} MB", free >> 20)))
                .add_child(text(".")),
        ));
    }
    Ok(())
}

/// A note when the settings are not the ones of the owner.
fn why_defaults(base: &Path, owner: Option<&PumpkinConfig>) -> Option<TextComponent> {
    let mut paths = [Some(PumpkinConfig::get_path()), PumpkinConfig::old_path()]
        .into_iter()
        .flatten();
    owner.is_none().then(|| {
        text(if paths.any(|path| base.join(path).exists()) {
            "Your phynix.toml can't be read, so the default settings were used."
        } else {
            "There is no phynix.toml here, so the default settings were used."
        })
    })
}

fn check_speed(tps: f32) -> Result<(), Abort> {
    if !TPS.contains(&tps) {
        return Err(Abort(
            EventKind::Refused,
            text("The benchmark works with 5 to 100 TPS, but your settings say ")
                .add_child(number(tps))
                .add_child(text(".")),
        ));
    }
    Ok(())
}

fn folder_error(error: &FolderError) -> Abort {
    let reason = match error {
        FolderError::Busy => "A benchmark is already running here.".to_owned(),
        FolderError::Foreign(path) => format!(
            "The benchmark needs the name {} for itself, but there is something else. Nothing was changed.",
            path.display()
        ),
        FolderError::Io(path, error) => {
            format!("The benchmark can't write to {}: {error}", path.display())
        }
    };
    Abort(EventKind::Refused, TextComponent::text(reason))
}

fn failed(reason: String) -> Abort {
    Abort(EventKind::Failed, TextComponent::text(reason))
}

/// The settings of the test server: everything that costs time as the owner has it, everything
/// that reaches outside off.
fn test_config(owner: PumpkinConfig, options: &BenchmarkOptions) -> PumpkinConfig {
    let mut config = PumpkinConfig::default();
    let basic = &mut config.basic;
    basic.seed = Seed::from(SEED);
    basic.tps = owner.basic.tps;
    basic.default_difficulty = owner.basic.default_difficulty;
    basic.default_gamemode = GameMode::Survival;
    basic.allow_nether = false;
    basic.allow_end = false;
    basic.allow_flight = true;
    basic.spawn_protection = 0;
    basic.use_favicon = false;

    let advanced = &mut config.advanced;
    advanced.world = owner.advanced.world;
    advanced.world.autosave_ticks = 0;
    advanced.performance = owner.advanced.performance;
    advanced.vanilla_fixes = owner.advanced.vanilla_fixes;
    advanced.region_threading = owner.advanced.region_threading;
    let regions = &mut advanced.region_threading;
    // Worlds are called like their folder.
    let main_world = Path::new(&owner.basic.default_level_name)
        .file_name()
        .map_or_else(
            || "world".into(),
            |name| name.to_string_lossy().to_lowercase(),
        );
    let is_whole = |name: &String| {
        let name = name.trim().to_lowercase();
        let name = name.strip_prefix("minecraft:").unwrap_or(&name);
        name == "*" || name == "overworld" || name == main_world
    };
    let whole = match options.regions {
        Some(chosen) => {
            regions.enabled = chosen != Regions::Off;
            chosen == Regions::Whole
        }
        None => regions.whole_worlds.iter().any(is_whole),
    };
    regions.whole_worlds = if whole { vec!["*".into()] } else { Vec::new() };
    if let Some(threads) = options.threads {
        advanced.region_threading.threads = threads;
    }
    advanced.logging.color = false;
    advanced.logging.level = "warn".into();
    advanced.commands.use_console = false;
    advanced.commands.log_console = false;
    advanced.commands.broadcast_console_to_ops = false;
    advanced.plugins.enabled = false;
    advanced.update_checker.enabled = false;
    config.telemetry.enabled = false;

    let networking = &mut advanced.networking;
    networking.query.enabled = false;
    networking.management.enabled = false;
    networking.lan_broadcast.enabled = false;
    networking.bedrock.enabled = false;
    // Even without Bedrock players it loads their keys from the internet.
    networking.bedrock.authentication.enabled = false;
    let java = &mut networking.java;
    let theirs = owner.advanced.networking.java;
    java.address = ([127, 0, 0, 1], 0).into();
    java.online_mode = false;
    java.encryption = false;
    java.max_players = 0;
    java.view_distance = theirs.view_distance;
    // Farther than any client allows, the places would touch each other.
    java.simulation_distance = theirs.simulation_distance.min(FARTHEST);
    java.compression = theirs.compression;
    java.packet_limiter = theirs.packet_limiter;
    config
}

struct Measurements<'a> {
    options: &'a SessionOptions<'a>,
    time: Duration,
    session: Option<Session<'a>>,
    /// Whether no other spread was measured before.
    first: bool,
    steps: Vec<Step>,
    output: Output,
    stop: watch::Receiver<bool>,
}

impl Measurements<'_> {
    /// Looks for the highest number of players that is kept.
    async fn search(mut self, max: u32) -> Result<Run, Abort> {
        let spread = self.options.spread;
        let group = if spread == Spread::Alone {
            1
        } else {
            Spread::Groups.group()
        };
        let mut search = Search::new(START, max, group);
        while let Some(players) = search.next() {
            if let Some(fits) = self.fits(players) {
                search.cap(fits);
                continue;
            }
            let step = self.step(players).await?;
            search.record(step.is_kept(), step.load());
        }
        self.end().await;
        let keeps = search.result();
        let too_much = self
            .steps
            .iter()
            .filter(|step| !step.is_kept() && step.players > keeps)
            .min_by_key(|step| step.players);
        let out_of_memory = |step: &Step| matches!(&step.verdict, report::Verdict::Broken(reason) if reason == OUT_OF_MEMORY);
        let limit = match too_much {
            _ if search.is_capped() => Limit::Memory,
            Some(step) if out_of_memory(step) => Limit::Memory,
            Some(step) => Limit::of(step),
            None => Limit::NotReached,
        };
        // Without a single finished measurement there is no result, not even zero.
        let measured = self.steps.iter().any(Step::is_finished);
        Ok(Run {
            spread,
            keeps: measured.then_some(keeps),
            limit: measured.then_some(limit),
            steps: self.steps,
        })
    }

    /// Measures one number of players until two measurements agree.
    async fn fixed(mut self, players: u32) -> Result<Run, Abort> {
        while self.steps.len() < FIXED_REPEATS_AT_MOST {
            self.step(players).await?;
            if self.steps.len() >= FIXED_REPEATS && self.last_agree() {
                break;
            }
        }
        self.end().await;
        Ok(Run {
            spread: self.options.spread,
            keeps: None,
            limit: None,
            steps: self.steps,
        })
    }

    fn last_agree(&self) -> bool {
        let [.., first, second] = self.steps.as_slice() else {
            return false;
        };
        let (a, b) = (first.slowest().mspt_95, second.slowest().mspt_95);
        first.verdict == second.verdict && (a - b).abs() <= a.max(b) * SCATTER
    }

    /// How many players the memory is enough for, when `players` are too many.
    fn fits(&self, players: u32) -> Option<u32> {
        let session = self.session.as_ref()?;
        let more = players.checked_sub(session.most_players())?;
        let free = machine::memory().free.saturating_sub(self.options.reserve);
        let fits = (free / session.memory_per_player()) as u32;
        (more > fits).then(|| session.most_players() + fits)
    }

    async fn step(&mut self, players: u32) -> Result<Step, Abort> {
        let result = self.measure(players).await;
        let step = match result {
            Ok(step) => step,
            Err(failure) => {
                self.end().await;
                let reason = match failure {
                    Failure::Stopped => {
                        let reason = text("The benchmark was stopped. Its files are gone.");
                        return Err(Abort(EventKind::Failed, reason));
                    }
                    Failure::Memory => OUT_OF_MEMORY.to_owned(),
                    Failure::Hangs => "the test server did not answer any more".to_owned(),
                    Failure::Players(reason) => reason,
                    // Nothing was measured yet that could get lost.
                    Failure::NoStart(words) if self.first && self.steps.is_empty() => {
                        return Err(failed(format!("The test server did not start.\n{words}")));
                    }
                    Failure::NoStart(words) => {
                        format!("the test server did not start\n{words}")
                    }
                    Failure::Crashed(words) => format!("the test server crashed\n{words}"),
                };
                Step::broken(players, reason)
            }
        };
        self.output.say(EventKind::Progress, step.line());
        self.steps.push(step.clone());
        Ok(step)
    }

    async fn measure(&mut self, players: u32) -> Result<Step, Failure> {
        if self.session.is_none() {
            self.session = Some(Session::start(self.options, self.stop.clone()).await?);
        }
        match &mut self.session {
            Some(session) => session.measure(players, self.time).await,
            None => Err(Failure::Hangs),
        }
    }

    async fn end(&mut self) {
        if let Some(session) = self.session.take() {
            session.end().await;
        }
        // The next server starts with an empty world.
        let _ = fs::remove_dir_all(self.options.folder.join("world"));
    }
}

const OUT_OF_MEMORY: &str = "the memory was nearly full";

/// What the reader has to know to judge the numbers.
fn notes(runs: &[Run], config: &PumpkinConfig) -> Vec<TextComponent> {
    let mut notes = Vec::new();
    if cfg!(debug_assertions) {
        notes.push(text(
            "This is an unoptimized debug build, a release build is many times faster.",
        ));
    }
    if config.advanced.performance.entities.tick_throttling.enabled {
        notes.push(text(
            "Your settings let entities tick less often under load. The numbers include that.",
        ));
    }
    let most = |of: fn(&machine::CpuUse) -> Option<f64>| {
        runs.iter()
            .flat_map(|run| &run.steps)
            .filter_map(|step| of(step.cpu.as_ref()?))
            .fold(0.0, f64::max)
    };
    let cores = machine::cpu_limit();
    for (used, words) in [
        (
            most(|cpu| cpu.other_programs),
            " cores. Without them the result would be better.",
        ),
        (
            most(|cpu| cpu.taken_by_host),
            " cores of this virtual machine were used by its neighbours on the host.",
        ),
    ]
    .into_iter()
    .filter(|(used, _)| *used > cores * DISTURBANCE)
    {
        let start = if words.starts_with(" cores.") {
            "Other programs used up to "
        } else {
            "Up to "
        };
        notes.push(text(start).add_child(number(used)).add_child(text(words)));
    }
    if most(|cpu| cpu.held_back_by_limit) > cores * DISTURBANCE {
        notes.push(
            text("The CPU limit of ")
                .add_child(number(cores))
                .add_child(text(" cores held the server back.")),
        );
    }
    notes
}

fn now() -> String {
    time::OffsetDateTime::now_local()
        .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
        .format(time::macros::format_description!(
            "[year]-[month]-[day]_[hour]-[minute]-[second]"
        ))
        .unwrap_or_default()
}

fn save(base: &Path, results: &Results) -> std::io::Result<PathBuf> {
    let logs = Path::new("logs");
    fs::create_dir_all(base.join(logs))?;
    let path = logs.join(format!("benchmark-{}.json", results.date));
    fs::write(base.join(&path), serde_json::to_string_pretty(results)?)?;
    Ok(path)
}
