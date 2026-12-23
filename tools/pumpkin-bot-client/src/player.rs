//! Bots that play: they walk on the ground, look around, place and break blocks, open chests, hit
//! back and chat.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ClientPacket, ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::play::{
            CChunkBatchEnd, CDamageEvent, CKeepAlive, COpenScreen, CPingResponse, CPlayDisconnect,
            CPlayPing, CPlayerPosition, CRespawn, CSetHealth,
        },
        packet_encoder::TCPNetworkEncoder,
        server::play::{
            FLAG_ON_GROUND, SAttack, SChatMessage, SChunkBatch, SClientCommand, SClientTickEnd,
            SCloseContainer, SKeepAlive, SPlayPingRequest, SPlayPong, SPlayerAction, SPlayerLoaded,
            SPlayerPosition, SPlayerPositionRotation, SPlayerRotation, SSetHeldItem, SSwingArm,
            SUseItemOn, Status,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError},
};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use tokio::{
    io::BufWriter,
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval},
};

use crate::{
    CHUNKS_PER_TICK, HeadlessBot, WriteHalf, accept_teleport, buffer_packet, flush,
    frames::FrameReader,
    ground::{Area, Ground},
};

/// Vanilla walking speed of 4.317 m/s in blocks per tick.
const WALK_SPEED: f64 = 0.21585;
/// First tick of a vanilla jump.
const JUMP_SPEED: f64 = 0.42;
/// Vanilla `LocalPlayer.POSITION_REMINDER_INTERVAL`.
const POSITION_REMINDER_INTERVAL: u32 = 20;
/// Dirt takes 15 ticks by hand.
const DIG_TICKS: u32 = 16;
/// How long a placed block stays.
const BLOCK_TICKS: u32 = 10;
/// A sword is ready again after this.
const ATTACK_TICKS: u32 = 13;
const CHEST_REACH: f64 = 3.0;
/// A player talks every two minutes.
const CHAT_CHANCE: f64 = 1.0 / 2400.0;
const PING_TICKS: u32 = 10;
/// A bot that got no chunks for this long has all of them.
const QUIET_TICKS: u32 = 40;
const FACE_UP: i32 = 1;
const DIRT_SLOT: i16 = 0;
const SWORD_SLOT: i16 = 1;
/// Farther away than this the bot was not put into its area yet.
const AREA_REACH: f64 = 256.0;
const PHRASES: [&str; 6] = [
    "hello everybody",
    "does anyone have some iron?",
    "I am building a house over here",
    "watch out, there is a creeper behind you",
    "lol",
    "good night, I will be back tomorrow",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Walk, look, build, open chests, hit back and chat.
    Play,
    Walk,
    Stand,
}

/// The place a group of bots plays in.
pub struct Playground {
    pub ground: Ground,
    pub area: Area,
    /// Columns with a chest on the ground.
    pub chests: Vec<(i32, i32)>,
}

pub struct PlayerOptions {
    pub address: SocketAddr,
    pub name: String,
    pub view_distance: i8,
    pub scenario: Scenario,
    pub seed: u64,
    /// Time between two ticks of the client.
    pub tick: Duration,
    pub playground: Arc<Playground>,
    /// What to add to a column of the playground to get this bot's own copy of it.
    pub offset: (i32, i32),
    /// Hears the name of the bot as soon as it can be moved to its place.
    pub joined: mpsc::UnboundedSender<String>,
    /// Whether to measure how long the server takes to answer.
    pub pings: bool,
}

/// What all bots together did. Only grows.
#[derive(Default)]
pub struct Counters {
    pub joined: AtomicU32,
    /// Bots that are in their area, have their chunks and play.
    pub settled: AtomicU32,
    pub lost: AtomicU32,
    pub chunks: AtomicU64,
    pub bytes_received: AtomicU64,
    pub packets_sent: AtomicU64,
    /// Ticks the bots ran. Fewer than they should means that they were starved.
    pub ticks: AtomicU64,
    pub blocks: AtomicU64,
    pub chests: AtomicU64,
    pub hits: AtomicU64,
    pub messages: AtomicU64,
    pub deaths: AtomicU64,
    /// Answer times since they were taken last.
    pub pings: Mutex<Vec<Duration>>,
    /// Why the first bot lost its connection.
    pub first_loss: Mutex<Option<String>>,
}

impl Counters {
    fn add(counter: &AtomicU64, count: u64) {
        counter.fetch_add(count, Ordering::Relaxed);
    }
}

/// Joins and plays until `stop` changes. A bot that ends any other way is lost.
pub async fn run(options: PlayerOptions, counters: &Counters, mut stop: watch::Receiver<bool>) {
    let result = tokio::select! {
        result = play(&options, counters) => result,
        _ = stop.wait_for(|stop| *stop) => return,
    };
    if let Err(error) = result {
        counters.lost.fetch_add(1, Ordering::Relaxed);
        counters
            .first_loss
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| format!("{}: {error}", options.name));
    }
}

async fn play(options: &PlayerOptions, counters: &Counters) -> Result<(), String> {
    let mut bot =
        HeadlessBot::connect_and_join(options.address, &options.name, options.view_distance)
            .await?;
    counters.joined.fetch_add(1, Ordering::Relaxed);
    let _ = options.joined.send(options.name.clone());
    let reader = bot
        .reader
        .reader_mut()
        .ok_or_else(|| "The connection has no reader".to_owned())?;
    let mut frames = FrameReader::new(bot.compressed);
    let mut player = Player {
        writer: bot.writer,
        position: bot.position,
        yaw: bot.yaw,
        pitch: bot.pitch,
        entity_id: bot.entity_id,
        rng: StdRng::seed_from_u64(options.seed),
        doing: Doing::Idle { ticks: 0 },
        ticks_since_position: 0,
        ticks_since_attack: 0,
        ticks_since_ping: 0,
        ticks_since_chunks: 0,
        settled: false,
        ping_sent: None,
        sequence: 0,
        slot: DIRT_SLOT,
        attacker: None,
        respawning: false,
        sent: 0,
        counters,
        options,
    };
    let mut ticks = interval(options.tick);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            read = frames.fill(reader) => {
                match read {
                    Ok(0) => return Err("The server closed the connection".to_owned()),
                    Ok(read) => Counters::add(&counters.bytes_received, read as u64),
                    Err(error) => return Err(format!("Connection lost: {error}")),
                }
                while let Some((id, payload)) = frames.next_packet()? {
                    player.handle(id, &payload).await?;
                }
            }
            _ = ticks.tick() => player.tick().await?,
        }
        if player.sent > 0 {
            Counters::add(&counters.packets_sent, std::mem::take(&mut player.sent));
            flush(&mut player.writer).await?;
        }
    }
}

enum Doing {
    Idle {
        ticks: u32,
    },
    Walk {
        to: (i32, i32),
        then: Then,
    },
    /// A placed block stands until the ticks are over.
    Build {
        block: BlockPos,
        ticks: u32,
    },
    Dig {
        block: BlockPos,
        ticks: u32,
    },
    Chest {
        ticks: u32,
        window: Option<VarInt>,
    },
}

#[derive(Clone, Copy)]
enum Then {
    Rest,
    Build,
    OpenChest,
}

struct Player<'a> {
    writer: TCPNetworkEncoder<BufWriter<WriteHalf>>,
    position: Vector3<f64>,
    yaw: f32,
    pitch: f32,
    entity_id: i32,
    rng: StdRng,
    doing: Doing,
    ticks_since_position: u32,
    ticks_since_attack: u32,
    ticks_since_ping: u32,
    ticks_since_chunks: u32,
    settled: bool,
    ping_sent: Option<Instant>,
    /// Vanilla numbers the block changes a client predicts.
    sequence: i32,
    slot: i16,
    attacker: Option<i32>,
    respawning: bool,
    /// Packets that wait to be flushed.
    sent: u64,
    counters: &'a Counters,
    options: &'a PlayerOptions,
}

impl Player<'_> {
    async fn send<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        self.sent += 1;
        buffer_packet(&mut self.writer, packet).await
    }

    async fn tick(&mut self) -> Result<(), String> {
        Counters::add(&self.counters.ticks, 1);
        self.ticks_since_position += 1;
        self.ticks_since_attack += 1;
        if self.options.pings {
            self.ping().await?;
        }
        if !self.settled {
            self.settle();
        } else if self.options.scenario != Scenario::Stand {
            self.act().await?;
        }
        if self.ticks_since_position >= POSITION_REMINDER_INTERVAL {
            self.send_position(FLAG_ON_GROUND).await?;
        }
        self.send(&SClientTickEnd).await
    }

    fn settle(&mut self) {
        if !self.is_in_area() {
            self.ticks_since_chunks = 0;
            return;
        }
        self.ticks_since_chunks += 1;
        if self.ticks_since_chunks >= QUIET_TICKS {
            self.settled = true;
            self.counters.settled.fetch_add(1, Ordering::Relaxed);
        }
    }

    async fn ping(&mut self) -> Result<(), String> {
        self.ticks_since_ping += 1;
        if self.ping_sent.is_some() || self.ticks_since_ping < PING_TICKS {
            return Ok(());
        }
        self.ticks_since_ping = 0;
        self.ping_sent = Some(Instant::now());
        self.send(&SPlayPingRequest { payload: 0 }).await
    }

    const fn column(&self) -> (i32, i32) {
        (
            self.position.x.floor() as i32 - self.options.offset.0,
            self.position.z.floor() as i32 - self.options.offset.1,
        )
    }

    fn feet(&self, (x, z): (i32, i32)) -> Option<i32> {
        let playground = &self.options.playground;
        let walkable = playground.area.contains(x, z) && !playground.chests.contains(&(x, z));
        walkable.then(|| playground.ground.feet(x, z)).flatten()
    }

    fn is_in_area(&self) -> bool {
        let (x, z) = self.column();
        let area = &self.options.playground.area.columns;
        area.first()
            .is_some_and(|first| f64::from(x - first.0).hypot(f64::from(z - first.1)) < AREA_REACH)
    }

    async fn act(&mut self) -> Result<(), String> {
        let plays = self.options.scenario == Scenario::Play;
        if plays {
            if self.ticks_since_attack >= ATTACK_TICKS
                && let Some(entity) = self.attacker.take()
            {
                self.attack(entity).await?;
            }
            if self.rng.random_bool(CHAT_CHANCE) {
                self.chat().await?;
            }
        }
        match self.doing {
            Doing::Idle { ticks: 0 } => self.decide(),
            Doing::Idle { ticks } => {
                self.doing = Doing::Idle { ticks: ticks - 1 };
                if self.rng.random_bool(0.1) {
                    self.look_around().await?;
                }
            }
            Doing::Walk { to, then } => self.walk(to, then).await?,
            Doing::Build { block, ticks: 0 } => {
                self.dig(Status::StartedDigging, block).await?;
                self.doing = Doing::Dig {
                    block,
                    ticks: DIG_TICKS,
                };
            }
            Doing::Build { block, ticks } => {
                self.doing = Doing::Build {
                    block,
                    ticks: ticks - 1,
                };
            }
            Doing::Dig { block, ticks: 0 } => {
                self.dig(Status::FinishedDigging, block).await?;
                Counters::add(&self.counters.blocks, 1);
                self.doing = Doing::Idle { ticks: 5 };
            }
            Doing::Dig { block, ticks } => {
                self.swing().await?;
                self.doing = Doing::Dig {
                    block,
                    ticks: ticks - 1,
                };
            }
            Doing::Chest { ticks: 0, window } => {
                if let Some(window_id) = window {
                    self.send(&SCloseContainer { window_id }).await?;
                    Counters::add(&self.counters.chests, 1);
                }
                self.decide();
            }
            Doing::Chest { ticks, window } => {
                self.doing = Doing::Chest {
                    ticks: ticks - 1,
                    window,
                };
            }
        }
        Ok(())
    }

    /// Picks the next place to go to and what to do there.
    fn decide(&mut self) {
        let playground = &self.options.playground;
        let choice = self.rng.random_range(0..100);
        let (places, then) = if self.options.scenario == Scenario::Play {
            match choice {
                0..15 if !playground.chests.is_empty() => (&playground.chests, Then::OpenChest),
                0..45 => (&playground.area.columns, Then::Build),
                _ => (&playground.area.columns, Then::Rest),
            }
        } else {
            (&playground.area.columns, Then::Rest)
        };
        let to = places[self.rng.random_range(0..places.len())];
        self.doing = Doing::Walk { to, then };
    }

    async fn walk(&mut self, to: (i32, i32), then: Then) -> Result<(), String> {
        let offset = self.options.offset;
        let target = (
            f64::from(to.0 + offset.0) + 0.5,
            f64::from(to.1 + offset.1) + 0.5,
        );
        let (dx, dz) = (target.0 - self.position.x, target.1 - self.position.z);
        let distance = dx.hypot(dz);
        let reach = if matches!(then, Then::OpenChest) {
            CHEST_REACH
        } else {
            WALK_SPEED
        };
        if distance <= reach {
            return self.arrive(to, then).await;
        }
        let step = Vector3::new(
            self.position.x + dx / distance * WALK_SPEED,
            self.position.y,
            self.position.z + dz / distance * WALK_SPEED,
        );
        let next = (
            step.x.floor() as i32 - offset.0,
            step.z.floor() as i32 - offset.1,
        );
        let Some(feet) = self.feet(next).map(f64::from) else {
            // Water, a wall or a chest. Somebody who was put next to the area goes on anyway.
            if self.feet(self.column()).is_some() {
                self.decide();
                return Ok(());
            }
            self.position = step;
            return self.send_position(FLAG_ON_GROUND).await;
        };
        let climb = feet - self.position.y;
        if climb > 1.0 {
            self.decide();
            return Ok(());
        }
        if climb > 0.0 {
            // Up first, then forward.
            self.position.y += climb.min(JUMP_SPEED);
            return self.send_position(0).await;
        }
        self.position = Vector3::new(step.x, feet, step.z);
        // Minecraft's yaw 0 looks to +Z and a quarter turn to -X.
        let yaw = (-dx).atan2(dz).to_degrees() as f32;
        if (yaw - self.yaw).abs() < 0.5 {
            return self.send_position(FLAG_ON_GROUND).await;
        }
        self.yaw = yaw;
        self.ticks_since_position = 0;
        self.send(&SPlayerPositionRotation {
            position: self.position,
            yaw,
            pitch: self.pitch,
            collision: FLAG_ON_GROUND,
        })
        .await
    }

    async fn arrive(&mut self, to: (i32, i32), then: Then) -> Result<(), String> {
        match then {
            Then::Rest => {
                self.doing = Doing::Idle {
                    ticks: self.rng.random_range(10..60),
                };
            }
            Then::Build => {
                let feet = self.feet(to);
                let beside = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .map(|(x, z)| (to.0 + x, to.1 + z))
                    .into_iter()
                    .find(|column| self.feet(*column) == feet);
                let (Some(feet), Some(column)) = (feet, beside) else {
                    self.decide();
                    return Ok(());
                };
                self.hold(DIRT_SLOT).await?;
                self.use_block(column, feet - 1).await?;
                self.doing = Doing::Build {
                    block: self.block(column, feet),
                    ticks: BLOCK_TICKS,
                };
            }
            Then::OpenChest => {
                let ground = self.options.playground.ground.feet(to.0, to.1);
                if let Some(feet) = ground {
                    self.use_block(to, feet).await?;
                }
                self.doing = Doing::Chest {
                    ticks: self.rng.random_range(20..60),
                    window: None,
                };
            }
        }
        Ok(())
    }

    const fn block(&self, (x, z): (i32, i32), y: i32) -> BlockPos {
        BlockPos::new(x + self.options.offset.0, y, z + self.options.offset.1)
    }

    const fn next_sequence(&mut self) -> VarInt {
        self.sequence += 1;
        VarInt(self.sequence)
    }

    async fn hold(&mut self, slot: i16) -> Result<(), String> {
        if self.slot == slot {
            return Ok(());
        }
        self.slot = slot;
        self.send(&SSetHeldItem { slot }).await
    }

    async fn use_block(&mut self, column: (i32, i32), y: i32) -> Result<(), String> {
        let packet = SUseItemOn {
            hand: VarInt(0),
            position: self.block(column, y),
            face: VarInt(FACE_UP),
            cursor_pos: Vector3::new(0.5, 1.0, 0.5),
            inside_block: false,
            is_against_world_border: false,
            sequence: self.next_sequence(),
        };
        self.send(&packet).await?;
        self.swing().await
    }

    async fn dig(&mut self, status: Status, position: BlockPos) -> Result<(), String> {
        let packet = SPlayerAction {
            status: VarInt(status as i32),
            position,
            face: FACE_UP as u8,
            sequence: self.next_sequence(),
        };
        self.send(&packet).await
    }

    async fn swing(&mut self) -> Result<(), String> {
        self.send(&SSwingArm { hand: VarInt(0) }).await
    }

    async fn attack(&mut self, entity: i32) -> Result<(), String> {
        self.ticks_since_attack = 0;
        self.hold(SWORD_SLOT).await?;
        Counters::add(&self.counters.hits, 1);
        self.send(&SAttack {
            entity_id: VarInt(entity),
        })
        .await?;
        self.swing().await
    }

    async fn chat(&mut self) -> Result<(), String> {
        Counters::add(&self.counters.messages, 1);
        let message = PHRASES[self.rng.random_range(0..PHRASES.len())];
        self.send(&SChatMessage {
            message,
            timestamp: 0,
            salt: 0,
            signature: None,
            message_count: VarInt(0),
            acknowledged: &[0; 3],
            checksum: 0,
        })
        .await
    }

    async fn look_around(&mut self) -> Result<(), String> {
        self.yaw = self.rng.random_range(-180.0..180.0);
        self.pitch = self.rng.random_range(-30.0..30.0);
        self.send(&SPlayerRotation {
            yaw: self.yaw,
            pitch: self.pitch,
            ground: true,
            horizontal_collision: false,
        })
        .await
    }

    async fn send_position(&mut self, collision: u8) -> Result<(), String> {
        self.ticks_since_position = 0;
        self.send(&SPlayerPosition {
            position: self.position,
            collision,
        })
        .await
    }

    async fn handle(&mut self, id: i32, payload: &Bytes) -> Result<(), String> {
        let version = &CURRENT_MC_VERSION;
        let malformed = |error: ReadingError| format!("Malformed packet {id}: {error}");
        let mut payload = &payload[..];
        if id == CPingResponse::to_id(*version) {
            if let Some(sent) = self.ping_sent.take() {
                self.counters
                    .pings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(sent.elapsed());
            }
        } else if id == CKeepAlive::to_id(*version) {
            let CKeepAlive { keep_alive_id } =
                CKeepAlive::read(&mut payload, version).map_err(malformed)?;
            self.send(&SKeepAlive { keep_alive_id }).await?;
        } else if id == CPlayPing::to_id(*version) {
            let id = payload.get_i32_be().map_err(malformed)?;
            self.send(&SPlayPong { id }).await?;
        } else if id == CChunkBatchEnd::to_id(*version) {
            let count = payload.get_var_int().map_err(malformed)?.0;
            Counters::add(&self.counters.chunks, count.max(0) as u64);
            self.ticks_since_chunks = 0;
            self.send(&SChunkBatch {
                chunks_per_tick: CHUNKS_PER_TICK,
            })
            .await?;
        } else if id == CPlayerPosition::to_id(*version) {
            self.sent += 1;
            accept_teleport(
                &mut self.writer,
                payload,
                &mut self.position,
                &mut self.yaw,
                &mut self.pitch,
            )
            .await?;
            self.doing = Doing::Idle { ticks: 0 };
            if std::mem::take(&mut self.respawning) {
                self.send(&SPlayerLoaded).await?;
            }
        } else if id == COpenScreen::to_id(*version) {
            let opened = payload.get_var_int().map_err(malformed)?;
            if let Doing::Chest { window, .. } = &mut self.doing {
                *window = Some(opened);
            } else {
                self.send(&SCloseContainer { window_id: opened }).await?;
            }
        } else if id == CDamageEvent::to_id(*version) {
            let hurt = payload.get_var_int().map_err(malformed)?.0;
            let _kind = payload.get_var_int().map_err(malformed)?;
            // One more than the entity, 0 is nobody.
            let cause = payload.get_var_int().map_err(malformed)?.0 - 1;
            if hurt == self.entity_id && cause >= 0 && cause != self.entity_id {
                self.attacker = Some(cause);
            }
        } else if id == CSetHealth::to_id(*version) {
            let health = CSetHealth::read(&mut payload, version).map_err(malformed)?;
            if health.health <= 0.0 {
                Counters::add(&self.counters.deaths, 1);
                self.send(&SClientCommand::new(VarInt(
                    SClientCommand::PERFORM_RESPAWN,
                )))
                .await?;
            }
        } else if id == CRespawn::to_id(*version) {
            self.respawning = true;
        } else if id == CPlayDisconnect::to_id(*version) {
            let reason = payload.get_component(version).map_err(malformed)?;
            return Err(format!("Kicked: {}", reason.get_text()));
        }
        Ok(())
    }
}
