//! The test server: a normal server in a throwaway folder that takes orders on stdin.

use std::{
    collections::VecDeque,
    io::BufRead,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

use pumpkin_bot_client::ground::Ground;
use pumpkin_config::{LoadConfiguration, PumpkinConfig};
use pumpkin_core::{PumpkinServer, command::CommandSender, data::VanillaData, server::Server};
use pumpkin_data::{BlockState, dimension::Dimension};
use pumpkin_util::math::vector2::Vector2;
use pumpkin_world::{
    chunk::{ChunkData, ChunkHeightmapType},
    level::Level,
};
use serde::{Deserialize, Serialize};
use tokio::{sync::mpsc, task::JoinSet, time::interval};

use super::{folder::RunFolder, machine};

/// Starts the lines on stdout that are answers and not log messages.
pub const ANSWER: &str = "@benchmark ";
/// Heights of the ground, little endian, in the folder of the server.
pub const GROUND_FILE: &str = "ground.bin";
/// The piece of land that every place is a copy of, in chunks.
const TILE: i32 = 32;
pub const TILE_BLOCKS: i32 = TILE * 16;
/// Chunks that are generated at once.
const GENERATED_AT_ONCE: usize = 128;
/// `Server::get_tick_times_nanos_copy` keeps the last 100 ticks, that is five seconds.
/// The regions keep the ticks of the last minute.
const HISTORY: Duration = Duration::from_secs(60);
const TICK_POLL: Duration = Duration::from_secs(1);

impl Ticks {
    #[must_use]
    pub fn tps(&self) -> f64 {
        self.microseconds.len() as f64 / self.seconds
    }

    /// Seconds of work per second.
    #[must_use]
    pub fn busy(&self) -> f64 {
        let sum: f64 = self.microseconds.iter().copied().map(f64::from).sum();
        sum / 1e6 / self.seconds
    }
}

#[derive(Serialize, Deserialize)]
pub enum Order {
    Command(String),
    /// Starts a measurement.
    Mark,
    /// Asks for everything since the mark.
    Report,
}

#[derive(Serialize, Deserialize)]
pub enum Answer {
    /// Sign of life while the land is generated.
    Starting,
    Ready {
        port: u16,
        tile_seconds: f64,
    },
    Failed(String),
    Report(ServerReport),
}

#[derive(Serialize, Deserialize)]
pub struct ServerReport {
    pub seconds: f64,
    pub server_tick: Ticks,
    /// Empty when the regions are off: then the server tick does everything.
    pub regions: Vec<RegionReport>,
    pub region_threads: usize,
    pub entities: usize,
    pub loaded_chunks: usize,
}

#[derive(Serialize, Deserialize)]
pub struct RegionReport {
    pub x: i32,
    pub z: i32,
    pub chunks: usize,
    pub players: usize,
    pub entities: usize,
    pub ticks: Ticks,
}

#[derive(Serialize, Deserialize)]
pub struct Ticks {
    /// How long these ticks were logged.
    pub seconds: f64,
    /// Length of every tick.
    pub microseconds: Vec<u32>,
}

#[expect(clippy::print_stdout, reason = "the benchmark reads the answers")]
fn answer(answer: &Answer) {
    if let Ok(json) = serde_json::to_string(answer) {
        println!("{ANSWER}{json}");
    }
}

/// Runs in the folder that [`RunFolder`] made. Ends with the process that started it.
pub async fn run() {
    let folder = std::env::current_dir().unwrap_or_default();
    let Some(base) = RunFolder::around(&folder).and_then(Path::parent) else {
        // Anywhere else it would play with the world of somebody.
        let reason = "Only a benchmark can start its test server".to_owned();
        return answer(&Answer::Failed(reason));
    };
    machine::volunteer_for_out_of_memory();
    let orders = read_orders(base.to_path_buf());
    if let Err(error) = serve(&folder, orders).await {
        answer(&Answer::Failed(error));
    }
}

/// The end of stdin means that the benchmark is gone, however that happened. Then nobody needs
/// the folder any more.
fn read_orders(base: PathBuf) -> mpsc::UnboundedReceiver<Order> {
    let (sender, receiver) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(order) = serde_json::from_str(&line) {
                let _ = sender.send(order);
            }
        }
        RunFolder::remove_soon(&base);
        std::process::exit(1);
    });
    receiver
}

async fn serve(folder: &Path, orders: mpsc::UnboundedReceiver<Order>) -> Result<(), String> {
    let config = PumpkinConfig::load(folder)?;
    let vanilla_data = VanillaData::load()?;
    pumpkin_core::init_logger(&config.advanced);
    let mut pumpkin = PumpkinServer::new(
        config.basic,
        config.advanced,
        config.telemetry,
        vanilla_data,
        Vec::new(),
        true,
    )
    .await
    .map_err(|error| error.to_string())?;
    pumpkin.open().await.map_err(|error| error.to_string())?;
    let server = &pumpkin.server;
    let port = pumpkin
        .tcp_listener
        .as_ref()
        .and_then(|listener| listener.local_addr().ok())
        .ok_or("The test server has no port")?
        .port();

    let started = Instant::now();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let tile = generate_tile(&world.level).await?;
    std::fs::write(folder.join(GROUND_FILE), ground(&tile))
        .map_err(|error| format!("Can't write into the folder of the benchmark: {error}"))?;
    let source = Box::new(move |chunk: Vector2<i32>| {
        let copied = tile.get(tile_index(chunk))?;
        Some(Arc::new(copied.copy_to(chunk.x, chunk.y)))
    });
    if world.level.chunk_source.set(source).is_err() {
        return Err("The world already has a source of chunks".to_owned());
    }
    server.spawn_task(obey(server.clone(), orders));
    answer(&Answer::Ready {
        port,
        tile_seconds: started.elapsed().as_secs_f64(),
    });
    pumpkin.start().await;
    Ok(())
}

const fn tile_index(chunk: Vector2<i32>) -> usize {
    (chunk.y.rem_euclid(TILE) * TILE + chunk.x.rem_euclid(TILE)) as usize
}

/// Generates the tile around the world spawn, sorted by [`tile_index`].
async fn generate_tile(level: &Arc<Level>) -> Result<Vec<ChunkData>, String> {
    let generator = level.world_gen();
    let spawn = tokio::task::spawn_blocking(move || generator.find_spawn_position())
        .await
        .map_err(|error| error.to_string())?;
    let first = |block: i32| (block >> 4).div_euclid(TILE) * TILE;
    let (first_x, first_z) = (first(spawn.0.x), first(spawn.0.z));
    let mut waiting: VecDeque<_> = (0..TILE)
        .flat_map(|z| (0..TILE).map(move |x| Vector2::new(first_x + x, first_z + z)))
        .collect();
    let mut chunks = Vec::with_capacity(waiting.len());
    let mut running = JoinSet::new();
    loop {
        while running.len() < GENERATED_AT_ONCE
            && let Some(chunk) = waiting.pop_front()
        {
            let level = level.clone();
            running.spawn(async move {
                // A copy, because the world goes on with the original.
                level
                    .try_get_or_fetch_chunk(chunk, |data| data.copy_to(chunk.x, chunk.y))
                    .await
            });
        }
        let Some(chunk) = running.join_next().await else {
            break;
        };
        chunks.push(
            chunk
                .ok()
                .flatten()
                .ok_or("The test server couldn't generate its land")?,
        );
        if chunks.len().is_multiple_of(GENERATED_AT_ONCE) {
            answer(&Answer::Starting);
        }
    }
    chunks.sort_by_key(|chunk| tile_index(Vector2::new(chunk.x, chunk.z)));
    Ok(chunks)
}

/// The heights of [`Ground`], row by row.
fn ground(tile: &[ChunkData]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((TILE_BLOCKS * TILE_BLOCKS * 2) as usize);
    for z in 0..TILE_BLOCKS {
        for x in 0..TILE_BLOCKS {
            let feet = tile
                .get(tile_index(Vector2::new(x >> 4, z >> 4)))
                .and_then(|chunk| feet(chunk, x & 15, z & 15))
                .unwrap_or(Ground::BLOCKED);
            bytes.extend(feet.to_le_bytes());
        }
    }
    bytes
}

fn feet(chunk: &ChunkData, x: i32, z: i32) -> Option<i16> {
    let top = chunk
        .heightmap
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(
            ChunkHeightmapType::MotionBlockingNoLeaves,
            x,
            z,
            chunk.section.min_y,
        );
    let block = chunk
        .section
        .get_block_absolute_y(x as usize, top, z as usize)?;
    let state = BlockState::from_id(block);
    (!state.is_liquid() && !state.is_air())
        .then(|| i16::try_from(top + 1).ok())
        .flatten()
}

async fn obey(server: Arc<Server>, mut orders: mpsc::UnboundedReceiver<Order>) {
    let mut mark = Instant::now();
    let server_ticks = Arc::new(Mutex::new(ServerTicks::default()));
    let mut poll = interval(TICK_POLL);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                server_ticks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .collect(&server);
            }
            order = orders.recv() => match order {
                Some(Order::Command(command)) => {
                    let source = CommandSender::Console.into_source(&server).with_silent();
                    server
                        .command_dispatcher
                        .load()
                        .handle_command(&source, &command);
                }
                Some(Order::Mark) => {
                    let mut ticks = server_ticks.lock().unwrap_or_else(PoisonError::into_inner);
                    ticks.collect(&server);
                    ticks.microseconds.clear();
                    mark = Instant::now();
                }
                Some(Order::Report) => {
                    let mut ticks = server_ticks.lock().unwrap_or_else(PoisonError::into_inner);
                    ticks.collect(&server);
                    answer(&Answer::Report(report(&server, mark, &ticks.microseconds)));
                }
                None => return,
            }
        }
    }
}

/// The server only keeps its last 100 ticks, so they are collected while it runs.
#[derive(Default)]
struct ServerTicks {
    seen: i32,
    microseconds: Vec<u32>,
}

impl ServerTicks {
    fn collect(&mut self, server: &Server) {
        let count = server.tick_count.load(Ordering::Relaxed);
        let recent = server.get_tick_times_nanos_copy();
        let kept = recent.len() as i32;
        for tick in self.seen.max(count - kept)..count {
            let nanos = recent[(tick % kept) as usize];
            self.microseconds.push((nanos / 1000) as u32);
        }
        self.seen = count;
    }
}

fn report(server: &Server, mark: Instant, server_ticks: &[u32]) -> ServerReport {
    let now = Instant::now();
    let since = |start: Instant| now.duration_since(start).as_secs_f64().max(f64::EPSILON);
    let seconds = since(mark);
    let regions: Vec<_> = server
        .region_ticks_since(mark.checked_sub(HISTORY).unwrap_or(mark))
        .into_iter()
        .filter_map(|region| {
            let center = region.center?;
            // Without a tick before the mark the region is younger than the measurement, or its
            // log doesn't reach back that far. Both count from the first tick they have.
            let start = region
                .ticks
                .first()
                .map_or(mark, |(first, _)| mark.max(*first));
            let microseconds: Vec<_> = region
                .ticks
                .iter()
                .filter(|(at, _)| *at >= mark)
                .map(|(_, length)| length.as_micros() as u32)
                .collect();
            Some(RegionReport {
                x: (center.x << 4) + 8,
                z: (center.y << 4) + 8,
                chunks: region.chunks,
                players: region.players,
                entities: region.entities,
                ticks: Ticks {
                    seconds: since(start),
                    microseconds,
                },
            })
        })
        .collect();
    let worlds = server.worlds.load();
    ServerReport {
        seconds,
        server_tick: Ticks {
            seconds,
            microseconds: server_ticks.to_vec(),
        },
        regions,
        region_threads: server.region_load(TICK_POLL).threads,
        entities: worlds.iter().map(|world| world.entities.load().len()).sum(),
        loaded_chunks: worlds
            .iter()
            .map(|world| world.level.loaded_chunks.len())
            .sum(),
    }
}
