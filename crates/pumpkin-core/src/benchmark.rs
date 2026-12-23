//! The benchmark for a running server: `phynix --benchmark` as a process of its own, with its
//! messages passed on. Whoever calls [`request`] checks that only operators and the console can.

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

/// How long the question of [`Request::Ask`] can be answered.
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Says what the benchmark does to the players who are online and how to start it.
    Ask,
    /// Starts it. Without a fresh [`Request::Ask`] this only asks.
    Start,
    Stop,
    /// Says how far it is, or what the last one found.
    Status,
}

#[derive(Default)]
struct State {
    asked: Option<Instant>,
    /// Ends the benchmark when something is sent or it is dropped.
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

/// The one entrance for commands and menus. `tell` gets the answer at once, and after
/// [`Request::Start`] also the progress and the result, over many minutes.
pub fn request(
    server: &Server,
    request: Request,
    tell: impl Fn(TextComponent) + Send + Sync + 'static,
) {
    let mut state = state();
    match request {
        Request::Ask | Request::Start if state.running.is_some() => {
            drop(state);
            tell(text("A benchmark is already running.").embers());
        }
        Request::Start if state.asked.is_some_and(|at| at.elapsed() < ANSWER_TIME) => {
            state.asked = None;
            state.progress = None;
            state.result.clear();
            let (stop, stopped) = mpsc::channel(1);
            state.running = Some(stop);
            drop(state);
            server.spawn_task(async move {
                let _running = Running;
                if let Err(error) = run(stopped, &tell).await {
                    let reason = format!("The benchmark can't be started: {error}");
                    tell(TextComponent::text(reason).embers());
                }
            });
        }
        Request::Ask | Request::Start => {
            state.asked = Some(Instant::now());
            drop(state);
            tell(question(server.get_player_count()).flame());
        }
        Request::Stop => {
            let running = state.running.clone();
            drop(state);
            if let Some(running) = running {
                let _ = running.try_send(());
                tell(text("Stopping the benchmark.").flame());
            } else {
                tell(text("No benchmark is running.").embers());
            }
        }
        Request::Status => {
            let running = state.running.is_some();
            let progress = state.progress.clone();
            let result = state.result.clone();
            drop(state);
            if running {
                tell(progress.unwrap_or_else(|| text("The benchmark is starting.").flame()));
            } else if result.is_empty() {
                tell(text("No benchmark ran since the server started.").flame());
            } else {
                result.into_iter().for_each(tell);
            }
        }
    }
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
