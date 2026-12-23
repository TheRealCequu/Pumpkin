use std::{
    net::SocketAddr,
    pin::pin,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use pumpkin_bot_client::{HeadlessBot, WriteHalf, accept_teleport, send_framed_packet};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ClientPacket, RawPacket, ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::play::{
            CChunkBatchEnd, CKeepAlive, CPingResponse, CPlayDisconnect, CPlayPing, CPlayerPosition,
            CRespawn, CSetHealth, CUpdateTime,
        },
        packet_encoder::TCPNetworkEncoder,
        server::play::{
            FLAG_ON_GROUND, SChunkBatch, SClientCommand, SClientTickEnd, SKeepAlive,
            SPlayPingRequest, SPlayPong, SPlayerInput, SPlayerLoaded, SPlayerPosition,
            SPlayerPositionRotation,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError},
};
use pumpkin_util::math::vector3::Vector3;
use tokio::{
    io::BufWriter,
    sync::watch,
    time::{MissedTickBehavior, interval, sleep_until},
};

use crate::{
    movement::{Behaviour, Walker},
    report::{BotReport, Percentiles},
};

const CLIENT_TICK: Duration = Duration::from_millis(50);
/// Not a multiple of the server tick, so that the probes arrive at every point of a tick.
const PROBE_INTERVAL: Duration = Duration::from_millis(130);
/// Payload of the ping that is sent again after every answer. The server answers it in the tick
/// of the player, so there is one answer per tick. All other payloads are send times.
const TICK_PING: i64 = -1;
/// The server handles packets that arrive while it works through the queue in the same tick, so
/// the next tick ping has to wait until the queue is done. Catch-up ticks closer than this to
/// each other count as one.
const TICK_PING_DELAY: Duration = Duration::from_millis(2);
/// Vanilla `LocalPlayer.POSITION_REMINDER_INTERVAL`.
const POSITION_REMINDER_INTERVAL: u32 = 20;
/// Vanilla clients measure how fast they build chunks; this is about what a desktop asks for.
const CHUNKS_PER_TICK: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Join, stand and load chunks.
    Settle,
    Measure,
    Stop,
}

pub struct BotOptions {
    pub address: SocketAddr,
    pub name: String,
    pub view_distance: i8,
    pub behaviour: Behaviour,
    pub radius: f64,
    pub seed: u64,
}

/// What all bots together have reached before the measurement starts.
pub struct Progress {
    started: Instant,
    joined: AtomicU32,
    lost: AtomicU32,
    chunks: AtomicU64,
    last_chunk_ms: AtomicU64,
}

impl Progress {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            joined: AtomicU32::new(0),
            lost: AtomicU32::new(0),
            chunks: AtomicU64::new(0),
            last_chunk_ms: AtomicU64::new(0),
        }
    }

    fn chunks_arrived(&self, count: u64) {
        self.chunks.fetch_add(count, Ordering::Relaxed);
        self.last_chunk_ms
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn chunks_idle(&self) -> Duration {
        self.started.elapsed().saturating_sub(Duration::from_millis(
            self.last_chunk_ms.load(Ordering::Relaxed),
        ))
    }

    pub fn is_settled(&self, bots: u32, idle: Duration) -> bool {
        self.joined.load(Ordering::Relaxed) + self.lost.load(Ordering::Relaxed) >= bots
            && self.chunks_idle() >= idle
    }

    pub fn status(&self) -> String {
        format!(
            "status joined={} lost={} chunks={} idle_ms={}",
            self.joined.load(Ordering::Relaxed),
            self.lost.load(Ordering::Relaxed),
            self.chunks.load(Ordering::Relaxed),
            self.chunks_idle().as_millis()
        )
    }
}

/// Plays until the phase is [`Phase::Stop`] or the connection ends.
pub async fn run(
    options: BotOptions,
    phase: watch::Receiver<Phase>,
    progress: &Progress,
) -> BotReport {
    let bot =
        HeadlessBot::connect_and_join(options.address, &options.name, options.view_distance).await;
    let bot = match bot {
        Ok(bot) => bot,
        Err(err) => {
            progress.lost.fetch_add(1, Ordering::Relaxed);
            return BotReport {
                index: options.seed,
                name: options.name,
                disconnect: Some(err),
                ..Default::default()
            };
        }
    };
    progress.joined.fetch_add(1, Ordering::Relaxed);
    let session = Session {
        writer: bot.writer,
        position: bot.position,
        yaw: bot.yaw,
        pitch: bot.pitch,
        walker: None,
        ticks_since_position: 0,
        respawning: false,
        measurement: None,
        started: Instant::now(),
        last_tick: Instant::now(),
        tick_ping_sent: false,
        progress,
        options: &options,
    };
    session.play(bot.reader, phase).await
}

type Reader = pumpkin_protocol::java::packet_decoder::TCPNetworkDecoder<
    tokio::io::BufReader<pumpkin_bot_client::ReadHalf>,
>;

struct Measurement {
    started: Instant,
    client_ticks: u32,
    tick_intervals: Vec<Duration>,
    latencies: Vec<Duration>,
    probes: usize,
    /// First and last game time of the time packets.
    clock: Option<[(Instant, i64); 2]>,
    chunks: u64,
    teleports: u32,
    deaths: u32,
}

struct Session<'a> {
    writer: TCPNetworkEncoder<BufWriter<WriteHalf>>,
    position: Vector3<f64>,
    yaw: f32,
    pitch: f32,
    walker: Option<Walker>,
    ticks_since_position: u32,
    respawning: bool,
    measurement: Option<Measurement>,
    started: Instant,
    /// When the last tick ping was answered.
    last_tick: Instant,
    tick_ping_sent: bool,
    progress: &'a Progress,
    options: &'a BotOptions,
}

impl Session<'_> {
    async fn play(mut self, reader: Reader, phase: watch::Receiver<Phase>) -> BotReport {
        let result = self.play_until_stop(reader, phase).await;
        if result.is_err() {
            self.progress.lost.fetch_add(1, Ordering::Relaxed);
        }
        self.into_report(result.err())
    }

    async fn play_until_stop(
        &mut self,
        mut reader: Reader,
        mut phase: watch::Receiver<Phase>,
    ) -> Result<(), String> {
        let mut client_ticks = interval(CLIENT_TICK);
        client_ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut probes = interval(PROBE_INTERVAL);
        probes.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            // Reading a packet can't be cancelled half way, so the same read goes on after a tick.
            let mut read = pin!(reader.get_raw_packet());
            let packet = loop {
                let next_tick_ping = (self.last_tick + TICK_PING_DELAY).into();
                tokio::select! {
                    changed = phase.changed() => {
                        let phase = *phase.borrow_and_update();
                        if changed.is_err() || phase == Phase::Stop {
                            return Ok(());
                        }
                        self.start_measuring().await?;
                    }
                    packet = &mut read => break packet,
                    _ = client_ticks.tick() => self.client_tick().await?,
                    () = sleep_until(next_tick_ping), if !self.tick_ping_sent => {
                        self.tick_ping_sent = true;
                        self.send(&SPlayPingRequest { payload: TICK_PING }).await?;
                    }
                    _ = probes.tick() => self.send_probe().await?,
                }
            };
            let packet = packet.map_err(|err| format!("Connection lost: {err}"))?;
            self.handle(&packet).await?;
        }
    }

    async fn send<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        send_framed_packet(&mut self.writer, packet).await
    }

    async fn start_measuring(&mut self) -> Result<(), String> {
        self.measurement = Some(Measurement {
            started: Instant::now(),
            client_ticks: 0,
            tick_intervals: Vec::new(),
            latencies: Vec::new(),
            probes: 0,
            clock: None,
            chunks: 0,
            teleports: 0,
            deaths: 0,
        });
        self.walker = Some(Walker::new(
            self.options.behaviour,
            self.options.radius,
            self.position,
            self.options.seed,
        ));
        if self.options.behaviour != Behaviour::Stand {
            self.send(&SPlayerInput {
                input: SPlayerInput::FORWARD,
            })
            .await?;
        }
        Ok(())
    }

    /// The packets of vanilla `LocalPlayer.sendPosition` and `Minecraft.tick`.
    async fn client_tick(&mut self) -> Result<(), String> {
        if let Some(measurement) = &mut self.measurement {
            measurement.client_ticks += 1;
        }
        let step = self
            .walker
            .as_mut()
            .and_then(|walker| Some((walker.step(self.position)?, walker.yaw())));
        self.ticks_since_position += 1;
        if let Some((position, yaw)) = step
            && yaw != self.yaw
        {
            self.position = position;
            self.yaw = yaw;
            self.ticks_since_position = 0;
            self.send(&SPlayerPositionRotation {
                position,
                yaw,
                pitch: self.pitch,
                collision: FLAG_ON_GROUND,
            })
            .await?;
        } else if step.is_some() || self.ticks_since_position >= POSITION_REMINDER_INTERVAL {
            if let Some((position, _)) = step {
                self.position = position;
            }
            self.ticks_since_position = 0;
            self.send(&SPlayerPosition {
                position: self.position,
                collision: FLAG_ON_GROUND,
            })
            .await?;
        }
        self.send(&SClientTickEnd).await
    }

    async fn send_probe(&mut self) -> Result<(), String> {
        let Some(measurement) = &mut self.measurement else {
            return Ok(());
        };
        measurement.probes += 1;
        let payload = self.started.elapsed().as_nanos() as i64;
        self.send(&SPlayPingRequest { payload }).await
    }

    async fn handle(&mut self, packet: &RawPacket) -> Result<(), String> {
        let version = &CURRENT_MC_VERSION;
        let malformed = |err: ReadingError| format!("Malformed packet {}: {err}", packet.id);
        let mut payload = &packet.payload[..];
        match packet.id {
            id if id == CPingResponse::to_id(*version) => {
                self.pinged(payload.get_i64_be().map_err(malformed)?);
            }
            id if id == CKeepAlive::to_id(*version) => {
                let CKeepAlive { keep_alive_id } =
                    CKeepAlive::read(&mut payload, version).map_err(malformed)?;
                self.send(&SKeepAlive { keep_alive_id }).await?;
            }
            id if id == CPlayPing::to_id(*version) => {
                let id = payload.get_i32_be().map_err(malformed)?;
                self.send(&SPlayPong { id }).await?;
            }
            id if id == CChunkBatchEnd::to_id(*version) => {
                let count = payload.get_var_int().map_err(malformed)?.0 as u64;
                self.progress.chunks_arrived(count);
                if let Some(measurement) = &mut self.measurement {
                    measurement.chunks += count;
                }
                self.send(&SChunkBatch {
                    chunks_per_tick: CHUNKS_PER_TICK,
                })
                .await?;
            }
            id if id == CPlayerPosition::to_id(*version) => self.teleported(payload).await?,
            id if id == CUpdateTime::to_id(*version) => {
                let game_time = payload.get_i64_be().map_err(malformed)?;
                let now = (Instant::now(), game_time);
                if let Some(measurement) = &mut self.measurement {
                    measurement.clock.get_or_insert([now; 2])[1] = now;
                }
            }
            id if id == CSetHealth::to_id(*version) => {
                let health = CSetHealth::read(&mut payload, version).map_err(malformed)?;
                if health.health <= 0.0 {
                    if let Some(measurement) = &mut self.measurement {
                        measurement.deaths += 1;
                    }
                    self.send(&SClientCommand::new(VarInt(
                        SClientCommand::PERFORM_RESPAWN,
                    )))
                    .await?;
                }
            }
            id if id == CRespawn::to_id(*version) => self.respawning = true,
            id if id == CPlayDisconnect::to_id(*version) => {
                let reason = payload.get_component(version).map_err(malformed)?;
                return Err(format!("Kicked: {}", reason.get_text()));
            }
            _ => {}
        }
        Ok(())
    }

    fn pinged(&mut self, sent: i64) {
        let now = Instant::now();
        if sent == TICK_PING {
            if let Some(measurement) = &mut self.measurement {
                measurement
                    .tick_intervals
                    .push(now.duration_since(self.last_tick));
            }
            self.last_tick = now;
            self.tick_ping_sent = false;
        } else if let Some(measurement) = &mut self.measurement {
            let sent = self.started + Duration::from_nanos(sent as u64);
            measurement.latencies.push(now.duration_since(sent));
        }
    }

    async fn teleported(&mut self, payload: &[u8]) -> Result<(), String> {
        accept_teleport(
            &mut self.writer,
            payload,
            &mut self.position,
            &mut self.yaw,
            &mut self.pitch,
        )
        .await?;
        if let Some(measurement) = &mut self.measurement {
            measurement.teleports += 1;
        }
        if let Some(walker) = &mut self.walker {
            walker.teleported(self.position);
        }
        if std::mem::take(&mut self.respawning) {
            self.send(&SPlayerLoaded).await?;
        }
        Ok(())
    }

    fn into_report(self, disconnect: Option<String>) -> BotReport {
        let report = BotReport {
            index: self.options.seed,
            name: self.options.name.clone(),
            disconnect,
            position: [self.position.x, self.position.y, self.position.z],
            ..Default::default()
        };
        let Some(mut measurement) = self.measurement else {
            return report;
        };
        let seconds = measurement.started.elapsed().as_secs_f64();
        let ticks = measurement.tick_intervals.len();
        // A stall that is still going on has no answer that ends it.
        let open_interval = self.last_tick.elapsed();
        if measurement.tick_intervals.iter().max() < Some(&open_interval) {
            measurement.tick_intervals.push(open_interval);
        }
        BotReport {
            tps: ticks as f64 / seconds,
            ticks,
            tick_interval_ms: Percentiles::new(measurement.tick_intervals.clone()),
            tick_latency_ms: Percentiles::new(measurement.latencies.clone()),
            unanswered_probes: measurement.probes - measurement.latencies.len(),
            clock_tps: measurement.clock.and_then(|[first, last]| {
                let seconds = last.0.duration_since(first.0).as_secs_f64();
                (seconds > 0.0).then(|| (last.1 - first.1) as f64 / seconds)
            }),
            client_tps: f64::from(measurement.client_ticks) / seconds,
            chunks: measurement.chunks,
            teleports: measurement.teleports,
            deaths: measurement.deaths,
            tick_intervals: measurement.tick_intervals,
            latencies: measurement.latencies,
            ..report
        }
    }
}
