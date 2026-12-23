//! The benchmark for a running server: `phynix --benchmark` as a process of its own, with its
//! messages passed on. `/phynix benchmark` checks who may use it.

use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use pumpkin_util::text::{TextComponent, flame::SPARK};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
    time::sleep,
};

use crate::{STOP_INTERRUPT, server::Server};

/// How long the question of [`ask`] can be answered.
const ANSWER_TIME: Duration = Duration::from_secs(120);

/// How long the benchmark may take to clean up when the server stops.
const END_TIME: Duration = Duration::from_secs(10);

/// A message of the benchmark, one line of JSON on its stdout.
#[derive(Serialize, Deserialize)]
pub struct Event {
    pub kind: EventKind,
    pub text: TextComponent,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Progress,
    /// A sentence of the result.
    Done,
    /// It never started, for a reason that the person can change.
    Refused,
    Failed,
}

pub enum Status {
    Running(TextComponent),
    /// The sentences of the last result, empty when there is none.
    Idle(Vec<TextComponent>),
}

pub enum Start {
    Started,
    AlreadyRunning,
    /// Nobody was asked lately whether the players should bear it.
    NotAsked,
}

struct State {
    asked: Option<Instant>,
    /// Ends the benchmark when something is sent.
    running: Option<mpsc::Sender<()>>,
    progress: Option<TextComponent>,
    result: Vec<TextComponent>,
}

/// Forgets the running benchmark when it is dropped.
struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        state().running = None;
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    asked: None,
    running: None,
    progress: None,
    result: Vec::new(),
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[must_use]
pub fn status() -> Status {
    let state = state();
    if state.running.is_none() {
        return Status::Idle(state.result.clone());
    }
    let starting = || text("The benchmark is starting.").flame();
    Status::Running(state.progress.clone().unwrap_or_else(starting))
}

/// What a benchmark does to the players who are online. After it was shown, [`start`] works for
/// two minutes.
#[must_use]
pub fn ask(server: &Server) -> TextComponent {
    state().asked = Some(Instant::now());
    question(server.get_player_count())
}

/// Starts a benchmark. `tell` gets the progress and the result, over many minutes.
pub fn start(server: &Server, tell: impl Fn(TextComponent) + Send + Sync + 'static) -> Start {
    let mut state = state();
    if state.running.is_some() {
        return Start::AlreadyRunning;
    }
    if state
        .asked
        .take()
        .is_none_or(|at| at.elapsed() > ANSWER_TIME)
    {
        return Start::NotAsked;
    }
    let (stop, stopped) = mpsc::channel(1);
    state.running = Some(stop);
    state.progress = None;
    state.result.clear();
    drop(state);
    server.spawn_task(async move {
        let _running = Running;
        if let Err(error) = run(stopped, &tell).await {
            let reason = format!("The benchmark can't be started: {error}");
            tell(TextComponent::text(reason).embers());
        }
    });
    Start::Started
}

/// Returns whether there was a benchmark to stop.
#[must_use]
pub fn stop() -> bool {
    let running = state().running.clone();
    running.is_some_and(|running| {
        // A full channel means that it is stopping already.
        let _ = running.try_send(());
        true
    })
}

fn question(online: usize) -> TextComponent {
    let start = text(
        "The benchmark needs the whole machine for about 15 to 30 minutes. Your world and settings stay as they are. ",
    );
    if online == 0 {
        start.add_child(text(
            "Nobody is online now. Whoever joins meanwhile will feel lag.",
        ))
    } else {
        start
            .add_child(TextComponent::text(online.to_string()).color_rgb(SPARK))
            .add_child(text(if online == 1 {
                " player is online and will feel heavy lag."
            } else {
                " players are online and will feel heavy lag."
            }))
    }
}

/// Runs the benchmark to its end. When this server dies, the benchmark sees the end of its stdin
/// and cleans up.
async fn run(
    mut stopped: mpsc::Receiver<()>,
    tell: &(impl Fn(TextComponent) + Send + Sync),
) -> std::io::Result<()> {
    let mut command = Command::new(own_binary());
    command
        .args(["--benchmark", "--benchmark-events"])
        // It would end with the thread that starts it, which can be soon.
        .env_remove("PHYNIX_STARTER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Ctrl+C only reaches this server, whose end the benchmark notices.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Ok(());
    };
    let mut lines = BufReader::new(stdout).lines();
    let mut finished = false;
    let mut server_stops = false;
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line?,
            // Hanging, it must not keep the server from saving. Its test server cleans up.
            () = sleep(END_TIME), if server_stops => {
                child.start_kill()?;
                break;
            }
            Some(()) = stopped.recv() => {
                let _ = stdin.write_all(b"stop\n").await;
                continue;
            }
            // The server waits for this task before it ends.
            () = STOP_INTERRUPT.cancelled(), if !server_stops => {
                server_stops = true;
                let _ = stdin.write_all(b"stop\n").await;
                continue;
            }
        };
        let Some(line) = line else { break };
        let Ok(event) = serde_json::from_str::<Event>(&line) else {
            continue;
        };
        let mut state = state();
        if event.kind == EventKind::Progress {
            state.progress = Some(event.text.clone());
        } else {
            finished = true;
            state.result.push(event.text.clone());
        }
        drop(state);
        tell(event.text);
    }
    child.wait().await?;
    if !finished {
        // Killed from outside, most likely because the memory ran out. Its test server cleans up.
        let reason = text("The benchmark was ended by the system, most likely for its memory.");
        self::state().result.push(reason.clone().embers());
        tell(reason.embers());
    }
    Ok(())
}

/// The binary that runs, even when the file was replaced for an update.
#[must_use]
pub fn own_binary() -> PathBuf {
    #[cfg(target_os = "linux")]
    return PathBuf::from("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    std::env::current_exe().unwrap_or_default()
}

fn text(text: &'static str) -> TextComponent {
    TextComponent::text(text)
}
