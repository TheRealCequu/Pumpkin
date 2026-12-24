#![cfg_attr(test, allow(clippy::unwrap_used))]

use std::io;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;

use benchmark::BenchmarkOptions;
use clap::Parser;

pub mod benchmark;
pub mod takeover;

/// Selects the server startup path.
#[derive(Debug, Eq, PartialEq)]
pub enum StartupCommand {
    DedicatedServer(DedicatedServerOptions),
    GameTestServer(GameTestOptions),
    Benchmark(BenchmarkOptions),
    /// The test server of a benchmark, which starts it itself.
    BenchmarkServer,
}

/// Holds the options for a `GameTest` server run.
#[derive(Debug, Eq, PartialEq)]
pub struct GameTestOptions {
    pub universe: PathBuf,
    pub report: Option<PathBuf>,
    pub tests: Option<String>,
    pub verify: bool,
    pub repeat_count: i32,
    pub packs: Option<PathBuf>,
}

#[derive(Parser)]
#[command(name = "phynix")]
struct GameTestArgs {
    /// The path to the test server world. Only empty or marked `GameTest` folders are replaced.
    #[arg(long, default_value = "gametestserver")]
    universe: PathBuf,
    /// Exports results in a JUnit-like XML report (default: report.xml).
    #[arg(long, num_args = 0..=1, default_missing_value = "report.xml")]
    report: Option<PathBuf>,
    /// Which test(s) to run (namespaced ID selector using wildcards). Empty means run all.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    tests: Option<String>,
    /// Runs the tests specified with `test` or `testNamespace` 100 times for each 90 degree rotation step.
    #[arg(long)]
    verify: bool,
    /// Runs each of the specified tests this many times.
    #[arg(
        long = "repeatCount",
        default_value_t = 1,
        value_parser = clap::value_parser!(i32).range(1..)
    )]
    repeat_count: i32,
    /// A folder of datapacks to include in the world.
    #[arg(long)]
    packs: Option<PathBuf>,
}

/// Holds the recognised options for dedicated startup.
#[derive(Debug, Eq, Parser, PartialEq)]
#[command(name = "phynix", version, disable_help_flag = true)]
#[command(after_help = "Without options it starts the server in this folder.\n\
    --benchmark measures how many players this machine can take, --benchmark --help says how.")]
pub struct DedicatedServerOptions {
    /// Convert the chunks of the main world with its Nether and End to this format (anvil, linear
    /// or pump) and exit. Set type under world.chunk in phynix.toml to the same format, or the next
    /// start converts them back.
    #[arg(long = "convert-world")]
    pub convert_world: Option<String>,
    /// Write the settings files and exit.
    #[arg(long = "init-settings", alias = "initSettings")]
    pub init_settings: bool,
    /// Bring all chunks to the current version before the start.
    #[arg(long = "force-upgrade", alias = "forceUpgrade")]
    pub force_upgrade: bool,
    /// Take over the files of the server that ran here before, although there are settings already.
    #[arg(long = "take-over")]
    pub take_over: bool,
    /// The port for Java Edition, instead of the one in the configuration.
    #[arg(short, long)]
    pub port: Option<u16>,
    /// The address of this machine to listen on, instead of the ones in the configuration.
    #[arg(short = 'h', long, value_parser = resolve_host)]
    pub host: Option<IpAddr>,
    /// Print this help and exit.
    #[arg(long, action = clap::ArgAction::HelpShort)]
    help: Option<bool>,
}

fn resolve_host(host: &str) -> io::Result<IpAddr> {
    let mut addresses = (host, 0).to_socket_addrs()?;
    let address = addresses.next().ok_or(io::ErrorKind::NotFound)?;
    Ok(address.ip())
}

fn parse_dedicated_args(
    args: Vec<String>,
    mut warn_unknown: impl FnMut(&str),
) -> Result<DedicatedServerOptions, clap::Error> {
    let mut known = vec!["phynix".to_string()];
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        let (flag, inline_value) = arg
            .split_once('=')
            .map_or((arg.as_str(), false), |(flag, _)| (flag, true));
        match flag {
            // Start commands of other servers have an address after it.
            "-h" if args.peek().is_none_or(|next| next.starts_with('-')) => {
                known.push("--help".to_owned());
            }
            "--convert-world" | "-p" | "--port" | "-h" | "--host" => {
                known.push(arg);
                if !inline_value {
                    known.extend(args.next_if(|value| !value.starts_with('-')));
                }
            }
            "--init-settings" | "--initSettings" | "--force-upgrade" | "--forceUpgrade"
            | "--take-over" | "--help" | "--version" | "-V" => {
                known.push(arg);
            }
            // Without a window, the server has none anyway.
            "nogui" | "--nogui" => {}
            _ => warn_unknown(&arg),
        }
    }
    DedicatedServerOptions::try_parse_from(known)
}

/// Leaves out what panels and `server.jar` add to every start.
fn without_start_command(args: Vec<String>) -> Vec<String> {
    let mut left = Vec::new();
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        let has_value = args.peek().is_some_and(|next| !next.starts_with('-'));
        match arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag) {
            "nogui" | "--nogui" => {}
            "-h" if !has_value => left.push(arg),
            "-p" | "--port" | "-h" | "--host" => {
                if has_value && !arg.contains('=') {
                    args.next();
                }
            }
            _ => left.push(arg),
        }
    }
    left
}

/// Selects the benchmark for `--benchmark` and `GameTest` mode when `--tests` is
/// present and parses its options.
/// Unknown dedicated server arguments are reported through `warn_unknown`.
pub fn parse_startup_command(
    args: impl IntoIterator<Item = String>,
    warn_unknown: impl FnMut(&str),
) -> Result<StartupCommand, clap::Error> {
    let args: Vec<String> = args.into_iter().collect();
    if args.iter().any(|arg| arg == benchmark::SERVER_FLAG) {
        return Ok(StartupCommand::BenchmarkServer);
    }
    if args.iter().any(|arg| arg == "--benchmark") {
        let args = std::iter::once("phynix".to_string()).chain(without_start_command(args));
        return BenchmarkOptions::try_parse_from(args).map(StartupCommand::Benchmark);
    }
    if !args
        .iter()
        .any(|arg| arg == "--tests" || arg.starts_with("--tests="))
    {
        return parse_dedicated_args(args, warn_unknown).map(StartupCommand::DedicatedServer);
    }

    let options = GameTestArgs::try_parse_from(std::iter::once("phynix".to_string()).chain(args))?;
    Ok(StartupCommand::GameTestServer(GameTestOptions {
        universe: options.universe,
        report: options.report,
        tests: options.tests,
        verify: options.verify,
        repeat_count: options.repeat_count,
        packs: options.packs,
    }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{GameTestOptions, StartupCommand, parse_startup_command};

    #[test]
    fn dedicated_startup_ignores_unknown_arguments() {
        let args = [
            "nogui",
            "--convert-world",
            "anvil",
            "--unknown-option",
            "--port",
            "25570",
            "-h",
            "127.0.0.2",
            "--initSettings",
        ];
        let mut reported = Vec::new();
        let command = parse_startup_command(args.into_iter().map(str::to_owned), |arg| {
            reported.push(arg.to_owned());
        });
        assert!(matches!(
            command,
            Ok(StartupCommand::DedicatedServer(options))
                if options.convert_world.as_deref() == Some("anvil")
                    && options.port == Some(25570)
                    && options.host == Some([127, 0, 0, 2].into())
                    && options.init_settings
        ));
        assert_eq!(reported, ["--unknown-option"]);
    }

    #[test]
    fn benchmark_starts_with_the_start_command_of_a_server() {
        let parse = |args: &str| {
            parse_startup_command(args.split(' ').map(str::to_owned), |arg| {
                assert_eq!(arg, "");
            })
            .ok()
        };
        let plain = parse("--benchmark --players 5");
        assert!(matches!(plain, Some(StartupCommand::Benchmark(_))));
        for args in [
            "--port 25565 --host 0.0.0.0 --benchmark --players 5 nogui",
            "-p=25565 --benchmark -h 0.0.0.0 --players 5",
        ] {
            assert_eq!(parse(args), plain, "{args}");
        }
        assert_eq!(parse("--benchmark --player-count 5"), None);
    }

    #[test]
    fn startup_still_rejects_invalid_known_options() {
        for args in [
            ["nogui", "--convert-world"],
            ["--port", "65536"],
            ["--tests", "--unknown-option"],
        ] {
            assert!(parse_startup_command(args.into_iter().map(str::to_owned), |_| {}).is_err());
        }
    }

    #[test]
    fn help_and_version_are_printed_instead_of_a_start() {
        use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
        for (args, expected, text) in [
            (vec!["--version"], DisplayVersion, env!("CARGO_PKG_VERSION")),
            (vec!["nogui", "-V"], DisplayVersion, "phynix"),
            (vec!["--help"], DisplayHelp, "--take-over"),
            (vec!["-h"], DisplayHelp, "--port"),
            (vec!["-h", "--port", "25570"], DisplayHelp, "--port"),
            (vec!["--tests", "--help"], DisplayHelp, "--repeatCount"),
        ] {
            let error =
                parse_startup_command(args.into_iter().map(str::to_owned), |_| {}).unwrap_err();
            assert_eq!(error.kind(), expected);
            assert!(error.to_string().contains(text), "{error}");
        }
    }

    #[test]
    fn report_flag_uses_default_or_explicit_path() {
        for (args, expected) in [
            (vec!["--tests", "--report"], "report.xml"),
            (vec!["--tests", "--report", "custom.xml"], "custom.xml"),
        ] {
            let command = parse_startup_command(args.into_iter().map(str::to_owned), |_| {});
            assert!(matches!(
                command,
                Ok(StartupCommand::GameTestServer(GameTestOptions {
                    report: Some(path),
                    ..
                })) if path == Path::new(expected)
            ));
        }
    }
}
