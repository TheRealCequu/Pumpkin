use std::{
    cell::RefCell,
    collections::VecDeque,
    future::poll_fn,
    net::SocketAddr,
    pin::pin,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use clap::ValueEnum;
use pumpkin_bot_client::CHUNKS_PER_TICK;
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::play::{
            CAcknowledgeBlockChange, CChunkBatchEnd, CKeepAlive, CPingResponse, CPlayDisconnect,
            CPlayPing, CPlayerPosition, CRespawn, CSetHealth, CUpdateTime,
        },
        server::play::{
            FLAG_ON_GROUND, SChunkBatch, SClientCommand, SClientTickEnd, SKeepAlive,
            SPlayPingRequest, SPlayPong, SPlayerAction, SPlayerInput, SPlayerLoaded,
            SPlayerPosition, SPlayerPositionRotation, Status,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError},
};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use tokio::{
    io::ReadBuf,
    sync::{Semaphore, mpsc::UnboundedSender, watch},
    time::sleep_until,
};

use crate::{
    connection::{Connection, Pose},
    movement::{Behaviour, Walker},
    packet_filter::PacketFilter,
    report::{BotReport, Percentiles, TickReport},
};

const CLIENT_TICK: Duration = Duration::from_millis(50);
/// Not a multiple of the server tick, so that the probes arrive at every point of a tick.
const PROBE_INTERVAL: Duration = Duration::from_millis(130);
/// Payload of the ping that is sent again after every answer. All other payloads are send times.
const TICK_PING: i64 = -1;
/// The server handles packets that arrive while it works through the queue in the same tick, so
/// the next tick ping has to wait until the queue is done. Catch-up ticks closer than this to
/// each other count as one.
const TICK_REQUEST_DELAY: Duration = Duration::from_millis(2);
/// Paper confirms block actions late in a tick. When it lags, the next tick begins right away and
/// would find no new action, so there has to be another one on the way.
const ACTION_REPEAT: Duration = Duration::from_millis(25);
/// Out of everybody's reach.
const FAR_BLOCK: BlockPos = BlockPos(Vector3::new(0, 1024, 0));
/// Vanilla `LocalPlayer.POSITION_REMINDER_INTERVAL`.
const POSITION_REMINDER_INTERVAL: u32 = 20;
/// Horizontal blocks. After a longer teleport the server sends all chunks in view again.
const NEW_VIEW_DISTANCE: f64 = 400.0;

thread_local! {
    /// The bots on a thread take turns, so they don't need a buffer each.
    static RECEIVED: RefCell<Box<[u8]>> = RefCell::new(vec![0; 64 * 1024].into_boxed_slice());
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Join, stand and load chunks.
    Settle,
    /// Move like in the measurement, so that the server gets used to it.
    WarmUp,
    Measure,
    Stop,
}

/// What the bots can't tell from the outside, but have to do differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Software {
    /// Answers a ping in the player's tick, and says how many chunks it sent.
    Phynix,
    /// Answers a ping as soon as it arrives, so the bots start digging a block out of reach
    /// instead. That has no effect, but the player's next tick confirms it. Phynix does too, but
    /// logs every one of them.
    ///
    /// Chunks come without a number. They are the only large packets a player gets all the time.
    Paper,
}

pub struct BotOptions {
    pub address: SocketAddr,
    pub name: String,
    pub view_distance: i8,
    pub behaviour: Behaviour,
    pub radius: f64,
    pub seed: u64,
    pub join_at: Instant,
    /// Whether this bot measures the ticks of the server.
    pub measures: bool,
    pub software: Software,
}

/// What all bots together have reached before the measurement starts.
pub struct Progress {
    started: Instant,
    joined: AtomicU32,
    lost: AtomicU32,
    chunks: AtomicU64,
    last_chunk_ms: AtomicU64,
    last_join_ms: AtomicU64,
    /// Bots that log in at the same time.
    joining: Semaphore,
    /// Who joined and who lost the connection.
    events: UnboundedSender<String>,
}

impl Progress {
    pub fn new(joining: usize, events: UnboundedSender<String>) -> Self {
        Self {
            started: Instant::now(),
            joined: AtomicU32::new(0),
            lost: AtomicU32::new(0),
            chunks: AtomicU64::new(0),
            last_chunk_ms: AtomicU64::new(0),
            last_join_ms: AtomicU64::new(0),
            joining: Semaphore::new(joining),
            events,
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn joined(&self, name: &str) {
        self.joined.fetch_add(1, Ordering::Relaxed);
        self.last_join_ms.store(self.now_ms(), Ordering::Relaxed);
        let _ = self.events.send(format!("joined {name}"));
    }

    fn lost(&self, name: &str, reason: &str) {
        self.lost.fetch_add(1, Ordering::Relaxed);
        let _ = self.events.send(format!("lost {name}: {reason}"));
    }

    /// Seconds from the first bot that connected to the last one that joined.
    pub fn join_seconds(&self) -> f64 {
        Duration::from_millis(self.last_join_ms.load(Ordering::Relaxed)).as_secs_f64()
    }

    fn chunks_arrived(&self, count: u64) {
        self.chunks.fetch_add(count, Ordering::Relaxed);
        self.last_chunk_ms.store(self.now_ms(), Ordering::Relaxed);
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
    sleep_until(options.join_at.into()).await;
    let joined = {
        let _permit = progress.joining.acquire().await;
        Connection::join(options.address, &options.name, options.view_distance).await
    };
    let (connection, pose, received) = match joined {
        Ok(joined) => joined,
        Err(err) => {
            progress.lost(&options.name, &err);
            return BotReport {
                index: options.seed,
                name: options.name,
                disconnect: Some(err),
                ..Default::default()
            };
        }
    };
    progress.joined(&options.name);
    let now = Instant::now();
    let session = Session {
        connection,
        pose,
        walker: None,
        ticks_since_position: 0,
        respawning: false,
        measurement: None,
        view_chunks: 0,
        large_packets: 0,
        started: now,
        next_client_tick: now,
        next_probe: now,
        last_tick: now,
        tick_request: None,
        sequence: 0,
        progress,
        options: &options,
    };
    session.play(&received, phase).await
}

struct Measurement {
    started: Instant,
    client_ticks: u32,
    client_tick_delays: Vec<Duration>,
    tick_intervals: Vec<Duration>,
    latencies: Vec<Duration>,
    probes: usize,
    /// Probes that are block actions and have no answer yet.
    open_probes: VecDeque<(i32, Instant)>,
    /// First and last game time of the time packets.
    clock: Option<[(Instant, i64); 2]>,
    chunks: u64,
    teleports: u32,
    deaths: u32,
    /// Bytes and packets that had arrived before, and bytes that were sent.
    before: [u64; 3],
}

struct Session<'a> {
    connection: Connection,
    pose: Pose,
    walker: Option<Walker>,
    ticks_since_position: u32,
    respawning: bool,
    measurement: Option<Measurement>,
    /// Chunks since the player was put somewhere else, with those it walked to.
    view_chunks: u64,
    large_packets: u64,
    started: Instant,
    next_client_tick: Instant,
    next_probe: Instant,
    /// When the server last ticked the player.
    last_tick: Instant,
    /// When the request was sent that the next tick answers.
    tick_request: Option<Instant>,
    sequence: i32,
    progress: &'a Progress,
    options: &'a BotOptions,
}

impl Session<'_> {
    async fn play(mut self, received: &[u8], phase: watch::Receiver<Phase>) -> BotReport {
        let mut filter = self.connection.filter(&handled_packets());
        let result = self.play_until_stop(&mut filter, received, phase).await;
        if let Err(reason) = &result {
            self.progress.lost(&self.options.name, reason);
        }
        self.into_report(result.err(), &filter)
    }

    async fn play_until_stop(
        &mut self,
        filter: &mut PacketFilter,
        received: &[u8],
        mut phase: watch::Receiver<Phase>,
    ) -> Result<(), String> {
        self.receive(filter, received)?;
        let mut timer = pin!(sleep_until(self.next_client_tick.into()));
        loop {
            self.connection.flush().await?;
            let deadline = self.next_deadline().into();
            if timer.deadline() != deadline {
                timer.as_mut().reset(deadline);
            }
            tokio::select! {
                biased;
                () = &mut timer => {}
                received = poll_fn(|context| self.poll_receive(context, filter)) => {
                    received?;
                    continue;
                }
            }

            let now = Instant::now();
            if self.next_client_tick <= now {
                match phase.has_changed().map(|_| *phase.borrow_and_update()) {
                    Err(_) | Ok(Phase::Stop) => return Ok(()),
                    Ok(Phase::Settle) => {}
                    Ok(current) => {
                        if self.walker.is_none() {
                            self.start_moving()?;
                        }
                        if current == Phase::Measure && self.measurement.is_none() {
                            self.start_measuring(filter);
                        }
                    }
                }
                self.client_tick(now)?;
            }
            if self.next_tick_request().is_some_and(|at| at <= now) {
                self.request_tick(now)?;
            }
            if self.next_probe <= now {
                self.next_probe = now + PROBE_INTERVAL;
                self.send_probe(now)?;
            }
        }
    }

    fn next_deadline(&self) -> Instant {
        let mut deadline = self.next_client_tick;
        if let Some(at) = self.next_tick_request() {
            deadline = deadline.min(at);
        }
        if self.measures() {
            deadline = deadline.min(self.next_probe);
        }
        deadline
    }

    /// `None` if the bot has to wait for the answer to the last one.
    fn next_tick_request(&self) -> Option<Instant> {
        if !self.options.measures {
            return None;
        }
        match (self.tick_request, self.options.software) {
            (None, _) => Some(self.last_tick + TICK_REQUEST_DELAY),
            (Some(sent), Software::Paper) => Some(sent + ACTION_REPEAT),
            (Some(_), Software::Phynix) => None,
        }
    }

    const fn measures(&self) -> bool {
        self.options.measures && self.measurement.is_some()
    }

    fn poll_receive(
        &mut self,
        context: &mut Context<'_>,
        filter: &mut PacketFilter,
    ) -> Poll<Result<(), String>> {
        RECEIVED.with_borrow_mut(|buffer| {
            let mut buffer = ReadBuf::new(buffer);
            ready!(self.connection.poll_receive(context, &mut buffer))?;
            Poll::Ready(self.receive(filter, buffer.filled()))
        })
    }

    fn receive(&mut self, filter: &mut PacketFilter, data: &[u8]) -> Result<(), String> {
        filter.feed(data, |id, payload| self.handle(id, payload))?;
        let large = filter.compressed - self.large_packets;
        self.large_packets = filter.compressed;
        if self.options.software == Software::Paper && large > 0 {
            self.chunks_arrived(large);
        }
        Ok(())
    }

    fn chunks_arrived(&mut self, count: u64) {
        self.progress.chunks_arrived(count);
        self.view_chunks += count;
        if let Some(measurement) = &mut self.measurement {
            measurement.chunks += count;
        }
    }

    fn start_moving(&mut self) -> Result<(), String> {
        self.walker = Some(Walker::new(
            self.options.behaviour,
            self.options.radius,
            self.pose.position,
            self.options.seed,
        ));
        if self.options.behaviour != Behaviour::Stand {
            self.connection.queue(&SPlayerInput {
                input: SPlayerInput::FORWARD,
            })?;
        }
        Ok(())
    }

    fn start_measuring(&mut self, filter: &PacketFilter) {
        self.measurement = Some(Measurement {
            started: Instant::now(),
            client_ticks: 0,
            client_tick_delays: Vec::new(),
            tick_intervals: Vec::new(),
            latencies: Vec::new(),
            probes: 0,
            open_probes: VecDeque::new(),
            clock: None,
            chunks: 0,
            teleports: 0,
            deaths: 0,
            before: self.traffic(filter),
        });
    }

    const fn traffic(&self, filter: &PacketFilter) -> [u64; 3] {
        [
            self.connection.received,
            filter.packets,
            self.connection.sent,
        ]
    }

    /// The packets of vanilla `LocalPlayer.sendPosition` and `Minecraft.tick`.
    fn client_tick(&mut self, now: Instant) -> Result<(), String> {
        let delay = now.duration_since(self.next_client_tick);
        // Ticks the bot was too late for are lost, so that they show up in the report.
        let missed = delay.as_nanos() / CLIENT_TICK.as_nanos();
        self.next_client_tick += CLIENT_TICK * (missed as u32 + 1);
        if let Some(measurement) = &mut self.measurement {
            measurement.client_ticks += 1;
            measurement.client_tick_delays.push(delay);
        }

        let Pose {
            position,
            yaw,
            pitch,
        } = self.pose;
        let step = self
            .walker
            .as_mut()
            .and_then(|walker| Some((walker.step(position)?, walker.yaw())));
        self.ticks_since_position += 1;
        if let Some((position, new_yaw)) = step
            && new_yaw != yaw
        {
            self.pose.position = position;
            self.pose.yaw = new_yaw;
            self.ticks_since_position = 0;
            self.connection.queue(&SPlayerPositionRotation {
                position,
                yaw: new_yaw,
                pitch,
                collision: FLAG_ON_GROUND,
            })?;
        } else if step.is_some() || self.ticks_since_position >= POSITION_REMINDER_INTERVAL {
            if let Some((position, _)) = step {
                self.pose.position = position;
            }
            self.ticks_since_position = 0;
            self.connection.queue(&SPlayerPosition {
                position: self.pose.position,
                collision: FLAG_ON_GROUND,
            })?;
        }
        self.connection.queue(&SClientTickEnd)
    }

    /// Sends what the player's next tick answers.
    fn request_tick(&mut self, now: Instant) -> Result<(), String> {
        self.tick_request = Some(now);
        match self.options.software {
            Software::Phynix => self
                .connection
                .queue(&SPlayPingRequest { payload: TICK_PING }),
            Software::Paper => self.act_on_block(),
        }
    }

    fn act_on_block(&mut self) -> Result<(), String> {
        self.sequence += 1;
        self.connection.queue(&SPlayerAction {
            status: VarInt(Status::StartedDigging as i32),
            position: FAR_BLOCK,
            face: 0,
            sequence: VarInt(self.sequence),
        })
    }

    fn send_probe(&mut self, now: Instant) -> Result<(), String> {
        let Some(measurement) = self.measurement.as_mut().filter(|_| self.options.measures) else {
            return Ok(());
        };
        measurement.probes += 1;
        match self.options.software {
            Software::Phynix => {
                let payload = now.duration_since(self.started).as_nanos() as i64;
                self.connection.queue(&SPlayPingRequest { payload })
            }
            Software::Paper => {
                measurement.open_probes.push_back((self.sequence + 1, now));
                self.act_on_block()
            }
        }
    }

    fn handle(&mut self, id: i32, mut payload: &[u8]) -> Result<(), String> {
        let version = &CURRENT_MC_VERSION;
        let malformed = |err: ReadingError| format!("Malformed packet {id}: {err}");
        match id {
            id if id == CPingResponse::to_id(*version) => {
                self.pinged(payload.get_i64_be().map_err(malformed)?);
            }
            id if id == CAcknowledgeBlockChange::to_id(*version) => {
                self.block_acknowledged(payload.get_var_int().map_err(malformed)?.0);
            }
            id if id == CKeepAlive::to_id(*version) => {
                let CKeepAlive { keep_alive_id } =
                    CKeepAlive::read(&mut payload, version).map_err(malformed)?;
                self.connection.queue(&SKeepAlive { keep_alive_id })?;
            }
            id if id == CPlayPing::to_id(*version) => {
                let id = payload.get_i32_be().map_err(malformed)?;
                self.connection.queue(&SPlayPong { id })?;
            }
            id if id == CChunkBatchEnd::to_id(*version) => {
                let count = payload.get_var_int().map_err(malformed)?.0 as u64;
                self.chunks_arrived(count);
                self.connection.queue(&SChunkBatch {
                    chunks_per_tick: CHUNKS_PER_TICK,
                })?;
            }
            id if id == CPlayerPosition::to_id(*version) => self.teleported(payload)?,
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
                    self.connection.queue(&SClientCommand::new(VarInt(
                        SClientCommand::PERFORM_RESPAWN,
                    )))?;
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
        if sent == TICK_PING {
            self.ticked();
        } else if let Some(measurement) = &mut self.measurement {
            let sent = self.started + Duration::from_nanos(sent as u64);
            measurement.latencies.push(sent.elapsed());
        }
    }

    /// The server confirms all actions of a tick at once, with the number of the last one.
    fn block_acknowledged(&mut self, sequence: i32) {
        self.ticked();
        let Some(measurement) = &mut self.measurement else {
            return;
        };
        while let Some((_, sent)) = measurement
            .open_probes
            .pop_front_if(|(probe, _)| *probe <= sequence)
        {
            measurement.latencies.push(sent.elapsed());
        }
    }

    fn ticked(&mut self) {
        let now = Instant::now();
        if let Some(measurement) = &mut self.measurement {
            measurement
                .tick_intervals
                .push(now.duration_since(self.last_tick));
        }
        self.last_tick = now;
        self.tick_request = None;
    }

    fn teleported(&mut self, payload: &[u8]) -> Result<(), String> {
        let before = self.pose.position;
        self.connection.accept_teleport(payload, &mut self.pose)?;
        let position = self.pose.position;
        if (position.x - before.x).hypot(position.z - before.z) > NEW_VIEW_DISTANCE {
            self.view_chunks = 0;
        }
        if let Some(measurement) = &mut self.measurement {
            measurement.teleports += 1;
        }
        if let Some(walker) = &mut self.walker {
            walker.teleported(position);
        }
        if std::mem::take(&mut self.respawning) {
            self.connection.queue(&SPlayerLoaded)?;
        }
        Ok(())
    }

    fn into_report(self, disconnect: Option<String>, filter: &PacketFilter) -> BotReport {
        let position = self.pose.position;
        let traffic = self.traffic(filter);
        let report = BotReport {
            index: self.options.seed,
            name: self.options.name.clone(),
            disconnect,
            position: [position.x, position.y, position.z],
            ..Default::default()
        };
        let Some(mut measurement) = self.measurement else {
            return report;
        };
        let seconds = measurement.started.elapsed().as_secs_f64();
        let [received_bytes, received_packets, sent_bytes] =
            std::array::from_fn(|i| traffic[i] - measurement.before[i]);
        let ticks = self.options.measures.then(|| {
            let ticks = measurement.tick_intervals.len();
            // A stall that is still going on has no answer that ends it.
            let open_interval = self.last_tick.elapsed();
            if measurement.tick_intervals.iter().max() < Some(&open_interval) {
                measurement.tick_intervals.push(open_interval);
            }
            TickReport {
                tps: ticks as f64 / seconds,
                ticks,
                tick_interval_ms: Percentiles::new(measurement.tick_intervals.clone()),
                tick_latency_ms: Percentiles::new(measurement.latencies.clone()),
                unanswered_probes: measurement.probes - measurement.latencies.len(),
                clock_tps: measurement.clock.and_then(|[first, last]| {
                    let seconds = last.0.duration_since(first.0).as_secs_f64();
                    (seconds > 0.0).then(|| (last.1 - first.1) as f64 / seconds)
                }),
                tick_intervals: measurement.tick_intervals,
                latencies: measurement.latencies,
            }
        });
        BotReport {
            ticks,
            client_tps: f64::from(measurement.client_ticks) / seconds,
            view_chunks: self.view_chunks - measurement.chunks.min(self.view_chunks),
            chunks: measurement.chunks,
            teleports: measurement.teleports,
            deaths: measurement.deaths,
            received_bytes,
            received_packets,
            sent_bytes,
            client_tick_delays: measurement.client_tick_delays,
            ..report
        }
    }
}

/// The packets [`Session::handle`] knows.
fn handled_packets() -> [i32; 10] {
    let version = CURRENT_MC_VERSION;
    [
        CPingResponse::to_id(version),
        CAcknowledgeBlockChange::to_id(version),
        CKeepAlive::to_id(version),
        CPlayPing::to_id(version),
        CChunkBatchEnd::to_id(version),
        CPlayerPosition::to_id(version),
        CUpdateTime::to_id(version),
        CSetHealth::to_id(version),
        CRespawn::to_id(version),
        CPlayDisconnect::to_id(version),
    ]
}
