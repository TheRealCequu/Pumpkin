mod bot;
mod connection;
mod measurement;
mod movement;
mod packet_filter;
mod report;

use std::{
    net::SocketAddr,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use clap::Parser;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    runtime,
    sync::{mpsc, watch},
    task::JoinSet,
    time::{interval, sleep},
};

use crate::{
    bot::{BotOptions, Phase, Progress, Software},
    movement::Behaviour,
    report::Summary,
};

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
    /// How many of the bots measure the ticks of the server, the first ones. All by default.
    /// Every one of them sends another 51 packets per second.
    #[arg(long)]
    measuring: Option<u32>,
    /// What the bots play on.
    #[arg(long, value_enum, default_value_t = Software::Phynix)]
    software: Software,
    /// Bots that connect per second. No more than that log in at the same time.
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..))]
    join_rate: u32,
    /// Seconds the bots already move before the measurement.
    #[arg(long, default_value_t = 0)]
    warm_up: u64,
    /// Start on a line on stdin instead of when all chunks have arrived. Another one ends the
    /// game after the measurement, so that the server can be examined with its players.
    #[arg(long)]
    wait_for_start: bool,
    /// Threads for all bots together.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..))]
    threads: u16,
}

#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command line tool: the summary goes to stdout, progress to stderr"
)]
fn main() -> ExitCode {
    let args = Args::parse();
    let runtime = runtime::Builder::new_multi_thread()
        .worker_threads(args.threads.into())
        .enable_all()
        .build();
    let summary = match runtime {
        Ok(runtime) => runtime.block_on(play(args)),
        Err(err) => {
            eprintln!("Failed to start the runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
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

#[expect(clippy::print_stderr, reason = "progress of a command line tool")]
async fn play(args: Args) -> Summary {
    let (events, mut new_events) = mpsc::unbounded_channel();
    let progress = Arc::new(Progress::new(args.join_rate as usize, events));
    let (phase, phase_receiver) = watch::channel(Phase::Settle);

    let mut bots = JoinSet::new();
    let started = Instant::now();
    for index in 0..args.bots {
        let options = BotOptions {
            address: args.address,
            name: format!("{}{index}", args.name_prefix),
            view_distance: args.view_distance,
            behaviour: args.behaviour,
            radius: args.radius,
            seed: u64::from(index),
            join_at: started + Duration::from_secs(1) * index / args.join_rate,
            measures: args.measuring.is_none_or(|measuring| index < measuring),
            software: args.software,
        };
        let progress = progress.clone();
        let phase = phase_receiver.clone();
        bots.spawn(async move { bot::run(options, phase, &progress).await });
    }
    drop(phase_receiver);

    let mut start = BufReader::new(tokio::io::stdin()).lines();
    let mut status = interval(STATUS_INTERVAL);
    loop {
        tokio::select! {
            _ = start.next_line(), if args.wait_for_start => break,
            Some(event) = new_events.recv() => eprintln!("{event}"),
            _ = status.tick() => {
                eprintln!("{}", progress.status());
                if !args.wait_for_start && progress.is_settled(args.bots, CHUNKS_IDLE) {
                    break;
                }
            }
        }
    }

    if args.warm_up > 0 {
        eprintln!("warming up");
        phase.send_replace(Phase::WarmUp);
        sleep(Duration::from_secs(args.warm_up)).await;
    }
    eprintln!("measuring");
    let started = Instant::now();
    phase.send_replace(Phase::Measure);
    sleep(Duration::from_secs(args.duration)).await;
    phase.send_replace(Phase::Measured);
    let seconds = started.elapsed().as_secs_f64();
    eprintln!("measured");
    if args.wait_for_start {
        let _ = start.next_line().await;
    }
    phase.send_replace(Phase::Stop);

    let mut reports = bots.join_all().await;
    while let Ok(event) = new_events.try_recv() {
        eprintln!("{event}");
    }
    reports.sort_by_key(|report| report.index);
    Summary::new(seconds, progress.join_seconds(), reports)
}
