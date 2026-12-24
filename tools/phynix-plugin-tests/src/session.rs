//! One bot: a connection that does what the test script asks and tells what happens to it.

use std::{collections::HashMap, net::SocketAddr, pin::pin, time::Duration};

use pumpkin_bot_client::{
    CHUNKS_PER_TICK, HeadlessBot, ReadHalf, WriteHalf, accept_teleport, kick_reason,
    send_framed_packet,
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ClientPacket, RawPacket, ServerPacket,
    codec::{item_stack_seralizer::OptionalItemStackHash, var_int::VarInt},
    java::{
        client::play::{
            CChunkBatchEnd, CChunkData, CCommandSuggestions, CGameEvent, CKeepAlive, CParticle,
            CPlayDisconnect, CPlayPing, CPlayerPosition, CRespawn, CSetBorderLerpSize,
            CSetBorderSize, CSoundEffect, CUpdateTime, GameEvent,
        },
        packet_decoder::TCPNetworkDecoder,
        packet_encoder::TCPNetworkEncoder,
        server::play::{
            Action as PlayerCommand, FLAG_ON_GROUND, SAttack, SChatCommand, SChatMessage,
            SChunkBatch, SClickSlot, SClientCommand, SClientTickEnd, SCloseContainer,
            SCommandSuggestion, SContainerButtonClick, SCustomPayload, SInteract, SKeepAlive,
            SMoveVehicle, SPlaceRecipe, SPlayPong, SPlayResourcePack, SPlayerAction,
            SPlayerCommand, SPlayerInput, SPlayerLoaded, SPlayerPosition, SPlayerPositionRotation,
            SRenameItem, SSelectTrade, SSetHeldItem, SSwingArm, SUpdateSign, SUseItem, SUseItemOn,
            SlotActionType, Status,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::NetworkReadExt,
};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{BufReader, BufWriter},
    sync::mpsc::{UnboundedReceiver, UnboundedSender},
    time::{Instant, MissedTickBehavior, interval},
};

use crate::view::{View, block_text, read_text};

const CLIENT_TICK: Duration = Duration::from_millis(50);
/// Vanilla walking speed of 4.317 m/s in blocks per tick.
const WALK_SPEED: f64 = 0.21585;
/// Vanilla `LocalPlayer.POSITION_REMINDER_INTERVAL`.
const POSITION_REMINDER_INTERVAL: u32 = 20;
const GRAVITY: f64 = 0.08;
const AIR_DRAG: f64 = 0.98;
/// How long an action may wait for the server when the script says nothing else.
const PATIENCE: f64 = 20.0;

/// What a player sees or hears, as the name of an event.
fn seen(id: i32, payload: &[u8]) -> Option<&'static str> {
    let version = CURRENT_MC_VERSION;
    let game_event = |event: GameEvent| {
        id == CGameEvent::to_id(version) && payload.first() == Some(&(event as u8))
    };
    match id {
        _ if game_event(GameEvent::BeginRaining) => Some("rain starts"),
        _ if game_event(GameEvent::EndRaining) => Some("rain ends"),
        _ if game_event(GameEvent::EnabledRespawnScreen) => Some("death screen"),
        // Without a clock it is only the age of the world, which comes every second.
        id if id == CUpdateTime::to_id(version) && payload.get(8) != Some(&0) => Some("clock"),
        id if id == CChunkData::to_id(version) => Some("chunk"),
        id if id == CParticle::to_id(version) => Some("particles"),
        id if id == CSoundEffect::to_id(version) => Some("sound"),
        id if id == CSetBorderSize::to_id(version) => Some("border size"),
        id if id == CSetBorderLerpSize::to_id(version) => Some("border moves"),
        _ => None,
    }
}

const fn default_view_distance() -> i8 {
    5
}

const fn walk_speed() -> f64 {
    WALK_SPEED
}

const fn default_patience() -> f64 {
    PATIENCE
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    Join {
        address: SocketAddr,
        #[serde(default = "default_view_distance")]
        view_distance: i8,
    },
    Leave,
    /// Answers when the player has been ticked: everything sent before has been handled.
    Sync {
        #[serde(default = "default_patience")]
        within: f64,
    },
    State,
    Entities,
    Players,
    Blocks {
        at: Vec<[i32; 3]>,
    },
    Chat {
        text: String,
    },
    Command {
        text: String,
    },
    Complete {
        text: String,
    },
    Look {
        yaw: f32,
        pitch: f32,
    },
    /// In a straight line, without looking at walls.
    Walk {
        to: [f64; 2],
        /// Blocks per tick.
        #[serde(default = "walk_speed")]
        speed: f64,
    },
    /// What the client says while it steers a boat or horse to this place.
    Steer {
        at: [f64; 3],
    },
    Sneak {
        on: bool,
    },
    Hold {
        slot: i16,
    },
    Dig {
        at: [i32; 3],
        /// Client ticks until the block is broken, 0 for creative mode.
        #[serde(default)]
        ticks: u32,
    },
    UseOn {
        at: [i32; 3],
        face: i32,
    },
    Use {
        /// Client ticks until the button is let go.
        #[serde(default)]
        ticks: u32,
    },
    Attack {
        entity: i32,
    },
    Interact {
        entity: i32,
    },
    /// What the inventory key does on a horse.
    OpenMount,
    SwapHands,
    Drop {
        #[serde(default)]
        all: bool,
    },
    Click {
        slot: i16,
        #[serde(default)]
        button: i8,
        #[serde(default)]
        mode: i32,
    },
    Rename {
        name: String,
    },
    Button {
        button: i32,
    },
    SelectTrade {
        index: i32,
    },
    /// Clicks on this recipe in the recipe book.
    PlaceRecipe {
        recipe: i32,
        #[serde(default)]
        all: bool,
    },
    Close,
    /// Writes on the front of a sign, as if its window were done.
    Sign {
        at: [i32; 3],
        lines: [String; 4],
    },
    Respawn,
    /// A message of a mod in this channel.
    Payload {
        channel: String,
        text: String,
    },
    /// What became of a resource pack, as the number of the packet.
    Pack {
        pack: uuid::Uuid,
        result: i32,
    },
}

pub type Requests = UnboundedReceiver<(u64, Action)>;
type Reader = TCPNetworkDecoder<BufReader<ReadHalf>>;

/// Where the lines for the script go.
#[derive(Clone)]
pub struct Output {
    pub bot: String,
    pub lines: UnboundedSender<Value>,
}

impl Output {
    fn event(&self, mut event: Value) {
        event["bot"] = json!(self.bot);
        let _ = self.lines.send(event);
    }

    fn answer(&self, id: u64, answer: Result<Value, String>) {
        let _ = self.lines.send(match answer {
            Ok(value) => json!({"id": id, "ok": value}),
            Err(err) => json!({"id": id, "error": err}),
        });
    }
}

struct Waiting {
    request: u64,
    until: Instant,
    seconds: f64,
}

enum Later {
    FinishDigging([i32; 3]),
    Release,
}

struct Session {
    writer: TCPNetworkEncoder<BufWriter<WriteHalf>>,
    output: Output,
    view: View,
    position: Vector3<f64>,
    yaw: f32,
    pitch: f32,
    fall_speed: f64,
    ticks: u32,
    last_position_tick: u32,
    respawning: bool,
    sequence: i32,
    /// Requests that are answered when the server confirms their sequence number.
    unconfirmed: HashMap<i32, Waiting>,
    /// Tab completions by their id.
    completions: HashMap<i32, Waiting>,
    /// The request, where to and how fast.
    walk: Option<(u64, [f64; 2], f64)>,
    later: Vec<(u32, u64, Later)>,
}

/// Joins and plays until the script or the server ends the connection.
pub async fn run(
    join_request: u64,
    address: SocketAddr,
    view_distance: i8,
    mut requests: Requests,
    output: Output,
) {
    let bot = match HeadlessBot::connect_and_join(address, &output.bot, view_distance).await {
        Ok(bot) => bot,
        Err(err) => return output.answer(join_request, Err(err)),
    };
    let mut view = View::new();
    for packet in &bot.config_packets {
        if let Err(err) = view.read_registry(packet) {
            output.event(json!({"event": "unreadable_registry", "text": err.to_string()}));
        }
    }
    for packet in &bot.early_packets {
        view.apply(packet, &mut |event| output.event(event));
    }
    let mut session = Session {
        writer: bot.writer,
        output,
        view,
        position: bot.position,
        yaw: bot.yaw,
        pitch: bot.pitch,
        fall_speed: 0.0,
        ticks: 0,
        last_position_tick: 0,
        respawning: false,
        sequence: 0,
        unconfirmed: HashMap::new(),
        completions: HashMap::new(),
        walk: None,
        later: Vec::new(),
    };
    session.output.answer(join_request, Ok(session.state()));
    let reason = match session.play(bot.reader, &mut requests).await {
        Ok(()) => "left".to_owned(),
        Err(err) => err,
    };
    session
        .output
        .event(json!({"event": "disconnected", "text": reason}));
    // Nobody waits for ever.
    requests.close();
    let error = || Err(format!("The connection has ended: {reason}"));
    let waiting = session
        .unconfirmed
        .drain()
        .chain(session.completions.drain());
    let mut open: Vec<u64> = waiting.map(|(_, waiting)| waiting.request).collect();
    open.extend(session.walk.map(|(request, ..)| request));
    open.extend(session.later.iter().map(|(_, request, _)| *request));
    while let Some((request, _)) = requests.recv().await {
        open.push(request);
    }
    for request in open {
        session.output.answer(request, error());
    }
}

/// The error if a packet could not be sent. Other errors end the session.
fn lost_connection(result: Result<(), String>) -> Result<Option<String>, String> {
    match result {
        Err(err) if err.starts_with("Failed to") => Ok(Some(err)),
        other => other.map(|()| None),
    }
}

impl Session {
    async fn play(&mut self, mut reader: Reader, requests: &mut Requests) -> Result<(), String> {
        let mut client_ticks = interval(CLIENT_TICK);
        client_ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // Whoever is thrown out may notice it at its own next packet, before it reads why.
        let mut closed: Option<String> = None;
        loop {
            // Reading a packet can't be cancelled half way, so the same read goes on.
            let mut read = pin!(reader.get_raw_packet());
            let packet = loop {
                let sent = tokio::select! {
                    packet = &mut read => break packet,
                    _ = client_ticks.tick(), if closed.is_none() => self.client_tick().await,
                    request = requests.recv(), if closed.is_none() => match request {
                        Some((id, Action::Leave)) => {
                            self.output.answer(id, Ok(Value::Null));
                            return Ok(());
                        }
                        Some((id, action)) => self.act(id, action).await,
                        None => return Ok(()),
                    },
                };
                closed = lost_connection(sent)?;
            };
            let handled = match packet {
                Ok(packet) if closed.is_none() => self.handle(&packet).await,
                Ok(packet) if packet.id == CPlayDisconnect::to_id(CURRENT_MC_VERSION) => {
                    return Err(kick_reason(&packet.payload));
                }
                Ok(_) => continue,
                Err(err) => {
                    return Err(closed.unwrap_or_else(|| format!("Connection lost: {err}")));
                }
            };
            closed = lost_connection(handled)?;
        }
    }

    async fn send<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        send_framed_packet(&mut self.writer, packet).await
    }

    fn state(&self) -> Value {
        let mut state = self.view.state();
        state["position"] = json!([self.position.x, self.position.y, self.position.z]);
        state["yaw"] = json!(self.yaw);
        state["pitch"] = json!(self.pitch);
        state
    }

    const fn next_sequence(&mut self) -> VarInt {
        self.sequence += 1;
        VarInt(self.sequence)
    }

    /// Answers the request when the server has confirmed the last sequence number.
    fn answer_when_confirmed(&mut self, request: u64, seconds: f64) {
        let waiting = Waiting {
            request,
            until: Instant::now() + Duration::from_secs_f64(seconds),
            seconds,
        };
        self.unconfirmed.insert(self.sequence, waiting);
    }

    async fn player_action(
        &mut self,
        status: Status,
        at: [i32; 3],
        with_sequence: bool,
    ) -> Result<(), String> {
        let sequence = if with_sequence {
            self.next_sequence()
        } else {
            VarInt(0)
        };
        self.send(&SPlayerAction {
            status: VarInt(status as i32),
            position: BlockPos::new(at[0], at[1], at[2]),
            face: 1,
            sequence,
        })
        .await
    }

    async fn swing(&mut self) -> Result<(), String> {
        self.send(&SSwingArm { hand: VarInt(0) }).await
    }

    #[expect(clippy::too_many_lines, reason = "one arm for each action")]
    async fn act(&mut self, request: u64, action: Action) -> Result<(), String> {
        let mut answer = Value::Null;
        match action {
            Action::Join { .. } | Action::Leave => {
                self.output
                    .answer(request, Err("Already joined".to_owned()));
                return Ok(());
            }
            Action::State => answer = self.state(),
            Action::Entities => answer = self.view.entities(),
            Action::Players => answer = self.view.players(),
            Action::Blocks { at } => {
                let blocks = at
                    .into_iter()
                    .map(|position| self.view.block_state(position).map(block_text));
                answer = json!(blocks.collect::<Vec<_>>());
            }
            Action::Sync { within } => {
                let at = [
                    self.position.x.floor() as i32,
                    self.position.y.floor() as i32,
                    self.position.z.floor() as i32,
                ];
                self.player_action(Status::CancelledDigging, at, true)
                    .await?;
                self.answer_when_confirmed(request, within);
                return Ok(());
            }
            Action::Chat { text } => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                self.send(&SChatMessage {
                    message: &text,
                    timestamp: now.as_millis() as i64,
                    salt: 0,
                    signature: None,
                    message_count: VarInt(0),
                    acknowledged: &[0; 3],
                    checksum: 0,
                })
                .await?;
            }
            Action::Command { text } => self.send(&SChatCommand { command: &text }).await?,
            Action::Complete { text } => {
                let id = self.next_sequence();
                let waiting = Waiting {
                    request,
                    until: Instant::now() + Duration::from_secs_f64(PATIENCE),
                    seconds: PATIENCE,
                };
                self.completions.insert(id.0, waiting);
                self.send(&SCommandSuggestion { id, command: &text })
                    .await?;
                return Ok(());
            }
            Action::Look { yaw, pitch } => {
                self.yaw = yaw;
                self.pitch = pitch;
                self.send_position(true).await?;
            }
            Action::Walk { to, speed } => {
                self.walk = Some((request, to, speed));
                self.send(&SPlayerInput {
                    input: SPlayerInput::FORWARD,
                })
                .await?;
                return Ok(());
            }
            Action::Steer { at } => {
                self.send(&SMoveVehicle {
                    x: at[0],
                    y: at[1],
                    z: at[2],
                    yaw: 0.0,
                    pitch: 0.0,
                    on_ground: true,
                })
                .await?;
            }
            Action::Sneak { on } => {
                let input = if on { SPlayerInput::SNEAK } else { 0 };
                self.send(&SPlayerInput { input }).await?;
            }
            Action::Hold { slot } => {
                self.view.held = slot as u8;
                self.send(&SSetHeldItem { slot }).await?;
            }
            Action::Dig { at, ticks } => {
                self.player_action(Status::StartedDigging, at, true).await?;
                self.swing().await?;
                if ticks == 0 {
                    self.answer_when_confirmed(request, PATIENCE);
                } else {
                    let later = (self.ticks + ticks, request, Later::FinishDigging(at));
                    self.later.push(later);
                }
                return Ok(());
            }
            Action::UseOn { at, face } => {
                let cursor_pos = match face {
                    0 => Vector3::new(0.5, 0.0, 0.5),
                    1 => Vector3::new(0.5, 1.0, 0.5),
                    2 => Vector3::new(0.5, 0.5, 0.0),
                    3 => Vector3::new(0.5, 0.5, 1.0),
                    4 => Vector3::new(0.0, 0.5, 0.5),
                    _ => Vector3::new(1.0, 0.5, 0.5),
                };
                let sequence = self.next_sequence();
                self.send(&SUseItemOn {
                    hand: VarInt(0),
                    position: BlockPos::new(at[0], at[1], at[2]),
                    face: VarInt(face),
                    cursor_pos,
                    inside_block: false,
                    is_against_world_border: false,
                    sequence,
                })
                .await?;
                self.swing().await?;
                self.answer_when_confirmed(request, PATIENCE);
                return Ok(());
            }
            Action::Use { ticks } => {
                let sequence = self.next_sequence();
                self.send(&SUseItem {
                    hand: VarInt(0),
                    sequence,
                    yaw: self.yaw,
                    pitch: self.pitch,
                })
                .await?;
                if ticks == 0 {
                    self.answer_when_confirmed(request, PATIENCE);
                } else {
                    self.later
                        .push((self.ticks + ticks, request, Later::Release));
                }
                return Ok(());
            }
            Action::Attack { entity } => {
                self.send(&SAttack {
                    entity_id: VarInt(entity),
                })
                .await?;
                self.swing().await?;
            }
            Action::Interact { entity } => {
                self.send(&SInteract {
                    entity_id: VarInt(entity),
                    r#type: VarInt(2),
                    target_position: Some(Vector3::new(0.0, 0.5, 0.0)),
                    hand: Some(VarInt(0)),
                    sneaking: false,
                })
                .await?;
                self.swing().await?;
            }
            Action::OpenMount => {
                self.send(&SPlayerCommand {
                    entity_id: VarInt(self.view.entity_id),
                    action: PlayerCommand::OpenVehicleInventory,
                    jump_boost: VarInt(0),
                })
                .await?;
            }
            Action::Payload { channel, text } => {
                self.send(&SCustomPayload {
                    channel: &channel,
                    data: text.as_bytes(),
                })
                .await?;
            }
            Action::Pack { pack, result } => {
                self.send(&SPlayResourcePack {
                    uuid: pack,
                    result: VarInt(result),
                })
                .await?;
            }
            Action::SwapHands => self.player_action(Status::SwapItem, [0; 3], false).await?,
            Action::Drop { all } => {
                self.view.expect_drop(all);
                let status = if all {
                    Status::DropItemStack
                } else {
                    Status::DropItem
                };
                self.player_action(status, [0; 3], false).await?;
            }
            Action::Click { slot, button, mode } => {
                let mode = SlotActionType::try_from(mode)
                    .map_err(|_| format!("There is no click mode {mode}"))?;
                let window = self.view.window.as_ref().map_or(0, |window| window.id);
                self.view.expect_empty_cursor();
                self.send(&SClickSlot {
                    sync_id: VarInt(window),
                    revision: VarInt(self.view.revision),
                    slot,
                    button,
                    mode,
                    length_of_array: VarInt(0),
                    array_of_changed_slots: Vec::new(),
                    carried_item: OptionalItemStackHash(None),
                })
                .await?;
            }
            Action::Rename { name } => {
                self.send(&SRenameItem { item_name: &name }).await?;
            }
            Action::Button { button } => {
                let window = self.view.window.as_ref().map_or(0, |window| window.id);
                self.send(&SContainerButtonClick {
                    window_id: VarInt(window),
                    button_id: VarInt(button),
                })
                .await?;
            }
            Action::SelectTrade { index } => {
                self.send(&SSelectTrade {
                    selected_slot: VarInt(index),
                })
                .await?;
            }
            Action::PlaceRecipe { recipe, all } => {
                let window = self.view.window.as_ref().map_or(0, |window| window.id);
                self.send(&SPlaceRecipe {
                    container_id: window as i8,
                    recipe_display_id: VarInt(recipe),
                    use_max_items: all,
                })
                .await?;
            }
            Action::Close => {
                let window = self.view.close_window().map_or(0, |window| window.id);
                self.send(&SCloseContainer {
                    window_id: VarInt(window),
                })
                .await?;
            }
            Action::Sign { at, lines } => {
                self.send(&SUpdateSign {
                    location: BlockPos::new(at[0], at[1], at[2]),
                    is_front_text: true,
                    line_1: &lines[0],
                    line_2: &lines[1],
                    line_3: &lines[2],
                    line_4: &lines[3],
                })
                .await?;
            }
            Action::Respawn => {
                let respawn = SClientCommand::new(VarInt(SClientCommand::PERFORM_RESPAWN));
                self.send(&respawn).await?;
            }
        }
        self.output.answer(request, Ok(answer));
        Ok(())
    }

    async fn walk_on(&mut self) -> Result<bool, String> {
        let Some((request, to, speed)) = self.walk else {
            return Ok(false);
        };
        let way = [to[0] - self.position.x, to[1] - self.position.z];
        let distance = way[0].hypot(way[1]);
        if distance <= speed {
            self.position.x = to[0];
            self.position.z = to[1];
            self.walk = None;
            self.send(&SPlayerInput { input: 0 }).await?;
            self.output.answer(request, Ok(json!({"arrived": true})));
        } else {
            self.position.x += way[0] / distance * speed;
            self.position.z += way[1] / distance * speed;
        }
        Ok(true)
    }

    /// The packets of vanilla `LocalPlayer.sendPosition` and `Minecraft.tick`.
    async fn client_tick(&mut self) -> Result<(), String> {
        self.ticks += 1;
        let fell = self.fall();
        let walked = self.walk_on().await?;
        if fell || walked || self.ticks - self.last_position_tick >= POSITION_REMINDER_INTERVAL {
            self.send_position(false).await?;
        }
        if self
            .later
            .iter()
            .any(|(_, _, later)| matches!(later, Later::FinishDigging(_)))
        {
            self.swing().await?;
        }
        while let Some(index) = self.later.iter().position(|(tick, ..)| *tick <= self.ticks) {
            let (_, request, later) = self.later.remove(index);
            match later {
                Later::FinishDigging(at) => {
                    self.player_action(Status::FinishedDigging, at, true)
                        .await?;
                    self.answer_when_confirmed(request, PATIENCE);
                }
                Later::Release => {
                    self.player_action(Status::ReleaseItemInUse, [0; 3], false)
                        .await?;
                    self.output.answer(request, Ok(Value::Null));
                }
            }
        }
        self.expire();
        self.send(&SClientTickEnd).await
    }

    fn expire(&mut self) {
        let now = Instant::now();
        for (_, waiting) in self
            .unconfirmed
            .extract_if(|_, waiting| waiting.until <= now)
            .chain(
                self.completions
                    .extract_if(|_, waiting| waiting.until <= now),
            )
        {
            let error = format!("No answer from the server for {} s", waiting.seconds);
            self.output.answer(waiting.request, Err(error));
        }
    }

    /// Falls to the next solid block below, so that nobody is kicked for flying.
    fn fall(&mut self) -> bool {
        if self.view.flying || self.view.health <= 0.0 {
            return false;
        }
        let (x, z) = (
            self.position.x.floor() as i32,
            self.position.z.floor() as i32,
        );
        let speed = (self.fall_speed + GRAVITY) * AIR_DRAG;
        let to = self.position.y - speed;
        // A tiny step up finds the block that the feet stand on.
        let mut y = (self.position.y - 1.0e-6).floor() as i32;
        while f64::from(y) >= to.floor() {
            let ground = self
                .view
                .block_state([x, y, z])
                .is_none_or(|state| state.to_state().is_solid());
            if ground {
                let landed = f64::from(y + 1);
                let moved = landed < self.position.y;
                self.position.y = landed.min(self.position.y);
                self.fall_speed = 0.0;
                return moved;
            }
            y -= 1;
        }
        self.position.y = to;
        self.fall_speed = speed;
        true
    }

    async fn send_position(&mut self, rotated: bool) -> Result<(), String> {
        self.last_position_tick = self.ticks;
        let position = self.position;
        let collision = if self.fall_speed == 0.0 {
            FLAG_ON_GROUND
        } else {
            0
        };
        if rotated {
            self.send(&SPlayerPositionRotation {
                position,
                yaw: self.yaw,
                pitch: self.pitch,
                collision,
            })
            .await
        } else {
            self.send(&SPlayerPosition {
                position,
                collision,
            })
            .await
        }
    }

    async fn handle(&mut self, packet: &RawPacket) -> Result<(), String> {
        let version = &CURRENT_MC_VERSION;
        let malformed = |err| format!("Malformed packet {}: {err}", packet.id);
        let mut payload = &packet.payload[..];
        match packet.id {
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
                self.send(&SChunkBatch {
                    chunks_per_tick: CHUNKS_PER_TICK,
                })
                .await?;
            }
            id if id == CPlayDisconnect::to_id(*version) => return Err(kick_reason(payload)),
            id if id == CPlayerPosition::to_id(*version) => self.teleported(payload).await?,
            id if id == CCommandSuggestions::to_id(*version) => {
                let id = payload.get_var_int().map_err(malformed)?.0;
                let _start = payload.get_var_int().map_err(malformed)?;
                let _length = payload.get_var_int().map_err(malformed)?;
                let mut texts = Vec::new();
                for _ in 0..payload.get_var_int().map_err(malformed)?.0 {
                    texts.push(payload.get_str().map_err(malformed)?);
                    if payload.get_bool().map_err(malformed)? {
                        read_text(&mut payload).map_err(malformed)?;
                    }
                }
                if let Some(waiting) = self.completions.remove(&id) {
                    self.output.answer(waiting.request, Ok(json!(texts)));
                }
            }
            id => {
                self.respawning |= id == CRespawn::to_id(*version);
                let output = &self.output;
                if let Some(name) = seen(id, payload) {
                    output.event(json!({"event": name}));
                }
                self.view.apply(packet, &mut |event| output.event(event));
                let acknowledged = self.view.acknowledged;
                for (_, waiting) in self
                    .unconfirmed
                    .extract_if(|sequence, _| *sequence <= acknowledged)
                {
                    self.output.answer(waiting.request, Ok(Value::Null));
                }
            }
        }
        Ok(())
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
        self.fall_speed = 0.0;
        let position = [self.position.x, self.position.y, self.position.z];
        self.output
            .event(json!({"event": "teleport", "position": position}));
        if let Some((request, ..)) = self.walk.take() {
            self.output.answer(request, Ok(json!({"arrived": false})));
        }
        if std::mem::take(&mut self.respawning) {
            self.send(&SPlayerLoaded).await?;
        }
        Ok(())
    }
}
