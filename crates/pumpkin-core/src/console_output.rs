//! Writes to the console on a thread of its own. A panel that stops reading would otherwise stop
//! every thread that logs something, and with it the server.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustyline::ExternalPrinter;

/// How much text waits for a console that doesn't read.
const MAX_WAITING_BYTES: usize = 4 * 1024 * 1024;
/// How long the end of the process waits for the console.
const LAST_WAIT: Duration = Duration::from_secs(3);
/// How long the line editor gets to print what it already took.
const EDITOR_WAIT: Duration = Duration::from_millis(100);

type Printer = Box<dyn ExternalPrinter + Send>;

enum Target {
    /// Above the line that somebody is typing.
    Editor(Printer),
    Stdout,
}

static OUTPUT: LazyLock<Arc<Output>> = LazyLock::new(|| {
    let output = Arc::new(Output::default());
    let mut printer = None;
    output.clone().start(move |text, new_target| {
        match new_target {
            Some(Target::Editor(new)) => printer = Some(new),
            Some(Target::Stdout) if printer.take().is_some() => {
                std::thread::sleep(EDITOR_WAIT);
                write(None, "\r\x1b[K");
            }
            _ => {}
        }
        write(printer.as_mut(), text);
    });
    // SAFETY: the function has no arguments, doesn't unwind and only uses statics, which Rust
    // never drops.
    unsafe { libc::atexit(flush_at_exit) };
    output
});

extern "C" fn flush_at_exit() {
    flush();
}

#[derive(Default)]
struct Output {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<String>,
    waiting_bytes: usize,
    is_writing: bool,
    dropped: usize,
    new_target: Option<Target>,
}

impl State {
    fn push(&mut self, text: String) {
        self.waiting_bytes += text.len();
        self.waiting.push_back(text);
    }

    /// Says where something is missing.
    fn push_dropped(&mut self) {
        let dropped = std::mem::take(&mut self.dropped);
        if dropped > 0 {
            self.push(format!(
                "Messages missing here, because the console didn't read them: {dropped}\n"
            ));
        }
    }
}

impl Output {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn print(&self, text: String) {
        let mut state = self.lock();
        if state.waiting_bytes + text.len() > MAX_WAITING_BYTES {
            state.dropped += 1;
            return;
        }
        state.push_dropped();
        state.push(text);
        drop(state);
        self.changed.notify_all();
    }

    fn flush(&self, longest: Duration) {
        let _ = self
            .changed
            .wait_timeout_while(self.lock(), longest, |state| {
                state.is_writing || !state.waiting.is_empty()
            });
    }

    fn start(self: Arc<Self>, mut write: impl FnMut(&str, Option<Target>) + Send + 'static) {
        std::thread::spawn(move || {
            let mut state = self.lock();
            loop {
                if state.waiting.is_empty() {
                    state.push_dropped();
                }
                let Some(text) = state.waiting.pop_front() else {
                    state.is_writing = false;
                    self.changed.notify_all();
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                };
                state.waiting_bytes -= text.len();
                state.is_writing = true;
                let new_target = state.new_target.take();
                drop(state);
                write(&text, new_target);
                state = self.lock();
            }
        });
    }
}

fn write(printer: Option<&mut Printer>, text: &str) {
    let Some(printer) = printer else {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
        return;
    };
    for line in text.split_inclusive('\n') {
        if printer.print(line.to_string()).is_err() {
            let mut stdout = io::stdout().lock();
            let _ = stdout.write_all(line.as_bytes());
            let _ = stdout.flush();
        }
    }
}

/// Puts a text with its line breaks behind everything that was printed before. Never waits for
/// the console.
pub fn print(text: String) {
    OUTPUT.print(text);
}

/// Prints above the line that somebody is typing from now on.
pub fn use_printer(printer: Printer) {
    OUTPUT.lock().new_target = Some(Target::Editor(printer));
}

/// The process ends soon. The line editor could still have the last lines then, so they go straight
/// to the console.
pub fn stop_using_printer() {
    OUTPUT.lock().new_target = Some(Target::Stdout);
}

/// Waits a moment until the console has everything.
pub fn flush() {
    OUTPUT.flush(LAST_WAIT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_console_that_does_not_read_stops_nobody() {
        let output = Arc::new(Output::default());
        let (go, wait) = channel::<()>();
        let written = Arc::new(Mutex::new(Vec::new()));
        let console = written.clone();
        output.clone().start(move |text, _| {
            // Fails when the test lets go, and from then on the console reads.
            let _ = wait.recv();
            console.lock().unwrap().push(text.trim_end().to_string());
        });

        let long = "x".repeat(MAX_WAITING_BYTES / 4);
        output.print("first\n".to_string());
        for number in 0..10 {
            output.print(format!("{number}{long}\n"));
        }
        output.flush(Duration::from_millis(10));
        assert!(written.lock().unwrap().is_empty());

        drop(go);
        output.flush(Duration::from_secs(10));
        output.print("last\n".to_string());
        output.flush(Duration::from_secs(10));
        let lines: Vec<_> = written
            .lock()
            .unwrap()
            .iter()
            .map(|line| line.replace(&long, ""))
            .collect();
        assert_eq!(
            lines,
            [
                "first",
                "0",
                "1",
                "2",
                "Messages missing here, because the console didn't read them: 7",
                "last"
            ]
        );
    }
}
