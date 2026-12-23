//! The console of the process: what somebody types into it or a panel sends.

use std::{
    io::{BufRead, ErrorKind, stdin},
    sync::{Arc, Condvar, Mutex, PoisonError, atomic::Ordering},
    thread,
    time::Duration,
};

use pumpkin_config::CommandsConfig;
use rustyline::{Editor, error::ReadlineError, history::FileHistory};
use tokio::{runtime::Handle, select, sync::mpsc};
use tracing::{debug, error, info, warn};

use crate::{
    LOGGER_IMPL, SHOULD_STOP, STOP_INTERRUPT,
    command::{self, context::command_source::Origin},
    logging::PumpkinCommandCompleter,
    plugin::server::server_command::ServerCommandEvent,
    server::Server,
    stop_or_exit_server, stop_server,
};

/// How many lines may wait for the ones before them.
const WAITING_LINES: usize = 1024;

/// A command that takes this long may never end.
const COMMAND_PATIENCE: Duration = Duration::from_secs(5);

/// Opened, but there is no server yet that runs the commands.
static WAITING: Mutex<Option<Console>> = Mutex::new(None);

struct Console {
    lines: mpsc::Receiver<String>,
    done: Arc<Done>,
    completer: Option<PumpkinCommandCompleter>,
}

/// Counts the commands that ended.
#[derive(Default)]
struct Done {
    commands: Mutex<usize>,
    changed: Condvar,
}

impl Done {
    fn add_one(&self) {
        *self.commands.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.changed.notify_all();
    }

    /// Waits for the command with this number, as long as others before it end in time.
    fn wait_for(&self, number: usize) -> bool {
        let mut commands = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        while *commands < number {
            let before = *commands;
            commands = self
                .changed
                .wait_timeout_while(commands, COMMAND_PATIENCE, |now| *now == before)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            if *commands == before {
                return false;
            }
        }
        true
    }
}

/// Hands the lines over to the server.
struct Input {
    lines: mpsc::Sender<String>,
    done: Arc<Done>,
    sent: usize,
}

impl Input {
    /// Returns whether somebody still wants more lines.
    fn send(&mut self, line: String) -> bool {
        self.sent += 1;
        if is_stop(&line) {
            let (done, number) = (Arc::clone(&self.done), self.sent);
            // Panels stop the server this way. It has to work while it still starts and while
            // another command hangs.
            thread::spawn(move || {
                if !done.wait_for(number) && !STOP_INTERRUPT.is_cancelled() {
                    warn!("The server is busy with something else. Stopping it anyway");
                    stop_server();
                }
            });
        }
        self.lines.blocking_send(line).is_ok()
    }
}

fn is_stop(line: &str) -> bool {
    let command = line.trim().trim_start_matches('/');
    command.strip_prefix("minecraft:").unwrap_or(command) == "stop"
}

/// The process can end while the editor waits for a key, with the terminal still in its mode.
#[cfg(unix)]
fn restore_terminal_at_exit() {
    static BEFORE: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

    extern "C" fn restore() {
        if let Some(before) = BEFORE.get() {
            // SAFETY: the pointer is valid, and the function only reads from it.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, before) };
        }
    }

    let mut before = std::mem::MaybeUninit::uninit();
    // SAFETY: tcgetattr has filled the value if it returns 0. `restore` has no arguments, doesn't
    // unwind and only uses a static, which Rust never drops.
    unsafe {
        if libc::tcgetattr(libc::STDIN_FILENO, before.as_mut_ptr()) == 0
            && BEFORE.set(before.assume_init()).is_ok()
        {
            libc::atexit(restore);
        }
    }
}

/// Starts to read the input, unless that is done already. The lines wait for [`run`].
pub fn open(config: &CommandsConfig) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if waiting.is_some() || !config.use_console {
        return;
    }
    let Some((wrapper, _, _)) = LOGGER_IMPL.wait() else {
        return;
    };
    let (sender, lines) = mpsc::channel(WAITING_LINES);
    let done = Arc::default();
    let input = Input {
        lines: sender,
        done: Arc::clone(&done),
        sent: 0,
    };
    let completer = if let Some(editor) = wrapper.take_readline() {
        #[cfg(unix)]
        restore_terminal_at_exit();
        let completer = editor.helper().cloned();
        if let Some(completer) = &completer {
            let _ = completer.rt.set(Handle::current());
        }
        thread::spawn(move || read_terminal(editor, input));
        completer
    } else {
        if config.use_tty {
            warn!(
                "The input is not a TTY; falling back to simple logger and ignoring `use_tty` setting"
            );
        }
        thread::spawn(move || read_stdin(input));
        None
    };
    *waiting = Some(Console {
        lines,
        done,
        completer,
    });
}

/// Runs the commands on this server from now on.
pub fn run(server: &Arc<Server>) {
    open(&server.advanced_config.commands);
    let console = WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(console) = console {
        server.spawn_task(console.run(Arc::clone(server)));
    }
}

impl Console {
    async fn run(mut self, server: Arc<Server>) {
        if let Some(completer) = &self.completer
            && let Ok(mut known) = completer.server.write()
        {
            *known = Some(Arc::clone(&server));
        }
        while !SHOULD_STOP.load(Ordering::Relaxed) {
            // stdin may never reach EOF (a pipe), so stopping must wake this up too
            let line = select! {
                line = self.lines.recv() => line,
                () = STOP_INTERRUPT.cancelled() => None,
            };
            let Some(line) = line else {
                break;
            };
            run_command(&server, &line).await;
            self.done.add_one();
        }
        self.lines.close();
        let mut left_out = 0;
        while let Ok(line) = self.lines.try_recv() {
            left_out += usize::from(!is_stop(&line));
        }
        if left_out > 0 {
            warn!("Commands that did not run, because the server stops: {left_out}");
        }
        debug!("Stopped console commands task");
    }
}

/// Runs what somebody typed into the console.
async fn run_command(server: &Arc<Server>, line: &str) {
    // Plugins get this one.
    let shown = command::commands::phynix::hide_secret(line);
    let event = ServerCommandEvent::new(shown.clone());
    let event = server.plugin_manager.fire(server, event).await;
    if event.cancelled {
        return;
    }
    let (command, origin) = if event.command == shown {
        (line, Origin::Typed)
    } else {
        // A plugin has made something else of it.
        (event.command.as_str(), Origin::Program)
    };
    let source = command::CommandSender::Console
        .into_source(server)
        .with_origin(origin);
    server
        .command_dispatcher
        .load()
        .handle_command(&source, command);
}

fn read_stdin(mut input: Input) {
    while !SHOULD_STOP.load(Ordering::Relaxed) {
        let mut line = Vec::new();
        // if no bytes were read, we may have hit EOF
        if !matches!(stdin().lock().read_until(b'\n', &mut line), Ok(1..)) {
            break;
        }
        // A panel can send another encoding, which must not end the console.
        let line = String::from_utf8_lossy(&line);
        if !line.ends_with('\n') {
            warn!("Console command was not terminated with a newline");
        }
        let command = line.trim();
        // Vanilla ignores empty console input instead of answering with an unknown-command error.
        if !command.is_empty() && !input.send(command.to_string()) {
            break;
        }
    }
}

fn read_terminal(mut rl: Editor<PumpkinCommandCompleter, FileHistory>, mut input: Input) {
    while !SHOULD_STOP.load(Ordering::Relaxed) {
        match rl.readline("$ ") {
            Ok(line) => {
                // Vanilla ignores an empty console line instead of answering with an unknown-command error.
                if line.trim().is_empty() {
                    continue;
                }
                let _ = rl.add_history_entry(line.clone());
                if !input.send(line) {
                    break;
                }
                // The answer comes before the next prompt.
                input.done.wait_for(input.sent);
            }
            Err(ReadlineError::Interrupted) => {
                info!("CTRL-C");
                stop_or_exit_server();
                break;
            }
            Err(ReadlineError::Eof) => {
                info!("CTRL-D");
                stop_server();
                break;
            }
            Err(ReadlineError::Io(err)) if err.kind() == ErrorKind::InvalidData => {
                warn!("Ignoring a console command that is not valid UTF-8");
            }
            Err(err) => {
                error!("Error reading console input: {err}");
                break;
            }
        }
    }
    if let Some((wrapper, _, _)) = LOGGER_IMPL.wait() {
        wrapper.return_readline(rl);
    }
}
