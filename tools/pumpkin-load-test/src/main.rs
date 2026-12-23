mod bot;
mod movement;
mod report;

use std::{
    net::SocketAddr,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use clap::Parser;
use tokio::{io::AsyncBufReadExt, sync::watch, task::JoinSet, time::sleep};

use crate::{
    bot::{BotOptions, Phase, Progress},
    movement::Behaviour,
    report::Summary,
};

const JOIN_STAGGER: Duration = Duration::from_millis(50);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
/// How long no bot may have received a chunk before the measurement starts by itself.
const CHUNKS_IDLE: Duration = Duration::from_secs(5);

/// Connects headless Java players to an offline-mode server and reports the tick rate each of
/// them sees as one JSON object on stdout.
#[derive(Parser)]
#[command(name = "pumpkin-load-test")]
struct Args {
    /// Address of the running server.
    #[arg(long, default_value = "127.0.0.1:25565")]
    address: SocketAddr,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
    bots: u32,
    /// The bots are called `<prefix>0`, `<prefix>1`, ...
    #[arg(long, default_value = "Bot")]
    name_prefix: String,
    /// Seconds to measure.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..))]
    duration: u64,
    /// What the bots do while measuring; until then they stand still.
    #[arg(long, value_enum, default_value_t = Behaviour::Walk)]
    behaviour: Behaviour,
    /// Blocks a moving bot may go away from where the server last put it.
    #[arg(long, default_value_t = 32.0)]
    radius: f64,
    /// View distance the bots ask for, in chunks.
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(i8).range(2..))]
    view_distance: i8,
    /// Start measuring on a line on stdin instead of when all chunks have arrived.
    #[arg(long)]
    wait_for_start: bool,
}

#[tokio::main]
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command line tool: the summary goes to stdout, progress to stderr"
)]
async fn main() -> ExitCode {
    let args = Args::parse();
    let progress = Arc::new(Progress::new());
    let (phase, phase_receiver) = watch::channel(Phase::Settle);

    let mut bots = JoinSet::new();
    for index in 0..args.bots {
        let options = BotOptions {
            address: args.address,
            name: format!("{}{index}", args.name_prefix),
            view_distance: args.view_distance,
            behaviour: args.behaviour,
            radius: args.radius,
            seed: u64::from(index),
        };
        let progress = progress.clone();
        let phase = phase_receiver.clone();
        bots.spawn(async move {
            sleep(JOIN_STAGGER * index).await;
            bot::run(options, phase, &progress).await
        });
    }
    drop(phase_receiver);

    if args.wait_for_start {
        let mut start = tokio::io::BufReader::new(tokio::io::stdin()).lines();
        loop {
            tokio::select! {
                _ = start.next_line() => break,
                () = sleep(STATUS_INTERVAL) => eprintln!("{}", progress.status()),
            }
        }
    } else {
        while !progress.is_settled(args.bots, CHUNKS_IDLE) {
            sleep(STATUS_INTERVAL).await;
            eprintln!("{}", progress.status());
        }
    }

    eprintln!("measuring");
    let started = Instant::now();
    phase.send_replace(Phase::Measure);
    sleep(Duration::from_secs(args.duration)).await;
    phase.send_replace(Phase::Stop);
    let seconds = started.elapsed().as_secs_f64();

    let mut reports = bots.join_all().await;
    reports.sort_by_key(|report| report.index);
    let summary = Summary::new(seconds, reports);
    match serde_json::to_string(&summary) {
        Ok(json) => println!("{json}"),
        Err(err) => {
            eprintln!("Failed to write the summary: {err}");
            return ExitCode::FAILURE;
        }
    }
    if summary.disconnected > 0 {
        eprintln!("{} bots lost their connection", summary.disconnected);
    }
    ExitCode::SUCCESS
}
