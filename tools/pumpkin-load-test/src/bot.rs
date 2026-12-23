use std::{
    cell::RefCell,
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
            CAcknowledgeBlockChange, CChunkBatchEnd, CEntityPositionSync, CKeepAlive,
            CPingResponse, CPlayDisconnect, CPlayPing, CPlayerPosition, CRespawn, CSetHealth,
            CUpdateEntityPos, CUpdateEntityPosRot, CUpdateTime,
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
use pumpkin_util::math::position::BlockPos;
use tokio::{
    io::ReadBuf,
    sync::{Semaphore, mpsc::UnboundedSender, watch},
    time::sleep_until,
};

use crate::{
    connection::{Connection, Pose},
    measurement::Measurement,
    movement::{Behaviour, Walker},
    packet_filter::PacketFilter,
    report::BotReport,
};

const CLIENT_TICK: Duration = Duration::from_millis(50);
/// Not a multiple of the server tick, so that the probes arrive at every point of a tick.
const PROBE_INTERVAL: Duration = Duration::from_millis(130);
/// Both servers confirm the block actions of a player at the end of the tick that handled them,
/// all at once. With an action in every tick, whether or not the last one has been confirmed yet,
/// each confirmation is a tick, however long it was on the way. Only when a server catches up,
/// ticks closer than this to each other can count as one.
const ACTION_INTERVAL: Duration = Duration::from_millis(23);
/// The bots stop digging the air this far above their feet. That is in reach and has no effect.
const DIG_HEIGHT: i32 = 3;
/// Vanilla `LocalPlayer.POSITION_REMINDER_INTERVAL`.
const POSITION_REMINDER_INTERVAL: u32 = 20;
/// Horizontal blocks. After a longer teleport the server sends all chunks in view again.
const NEW_VIEW_DISTANCE: f64 = 400.0;

thread_local! {
    /// The bots on a thread take turns, so they don't need a buffer each.
    static RECEIVED: RefCell<Box<[u8]>> = RefCell::new(vec![0; 64 * 1024].into_boxed_slice());
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// Join, stand and load chunks.
    Settle,
    /// Move like in the measurement, so that the server gets used to it.
    WarmUp,
    Measure,
    /// Keep playing, but the reports are done.
    Measured,
    Stop,
}

/// What the bots can't tell from the outside, but have to do differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Software {
    /// Answers a ping in the player's tick, and says how many chunks it sent.
    Phynix,
    /// Answers a ping as soon as it arrives, so the probes are block actions.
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
    Session::new(connection, pose, progress, &options)
        .play(&received, phase)
        .await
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
    next_client_tick: Instant,
    next_action: Instant,
    next_probe: Instant,
    /// Number of the last block action or probe.
    sequence: i32,
    progress: &'a Progress,
    options: &'a BotOptions,
}

impl<'a> Session<'a> {
    fn new(
        connection: Connection,
        pose: Pose,
        progress: &'a Progress,
        options: &'a BotOptions,
    ) -> Self {
        let now = Instant::now();
        Self {
            connection,
            pose,
            walker: None,
            ticks_since_position: 0,
            respawning: false,
            measurement: None,
            view_chunks: 0,
            large_packets: 0,
            next_client_tick: now,
            next_action: now,
            next_probe: now,
            sequence: 0,
            progress,
            options,
        }
    }

    async fn play(mut self, received: &[u8], mut phase: watch::Receiver<Phase>) -> BotReport {
        let mut filter = self.connection.filter(&handled_packets());
        let played = match self.receive(&mut filter, received) {
            Ok(()) => {
                self.play_until(Phase::Measured, &mut filter, &mut phase)
                    .await
            }
            Err(reason) => Err(reason),
        };
        if let Err(reason) = &played {
            self.progress.lost(&self.options.name, reason);
            self.miss_the_rest(&filter, &mut phase).await;
        }
        let report = self.report(played.err(), &filter);
        if report.disconnect.is_none() {
            let _ = self.play_until(Phase::Stop, &mut filter, &mut phase).await;
        }
        report
    }

    async fn play_until(
        &mut self,
        end: Phase,
        filter: &mut PacketFilter,
        phase: &mut watch::Receiver<Phase>,
    ) -> Result<(), String> {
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
                let Ok(current) = phase.has_changed().map(|_| *phase.borrow_and_update()) else {
                    return Ok(());
                };
                if current >= end {
                    return Ok(());
                }
                if current >= Phase::WarmUp && self.walker.is_none() {
                    self.start_moving()?;
                }
                if current == Phase::Measure && self.measurement.is_none() {
                    self.start_measuring(filter);
                }
                self.client_tick(now)?;
            }
            if self.acts() && self.next_action <= now {
                self.next_action = now + ACTION_INTERVAL;
                self.act_on_block()?;
            }
            if self.measures() && self.next_probe <= now {
                self.next_probe = now + PROBE_INTERVAL;
                self.send_probe(now)?;
            }
        }
    }

    /// A player who lost the connection sees no more ticks. That goes on until the measurement
    /// ends, also if it begins only now.
    async fn miss_the_rest(&mut self, filter: &PacketFilter, phase: &mut watch::Receiver<Phase>) {
        loop {
            let current = *phase.borrow_and_update();
            if current == Phase::Measure && self.measurement.is_none() {
                self.start_measuring(filter);
            }
            if current >= Phase::Measured || phase.changed().await.is_err() {
                return;
            }
        }
    }

    fn next_deadline(&self) -> Instant {
        let mut deadline = self.next_client_tick;
        if self.acts() {
            deadline = deadline.min(self.next_action);
        }
        if self.measures() {
            deadline = deadline.min(self.next_probe);
        }
        deadline
    }

    const fn acts(&self) -> bool {
        self.options.measures && self.walker.is_some()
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
        self.measurement = Some(Measurement::new(Instant::now(), self.traffic(filter)));
    }

    fn traffic(&self, filter: &PacketFilter) -> [u64; 4] {
        let version = CURRENT_MC_VERSION;
        let moves = [
            CUpdateEntityPos::to_id(version),
            CUpdateEntityPosRot::to_id(version),
            CEntityPositionSync::to_id(version),
        ];
        [
            self.connection.received,
            filter.packets,
            filter.count(&moves),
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
            measurement.client_ticked(now);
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

    fn act_on_block(&mut self) -> Result<(), String> {
        self.sequence += 1;
        let feet = BlockPos::floored_v(self.pose.position);
        self.connection.queue(&SPlayerAction {
            status: VarInt(Status::FinishedDigging as i32),
            position: feet.up_height(DIG_HEIGHT),
            face: 0,
            sequence: VarInt(self.sequence),
        })
    }

    fn send_probe(&mut self, now: Instant) -> Result<(), String> {
        if self.options.software == Software::Paper {
            self.act_on_block()?;
        } else {
            self.sequence += 1;
            self.connection.queue(&SPlayPingRequest {
                payload: self.sequence.into(),
            })?;
        }
        if let Some(measurement) = &mut self.measurement {
            measurement.probe(self.sequence, now);
        }
        Ok(())
    }

    fn handle(&mut self, id: i32, mut payload: &[u8]) -> Result<(), String> {
        let version = &CURRENT_MC_VERSION;
        let malformed = |err: ReadingError| format!("Malformed packet {id}: {err}");
        match id {
            id if id == CPingResponse::to_id(*version) => {
                let number = payload.get_i64_be().map_err(malformed)?;
                if let Some(measurement) = &mut self.measurement {
                    measurement.answered(number as i32, Instant::now());
                }
            }
            id if id == CAcknowledgeBlockChange::to_id(*version) => {
                let number = payload.get_var_int().map_err(malformed)?.0;
                if let Some(measurement) = &mut self.measurement {
                    let now = Instant::now();
                    measurement.ticked(now);
                    if self.options.software == Software::Paper {
                        measurement.answered(number, now);
                    }
                }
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
                if let Some(measurement) = &mut self.measurement {
                    measurement.clock_moved(game_time);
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

    fn report(&mut self, disconnect: Option<String>, filter: &PacketFilter) -> BotReport {
        let position = self.pose.position;
        let traffic = self.traffic(filter);
        let mut report = BotReport {
            index: self.options.seed,
            name: self.options.name.clone(),
            position: [position.x, position.y, position.z],
            view_chunks: self.view_chunks,
            ..Default::default()
        };
        if let Some(mut measurement) = self.measurement.take() {
            let now = Instant::now();
            let seconds = now.duration_since(measurement.started).as_secs_f64();
            let [received_bytes, received_packets, received_moves, sent_bytes] =
                std::array::from_fn(|i| traffic[i] - measurement.before[i]);
            let client_ticks = measurement.client_tick_intervals.len();
            report = BotReport {
                ticks: self.options.measures.then(|| measurement.ticks(now)),
                client_tps: disconnect.is_none().then(|| client_ticks as f64 / seconds),
                view_chunks: self.view_chunks.saturating_sub(measurement.chunks),
                chunks: measurement.chunks,
                teleports: measurement.teleports,
                deaths: measurement.deaths,
                received_bytes,
                received_packets,
                received_moves,
                sent_bytes,
                client_tick_intervals: measurement.client_tick_intervals,
                ..report
            };
        }
        BotReport {
            disconnect,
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

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test fails by panicking")]
mod tests {
    use std::sync::Arc;

    use pumpkin_util::math::vector3::Vector3;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream, tcp::OwnedWriteHalf},
        sync::{Mutex, mpsc},
        time::{interval, sleep},
    };

    use super::*;
    use pumpkin_util::math::vector3::Vector3;

    const WARM_UP: Duration = Duration::from_millis(300);
    const MEASURED: Duration = Duration::from_millis(1000);

    /// What a player reports about a server that only consists of `serve`.
    async fn report_of<F>(serve: impl FnOnce(TcpStream) -> F) -> BotReport
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stream = TcpStream::connect(address).await.unwrap();
        let server = tokio::spawn(serve(listener.accept().await.unwrap().0));

        let progress = Progress::new(1, mpsc::unbounded_channel().0);
        let options = BotOptions {
            address,
            name: "Bot0".to_owned(),
            view_distance: 8,
            behaviour: Behaviour::Stand,
            radius: 0.0,
            seed: 0,
            join_at: Instant::now(),
            measures: true,
            software: Software::Phynix,
        };
        let pose = Pose {
            position: Vector3::new(0.0, -60.0, 0.0),
            yaw: 0.0,
            pitch: 0.0,
        };
        let (phase, receiver) = watch::channel(Phase::Settle);
        let session = Session::new(Connection::new(stream, false), pose, &progress, &options);
        let (report, ()) = tokio::join!(session.play(&[], receiver), async {
            for (next, after) in [
                (Phase::WarmUp, WARM_UP),
                (Phase::Measure, WARM_UP),
                (Phase::Measured, MEASURED),
                (Phase::Stop, Duration::ZERO),
            ] {
                sleep(after).await;
                phase.send_replace(next);
            }
        });
        server.abort();
        report
    }

    /// Confirms block actions once per tick, and the confirmations are long on their way.
    async fn tick_far_away(stream: TcpStream) {
        const WAY: Duration = Duration::from_millis(200);
        async fn confirm(sequence: i32, writer: &Mutex<OwnedWriteHalf>) {
            sleep(WAY).await;
            let id = CAcknowledgeBlockChange::to_id(CURRENT_MC_VERSION);
            let mut body = Vec::new();
            VarInt(id).encode(&mut body).unwrap();
            VarInt(sequence).encode(&mut body).unwrap();
            body.insert(0, body.len() as u8);
            let _ = writer.lock().await.write_all(&body).await;
        }

        let (mut reader, writer) = stream.into_split();
        let writer = Arc::new(Mutex::new(writer));
        let mut filter = PacketFilter::new(false, &[SPlayerAction::to_id(CURRENT_MC_VERSION)]);
        let mut ticks = interval(CLIENT_TICK);
        let mut buffer = [0; 4096];
        let mut last = None;
        loop {
            tokio::select! {
                read = reader.read(&mut buffer) => {
                    let action = |_, mut payload: &[u8]| {
                        last = Some(SPlayerAction::read(&mut payload, &CURRENT_MC_VERSION).unwrap().sequence.0);
                        Ok(())
                    };
                    filter.feed(&buffer[..read.unwrap()], action).unwrap();
                }
                _ = ticks.tick() => if let Some(sequence) = last.take() {
                    let writer = writer.clone();
                    tokio::spawn(async move { confirm(sequence, &writer).await });
                }
            }
        }
    }

    #[tokio::test]
    async fn a_long_way_does_not_look_like_a_slow_server() {
        let report = report_of(tick_far_away).await;
        let tps = report.ticks.unwrap().tps;
        assert!((15.0..22.0).contains(&tps), "{tps}");
    }

    #[tokio::test]
    async fn a_lost_player_has_no_ticks() {
        let report = report_of(|stream| async { drop(stream) }).await;
        assert!(report.disconnect.is_some());
        assert_eq!(report.client_tps, None);
        let ticks = report.ticks.unwrap();
        assert_eq!(ticks.tps, 0.0);
        assert!(ticks.tick_interval_ms.p50 >= MEASURED.as_secs_f64() * 900.0);
    }
}
