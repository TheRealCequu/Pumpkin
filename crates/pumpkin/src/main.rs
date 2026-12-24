#![deny(clippy::unwrap_used)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
// Don't warn on event sending macros
#![recursion_limit = "512"]

#[cfg(target_os = "wasi")]
compile_error!("Compiling for WASI targets is not supported!");

use std::{
    backtrace::{Backtrace, BacktraceStatus},
    io,
    panic::PanicHookInfo,
    process::exit,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ThreadId},
};
#[cfg(not(any(unix, windows)))]
use tokio::signal::ctrl_c;
#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};
#[cfg(windows)]
use tokio::signal::windows;

use pumpkin_core::{
    CRASH_REPORT, SERVER_IS_STOPPING, SHOULD_STOP, containment,
    crash::{CrashReport, FullBacktrace},
    stop_or_exit_server, stop_server,
};

use pumpkin::{StartupCommand, benchmark, parse_startup_command};
use pumpkin_util::text::TextComponent;
use tracing::warn;

mod dedicated_server;
mod game_test_server;

// The headers of glibc 2.38 and newer rename these two in AWS-LC. Leading them back to the old
// functions keeps glibc 2.35 (Ubuntu 22.04) enough to run a server that was built on a newer system.
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
std::arch::global_asm!(
    ".globl __isoc23_strtol, __isoc23_sscanf",
    "__isoc23_strtol: jmp strtol@PLT",
    "__isoc23_sscanf: jmp sscanf@PLT",
);
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"))]
std::arch::global_asm!(
    ".globl __isoc23_strtol, __isoc23_sscanf",
    "__isoc23_strtol: b strtol",
    "__isoc23_sscanf: b sscanf",
);

static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[expect(
    clippy::print_stderr,
    reason = "startup arguments are parsed before logging is initialized"
)]
fn warn_unknown_startup_arg(arg: &str) {
    eprintln!("Warning: ignoring unknown startup argument {arg:?}");
}

// WARNING: All rayon calls from the tokio runtime must be non-blocking! This includes things
// like `par_iter`. These should be spawned in the the rayon pool and then passed to the tokio
// runtime with a channel! See `Level::fetch_chunks` as an example!
#[tokio::main]
async fn main() {
    let command = match parse_startup_command(std::env::args().skip(1), warn_unknown_startup_arg) {
        Ok(command) => command,
        Err(error) => error.exit(),
    };

    initialize_runtime();
    if let Err(err) = setup_sighandler() {
        tracing::error!("Unable to setup signal handlers: {err}");
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("PHYNIX_STARTER").is_some() {
        stop_with_starter();
    }

    match command {
        StartupCommand::DedicatedServer(options) => dedicated_server::run(options).await,
        StartupCommand::GameTestServer(options) => {
            if let Err(error) = game_test_server::run(options).await {
                tracing::error!(
                    "{}",
                    TextComponent::text(error).embers().to_pretty_console()
                );
                exit(1);
            }
        }
        StartupCommand::Benchmark(options) => exit(benchmark::run(options).await),
        StartupCommand::BenchmarkServer => benchmark::server::run().await,
    }
}

/// Some panels kill the Java process of `server.jar`. Without it nobody could stop this server.
#[cfg(target_os = "linux")]
fn stop_with_starter() {
    // SAFETY: this only names the signal that the kernel sends when the parent dies.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
}

fn initialize_runtime() {
    let _ = MAIN_THREAD.set(thread::current().id());

    // reqwest uses `rustls-no-provider`, so install AWS-LC before creating clients.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Initialize global Rayon thread pool with named worker threads
    let _ = rayon::ThreadPoolBuilder::new()
        .thread_name(|i| format!("Rayon-Worker-{i}"))
        .start_handler(|_| pumpkin_world::thread_priority::give_way_to_ticks())
        .build_global();

    // Set the panic handler.
    std::panic::set_hook(Box::new(handle_panic));

    #[cfg(feature = "console-subscriber")]
    console_subscriber::init();
}

#[derive(Clone, Copy)]
enum SignalAction {
    Interrupt,
    #[cfg(any(unix, windows))]
    Shutdown,
}

fn handle_signal(action: SignalAction) {
    let already_stopping =
        SHOULD_STOP.load(Ordering::Acquire) || SERVER_IS_STOPPING.load(Ordering::Acquire);

    match action {
        SignalAction::Interrupt => {
            // Ctrl+C reaches the starter of `server.jar` too, which passes it on as SIGTERM. So only
            // a second interrupt means that somebody doesn't want to wait for the save.
            let again = INTERRUPTED.swap(true, Ordering::AcqRel);
            let message = match (again, already_stopping) {
                (true, _) => "Received another interrupt signal; forcing exit...",
                (false, true) => "The server is already stopping. Interrupt again to exit unsaved.",
                (false, false) => "Received interrupt signal; stopping server...",
            };
            warn!(
                "{}",
                TextComponent::text(message).embers().to_pretty_console()
            );
            if again {
                stop_or_exit_server();
            } else {
                stop_server();
            }
        }
        #[cfg(any(unix, windows))]
        SignalAction::Shutdown => {
            if already_stopping {
                return;
            }
            warn!(
                "{}",
                TextComponent::text("Received termination signal; stopping server...")
                    .embers()
                    .to_pretty_console()
            );
            stop_server();
        }
    }
}

fn handle_panic(panic_info: &PanicHookInfo<'_>) {
    if containment::on_panic(panic_info) {
        return;
    }

    // Generate a crash report.
    let crash_report = {
        // We capture the backtraces here, and not in the
        // crash report, so that the backtrace doesn't show
        // the CrashReport's `new` function.
        let captured_backtrace = Backtrace::capture();
        let full_backtrace = if captured_backtrace.status() == BacktraceStatus::Captured {
            FullBacktrace::Captured
        } else {
            FullBacktrace::ForceCaptured(Backtrace::force_capture())
        };

        CrashReport::new(panic_info, captured_backtrace, full_backtrace)
    };

    let payload = panic_info.payload();

    if is_main_thread() {
        // It's the first panic;
        // We cannot gracefully shut down as the main thread
        // has panicked. However, we can still generate the crash report.

        if let Some(crash_report) = try_set_crash_report(crash_report) {
            crash_report.print_to_console();
            crash_report.save_and_log();

            tracing::error!(
                "{}",
                TextComponent::text("Aborting due to the main thread panicking.")
                    .embers()
                    .to_pretty_console()
            );
        } else {
            // It's a subsequent panic.
            tracing::error!(
                "{}: {}",
                TextComponent::text(
                    "The main thread panicked while stopping the server; aborting."
                )
                .embers()
                .bold()
                .to_pretty_console(),
                payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("<unknown>")
            );
        }

        exit(1);
    }

    if try_set_crash_report(crash_report).is_some() {
        // It's the first panic; let's stop the server.
        stop_server();
    } else {
        // It's a subsequent panic; let's just alert about it.
        tracing::error!(
            "{}: {}",
            TextComponent::text("Encountered panic while shutting down")
                .embers()
                .bold()
                .to_pretty_console(),
            payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<unknown>")
        );
    }
}

fn is_main_thread() -> bool {
    Some(&thread::current().id()) == MAIN_THREAD.get()
}

/// Returns `Some` if the crash report was successfully set. That
/// means it is the first panic, and it must be logged and saved later.
///
/// Returns `None` otherwise as the panic is subsequent.
fn try_set_crash_report(crash_report: CrashReport) -> Option<&'static CrashReport> {
    if !SERVER_IS_STOPPING.load(Ordering::Acquire) && CRASH_REPORT.set(crash_report).is_ok() {
        CRASH_REPORT.get()
    } else {
        None
    }
}

// CTRL_LOGOFF_EVENT is intentionally omitted: Windows sends it to background console services
// whenever any interactive/RDP user logs off.
#[cfg(windows)]
fn setup_sighandler() -> io::Result<()> {
    let mut ctrl_c = windows::ctrl_c()?;
    let mut ctrl_break = windows::ctrl_break()?;
    let mut ctrl_close = windows::ctrl_close()?;
    let mut ctrl_shutdown = windows::ctrl_shutdown()?;

    tokio::spawn(async move {
        loop {
            let action = tokio::select! {
                Some(()) = ctrl_c.recv() => SignalAction::Interrupt,
                Some(()) = ctrl_break.recv() => SignalAction::Interrupt,
                Some(()) = ctrl_close.recv() => SignalAction::Shutdown,
                Some(()) = ctrl_shutdown.recv() => SignalAction::Shutdown,
                else => break,
            };
            handle_signal(action);
        }
    });

    Ok(())
}

#[cfg(not(any(unix, windows)))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "matches unix and windows setup_sighandler signature"
)]
fn setup_sighandler() -> io::Result<()> {
    tokio::spawn(async {
        while ctrl_c().await.is_ok() {
            handle_signal(SignalAction::Interrupt);
        }
    });

    Ok(())
}

#[cfg(unix)]
async fn recv_optional_signal(signal: Option<&mut Signal>) -> Option<()> {
    if let Some(sig) = signal {
        sig.recv().await
    } else {
        std::future::pending().await
    }
}

#[cfg(unix)]
fn setup_sighandler() -> io::Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;
    // LXC/Proxmox (`pct stop` / `lxc-stop`) and UPS daemons send SIGPWR for graceful shutdown.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let mut power = Some(signal(SignalKind::from_raw(libc::SIGPWR))?);
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let mut power: Option<Signal> = None;

    tokio::spawn(async move {
        loop {
            let action = tokio::select! {
                Some(()) = interrupt.recv() => SignalAction::Interrupt,
                Some(()) = hangup.recv() => SignalAction::Shutdown,
                Some(()) = terminate.recv() => SignalAction::Shutdown,
                Some(()) = recv_optional_signal(power.as_mut()) => SignalAction::Shutdown,
                else => break,
            };
            handle_signal(action);
        }
    });

    Ok(())
}
