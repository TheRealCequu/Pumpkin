//! A test server with its simulated players, and one measurement of both.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    fs,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

use pumpkin_bot_client::{
    ground::Ground,
    player::{Counters, PlayerOptions, Playground, Scenario, run},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval, sleep, timeout},
};

use super::{
    machine::{self, CpuSample},
    report::{Actions, Spread, Step, Verdict},
    server::{ANSWER, Answer, GROUND_FILE, Order, ServerReport, TILE_BLOCKS},
};

/// Longer than this without an answer means that the server hangs.
const ANSWER_TIME: Duration = Duration::from_secs(30);
/// The same while it starts, which has longer steps on a small machine.
const START_TIME: Duration = Duration::from_secs(90);
/// Players of whom nobody joins or gets chunks for this long are stuck.
const PROGRESS_TIME: Duration = Duration::from_secs(30);
/// Memory in bytes of a test server without players.
pub const EMPTY_SERVER: u64 = 700 << 20;
const MEMORY_WATCH: Duration = Duration::from_millis(250);
/// Bots that log in at the same time.
const LOGINS: u32 = 25;
/// Entities count as settled when they grow slower than this share in [`WARM_UP_STEP`].
const SETTLED_GROWTH: f64 = 0.02;
const WARM_UP_STEP: Duration = Duration::from_secs(10);
const WARM_UP_STEPS: u32 = 6;
/// Far enough apart that two places never share a chunk or a region.
const SITE_DISTANCE: i32 = TILE_BLOCKS * 4;
const SITES_PER_ROW: u32 = 32;
/// Away from the world spawn, where the bots log in.
const FIRST_SITE: i32 = TILE_BLOCKS * 8;
/// One chest for this many players of a place.
const PLAYERS_PER_CHEST: u32 = 4;
const MAX_CHESTS: u32 = 12;
/// A prime, so that the players of a place start on different columns all over it.
const SCATTER: usize = 7919;
const ANIMALS: [&str; 5] = ["cow", "sheep", "pig", "chicken", "sheep"];
/// Two of each at every place.
const ANIMAL_COUNT: usize = 10;
/// Lines of the test server that are kept to explain why it failed.
const LAST_LINES: usize = 12;

/// Every measurement has the same clear night, when most monsters are out.
const PREPARE: [&str; 6] = [
    "gamerule minecraft:advance_time false",
    "gamerule minecraft:advance_weather false",
    "gamerule minecraft:spawn_patrols false",
    "gamerule minecraft:spawn_wandering_traders false",
    "time set midnight",
    "save-off",
];

/// Why a measurement did not come to an end.
pub enum Failure {
    /// The person at the console wants it to end.
    Stopped,
    /// The memory was nearly gone, so the test server was ended.
    Memory,
    Hangs,
    /// The test server never started, with the reason.
    NoStart(String),
    /// The test server ended, with what it said last.
    Crashed(String),
    /// The players could not join or lost their connection.
    Players(String),
}

pub struct SessionOptions<'a> {
    pub folder: &'a Path,
    pub spread: Spread,
    pub scenario: Scenario,
    pub view_distance: i8,
    pub target_tps: f64,
    /// Memory in bytes that always stays free.
    pub reserve: u64,
}

pub struct Session<'a> {
    options: &'a SessionOptions<'a>,
    server: Server,
    playground: Arc<Playground>,
    counters: Arc<Counters>,
    /// One switch per bot, the last one joined last.
    bots: Vec<watch::Sender<bool>>,
    /// Every bot that ever joined has its own name.
    names: u32,
    joined: (
        mpsc::UnboundedSender<String>,
        mpsc::UnboundedReceiver<String>,
    ),
    /// The most players so far. The server keeps their memory when they leave.
    most_players: u32,
    /// Places that have their chests and animals.
    furnished: u32,
    free_at_start: u64,
    stop: watch::Receiver<bool>,
}

struct Server {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    answers: mpsc::UnboundedReceiver<Answer>,
    last_lines: Arc<Mutex<VecDeque<String>>>,
    port: u16,
}

impl<'a> Session<'a> {
    pub async fn start(
        options: &'a SessionOptions<'a>,
        stop: watch::Receiver<bool>,
    ) -> Result<Self, Failure> {
        let free_at_start = machine::memory().free;
        let mut stop_early = stop.clone();
        let mut server = tokio::select! {
            server = Server::start(options.folder) => server?,
            () = stopped(&mut stop_early) => return Err(Failure::Stopped),
            () = memory_runs_out(options.reserve) => return Err(Failure::Memory),
        };
        let ground = fs::read(options.folder.join(GROUND_FILE))
            .ok()
            .and_then(|bytes| {
                let (heights, _) = bytes.as_chunks();
                let heights = heights.iter().copied().map(i16::from_le_bytes);
                Ground::new(TILE_BLOCKS, heights.collect())
            })
            .ok_or_else(|| Failure::NoStart("It wrote no land".to_owned()))?;
        for command in PREPARE {
            server.command(command.to_owned()).await?;
        }
        let middle = TILE_BLOCKS / 2;
        let area = ground.area_around((middle, middle), options.spread.radius());
        if area.columns.len() < 100 {
            return Err(Failure::NoStart("Its land is no place to walk".to_owned()));
        }
        let chests = match options.scenario {
            Scenario::Play => (options.spread.group() / PLAYERS_PER_CHEST).clamp(1, MAX_CHESTS),
            Scenario::Walk | Scenario::Stand => 0,
        };
        let chests = spread_out(&area.columns, chests as usize);
        Ok(Self {
            options,
            server,
            playground: Arc::new(Playground {
                ground,
                area,
                chests,
            }),
            counters: Arc::default(),
            bots: Vec::new(),
            names: 0,
            joined: mpsc::unbounded_channel(),
            most_players: 0,
            furnished: 0,
            free_at_start,
            stop,
        })
    }

    const fn players(&self) -> u32 {
        self.bots.len() as u32
    }

    pub const fn most_players(&self) -> u32 {
        self.most_players
    }

    /// Memory in bytes one more player needs, as far as the players so far tell. This counts
    /// the simulated players too, they share the memory.
    pub fn memory_per_player(&self) -> u64 {
        const AT_LEAST: u64 = 1 << 20;
        let used = self.free_at_start.saturating_sub(machine::memory().free);
        (used.saturating_sub(EMPTY_SERVER) / u64::from(self.most_players.max(1))).max(AT_LEAST)
    }

    /// Brings `players` into the world, waits until they have settled and measures for `time`.
    pub async fn measure(&mut self, players: u32, time: Duration) -> Result<Step, Failure> {
        let mut stop = self.stop.clone();
        let reserve = self.options.reserve;
        tokio::select! {
            step = self.measure_unguarded(players, time) => step,
            () = stopped(&mut stop) => Err(Failure::Stopped),
            () = memory_runs_out(reserve) => Err(Failure::Memory),
        }
    }

    async fn measure_unguarded(&mut self, players: u32, time: Duration) -> Result<Step, Failure> {
        let started = Instant::now();
        self.set_players(players).await?;
        self.warm_up().await?;

        let counters = self.counters.clone();
        let read = || {
            [
                &counters.bytes_received,
                &counters.ticks,
                &counters.blocks,
                &counters.chests,
                &counters.hits,
                &counters.messages,
            ]
            .map(|counter| counter.load(Ordering::Relaxed))
        };
        self.server.order(&Order::Mark).await?;
        counters
            .pings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let warm_up_seconds = started.elapsed().as_secs_f64();
        let cpu = CpuSample::take(self.server.pid);
        let (at, before) = (Instant::now(), read());
        sleep(time).await;
        let (seconds, mut done) = (at.elapsed().as_secs_f64(), read());
        for (done, before) in done.iter_mut().zip(before) {
            *done -= before;
        }
        let [bytes, ticks, blocks, chests, hits, messages] = done;
        let cpu = cpu.until(&CpuSample::take(self.server.pid));
        let report = self.server.report().await?;
        self.check_players()?;

        let pings = std::mem::take(
            &mut *counters
                .pings
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let per_player = |count: u64| count as f64 / seconds / f64::from(players);
        Ok(Step::new(
            self.options,
            players,
            report,
            super::report::Outside {
                cpu,
                warm_up_seconds,
                server_memory: machine::process_memory(self.server.pid),
                players_memory: machine::process_memory(std::process::id()),
                kilobytes_per_second_and_player: per_player(bytes) / 1000.0,
                client_ticks_per_second: per_player(ticks),
                pings,
                actions: Actions {
                    blocks_placed_and_broken: blocks,
                    chests_opened: chests,
                    hits,
                    messages,
                    deaths: counters.deaths.load(Ordering::Relaxed),
                },
            },
        ))
    }

    /// Lets players join or leave until there are `players`, and waits for their chunks.
    async fn set_players(&mut self, players: u32) -> Result<(), Failure> {
        for bot in self.bots.drain((players as usize).min(self.bots.len())..) {
            self.counters.settled.fetch_sub(1, Ordering::Relaxed);
            let _ = bot.send(true);
        }
        let mut placed = self.players();
        let mut last_progress = (Instant::now(), 0);
        while self.counters.settled.load(Ordering::Relaxed) < players {
            while self.players() < players && self.players() - placed < LOGINS {
                self.add_bot();
            }
            if let Ok(Some(name)) = timeout(Duration::from_millis(100), self.joined.1.recv()).await
            {
                self.place(&name).await?;
                placed += 1;
            }
            self.check_players()?;
            let progress = u64::from(placed)
                + u64::from(self.counters.settled.load(Ordering::Relaxed))
                + self.counters.chunks.load(Ordering::Relaxed);
            if progress != last_progress.1 {
                last_progress = (Instant::now(), progress);
            } else if last_progress.0.elapsed() > PROGRESS_TIME {
                return Err(Failure::Players(
                    "Players waited too long for the server".to_owned(),
                ));
            }
        }
        self.most_players = self.most_players.max(players);
        Ok(())
    }

    fn check_players(&mut self) -> Result<(), Failure> {
        if self.counters.lost.load(Ordering::Relaxed) == 0 {
            return Ok(());
        }
        if let Ok(Some(_)) = self.server.child.try_wait() {
            return Err(Failure::Crashed(self.server.last_words()));
        }
        let reason = self
            .counters
            .first_loss
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Err(Failure::Players(reason.unwrap_or_default()))
    }

    fn add_bot(&mut self) {
        let (site_x, site_z) = site(self.players() / self.options.spread.group());
        let (stop, stopped) = watch::channel(false);
        self.names += 1;
        let options = PlayerOptions {
            address: ([127, 0, 0, 1], self.server.port).into(),
            name: format!("Bench{}", self.names),
            view_distance: self.options.view_distance,
            scenario: self.options.scenario,
            seed: u64::from(self.names),
            // A client ticks as slowly as its server, but never faster than usual.
            tick: Duration::from_secs_f64(1.0 / self.options.target_tps.min(20.0)),
            playground: self.playground.clone(),
            offset: (site_x, site_z),
            joined: self.joined.0.clone(),
            pings: true,
        };
        let counters = self.counters.clone();
        tokio::spawn(async move { run(options, &counters, stopped).await });
        self.bots.push(stop);
    }

    /// Puts a bot that logged in to its place. The names tell which one it was, but the order of
    /// the logins doesn't matter: all bots of a place are the same.
    async fn place(&mut self, name: &str) -> Result<(), Failure> {
        let number: u32 = name
            .trim_start_matches("Bench")
            .parse()
            .unwrap_or(self.names);
        // Names count up without gaps, and the last bots have the last names.
        let index = self.players().saturating_sub(self.names - number + 1);
        let group = self.options.spread.group();
        let (site_x, site_z) = site(index / group);
        let columns = &self.playground.area.columns;
        let (x, z) = columns[(index % group) as usize * SCATTER % columns.len()];
        let feet = self.playground.ground.feet(x, z).unwrap_or_default();
        let (x, z) = (x + site_x, z + site_z);
        for command in [
            format!("spawnpoint {name} {x} {feet} {z}"),
            format!("tp {name} {x}.5 {feet} {z}.5"),
            format!("effect give {name} minecraft:resistance infinite 4 true"),
            format!("effect give {name} minecraft:saturation infinite 0 true"),
            format!("item replace entity {name} hotbar.0 with minecraft:dirt 64"),
            format!("item replace entity {name} hotbar.1 with minecraft:iron_sword"),
        ] {
            self.server.command(command).await?;
        }
        Ok(())
    }

    /// Chests and animals for every place that is new, then waits until no more monsters come.
    async fn warm_up(&mut self) -> Result<(), Failure> {
        let sites = self.players().div_ceil(self.options.spread.group());
        if self.options.scenario == Scenario::Play {
            for index in self.furnished..sites {
                self.furnish(site(index)).await?;
            }
            self.furnished = self.furnished.max(sites);
        }
        self.server
            .command("item replace entity @a hotbar.0 with minecraft:dirt 64".to_owned())
            .await?;
        let mut before = self.server.report().await?.entities;
        for _ in 0..WARM_UP_STEPS {
            sleep(WARM_UP_STEP).await;
            self.check_players()?;
            let now = self.server.report().await?.entities;
            let growth = now.abs_diff(before) as f64 / before.max(1) as f64;
            before = now;
            if growth < SETTLED_GROWTH {
                break;
            }
        }
        Ok(())
    }

    async fn furnish(&mut self, (site_x, site_z): (i32, i32)) -> Result<(), Failure> {
        let ground = &self.playground.ground;
        let feet = |(x, z): (i32, i32)| ground.feet(x, z).unwrap_or_default();
        let mut commands = Vec::new();
        for &(x, z) in &self.playground.chests {
            let y = feet((x, z));
            commands.push(format!(
                "setblock {} {y} {} minecraft:chest",
                x + site_x,
                z + site_z
            ));
        }
        let places = spread_out(&self.playground.area.columns, ANIMAL_COUNT);
        for ((x, z), animal) in places.into_iter().zip(ANIMALS.iter().cycle()) {
            let y = feet((x, z));
            commands.push(format!(
                "summon minecraft:{animal} {}.5 {y} {}.5",
                x + site_x,
                z + site_z
            ));
        }
        for command in commands {
            self.server.command(command).await?;
        }
        Ok(())
    }

    /// Ends the test server at once. Nothing of its world is worth a clean stop.
    pub async fn end(mut self) {
        for bot in &self.bots {
            let _ = bot.send(true);
        }
        let _ = self.server.child.kill().await;
    }
}

impl Server {
    async fn start(folder: &Path) -> Result<Self, Failure> {
        let failed = |error: std::io::Error| Failure::NoStart(error.to_string());
        let mut command = Command::new(pumpkin_core::benchmark::own_binary());
        command
            .arg(super::SERVER_FLAG)
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Ctrl+C at the console only reaches the benchmark, which then ends the server.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(failed)?;
        let gone = || Failure::NoStart("It ended at once".to_owned());
        let stdin = child.stdin.take().ok_or_else(gone)?;
        let stdout = child.stdout.take().ok_or_else(gone)?;
        let stderr = child.stderr.take().ok_or_else(gone)?;
        let pid = child.id().ok_or_else(gone)?;

        let (sender, answers) = mpsc::unbounded_channel();
        let last_lines = Arc::new(Mutex::new(VecDeque::new()));
        let remember = |lines: &Mutex<VecDeque<String>>, line: String| {
            let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
            if lines.len() == LAST_LINES {
                lines.pop_front();
            }
            lines.push_back(line);
        };
        let lines = last_lines.clone();
        tokio::spawn(async move {
            let mut stdout = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = stdout.next_line().await {
                let answer = line
                    .strip_prefix(ANSWER)
                    .and_then(|json| serde_json::from_str(json).ok());
                match answer {
                    Some(answer) => {
                        let _ = sender.send(answer);
                    }
                    None => remember(&lines, line),
                }
            }
        });
        let lines = last_lines.clone();
        tokio::spawn(async move {
            let mut stderr = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = stderr.next_line().await {
                remember(&lines, line);
            }
        });

        let mut server = Self {
            child,
            pid,
            stdin,
            answers,
            last_lines,
            port: 0,
        };
        loop {
            return match timeout(START_TIME, server.answers.recv()).await {
                Ok(Some(Answer::Starting)) => continue,
                Ok(Some(Answer::Ready { port, .. })) => {
                    server.port = port;
                    Ok(server)
                }
                Ok(Some(Answer::Failed(error))) => Err(Failure::NoStart(error)),
                Ok(_) => Err(Failure::NoStart(server.last_words())),
                Err(_) => Err(Failure::Hangs),
            };
        }
    }

    async fn order(&mut self, order: &Order) -> Result<(), Failure> {
        let mut line = serde_json::to_string(order).unwrap_or_default();
        line.push('\n');
        match timeout(ANSWER_TIME, self.stdin.write_all(line.as_bytes())).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => {
                // Its last words may still be on their way.
                let _ = timeout(Duration::from_secs(2), self.child.wait()).await;
                Err(Failure::Crashed(self.last_words()))
            }
            Err(_) => Err(Failure::Hangs),
        }
    }

    async fn command(&mut self, command: String) -> Result<(), Failure> {
        self.order(&Order::Command(command)).await
    }

    async fn report(&mut self) -> Result<ServerReport, Failure> {
        self.order(&Order::Report).await?;
        match timeout(ANSWER_TIME, self.answers.recv()).await {
            Ok(Some(Answer::Report(report))) => Ok(report),
            Ok(_) => Err(Failure::Crashed(self.last_words())),
            Err(_) => Err(Failure::Hangs),
        }
    }

    fn last_words(&self) -> String {
        let lines = self
            .last_lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        lines.iter().fold(String::new(), |mut words, line| {
            let _ = writeln!(words, "{line}");
            words
        })
    }
}

/// What to add to a column of the tile to get to the place with this number.
const fn site(index: u32) -> (i32, i32) {
    (
        FIRST_SITE + (index % SITES_PER_ROW) as i32 * SITE_DISTANCE,
        FIRST_SITE + (index / SITES_PER_ROW) as i32 * SITE_DISTANCE,
    )
}

fn spread_out(columns: &[(i32, i32)], count: usize) -> Vec<(i32, i32)> {
    let step = (columns.len() / count.max(1)).max(1);
    columns.iter().copied().step_by(step).take(count).collect()
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn memory_runs_out(reserve: u64) {
    let mut watch = interval(MEMORY_WATCH);
    watch.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        watch.tick().await;
        if machine::memory().free < reserve {
            return;
        }
    }
}

impl Step {
    /// A number of players that the server did not even let finish the measurement.
    pub fn broken(players: u32, reason: String) -> Self {
        Self {
            verdict: Verdict::Broken(reason),
            ..Self::empty(players)
        }
    }
}
