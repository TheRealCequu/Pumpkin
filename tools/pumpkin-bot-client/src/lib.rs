//! A headless Java client: login, configuration and joining the world of an offline-mode server.
#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod frames;
pub mod ground;
pub mod player;

use std::{net::SocketAddr, time::Duration};

use bytes::Bytes;
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ClientPacket, ConnectionState, PositionFlag, RawPacket, ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::{
            config::{CConfigDisconnect, CFinishConfig, CKnownPacks},
            login::{CLoginDisconnect, CLoginSuccess, CSetCompression},
            play::{CChunkBatchEnd, CKeepAlive, CLogin, CPlayDisconnect, CPlayerPosition},
        },
        packet_decoder::TCPNetworkDecoder,
        packet_encoder::TCPNetworkEncoder,
        server::{
            config::{SAcknowledgeFinishConfig, SClientInformationConfig, SKnownPacks},
            handshake::SHandShake,
            login::{SLoginAcknowledged, SLoginStart},
            play::{SChunkBatch, SConfirmTeleport, SKeepAlive, SPlayerLoaded, SPlayerPosition},
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, NetworkWriteExt},
};
use pumpkin_util::math::vector3::Vector3;
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader, BufWriter},
    net::TcpStream,
    time::timeout,
};
use uuid::Uuid;

pub const PACKET_TIMEOUT: Duration = Duration::from_secs(60);
/// Vanilla clients measure how fast they build chunks; this is about what a desktop asks for.
pub const CHUNKS_PER_TICK: f32 = 20.0;
/// Any level the server can inflate works; bots rarely send packets above the threshold.
const COMPRESSION_LEVEL: u32 = 1;

pub type ReadHalf = Box<dyn AsyncRead + Send + Sync + Unpin>;
pub type WriteHalf = Box<dyn AsyncWrite + Send + Sync + Unpin>;

pub struct HeadlessBot {
    pub name: String,
    pub reader: TCPNetworkDecoder<BufReader<ReadHalf>>,
    pub writer: TCPNetworkEncoder<BufWriter<WriteHalf>>,
    pub position: Vector3<f64>,
    pub yaw: f32,
    pub pitch: f32,
    pub entity_id: i32,
    /// Whether the server turned on compression.
    pub compressed: bool,
    /// The packets of the configuration state, among them the registries.
    pub config_packets: Vec<RawPacket>,
    /// The play packets that came before the first position.
    pub early_packets: Vec<RawPacket>,
}

impl HeadlessBot {
    pub async fn send_packet<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        send_framed_packet(&mut self.writer, packet).await
    }

    pub async fn next_packet(&mut self) -> Result<RawPacket, String> {
        match timeout(PACKET_TIMEOUT, self.reader.get_raw_packet()).await {
            Ok(Ok(packet)) => Ok(packet),
            Ok(Err(err)) => Err(format!("Bot '{}' packet decode error: {err}", self.name)),
            Err(_) => Err(format!(
                "Bot '{}' timed out waiting for packet from server",
                self.name
            )),
        }
    }

    pub async fn connect_and_join(
        addr: SocketAddr,
        name: &str,
        view_distance: i8,
    ) -> Result<Self, String> {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|err| format!("Bot '{name}' failed to connect to {addr}: {err}"))?;
        let _ = stream.set_nodelay(true);
        let (read_half, write_half) = stream.into_split();
        Self::join(
            Box::new(read_half),
            Box::new(write_half),
            addr.port(),
            name,
            view_distance,
        )
        .await
    }

    /// From the handshake to the acknowledged login.
    async fn log_in(&mut self, port: u16) -> Result<(), String> {
        self.send_packet(&SHandShake {
            protocol_version: VarInt(CURRENT_MC_VERSION.protocol_version()),
            server_address: "127.0.0.1".into(),
            server_port: port,
            next_state: ConnectionState::Login,
        })
        .await?;

        self.send_packet(&SLoginStart {
            name: self.name.as_str().into(),
            uuid: Uuid::new_v4(),
        })
        .await?;

        let set_compression_id = CSetCompression::to_id(CURRENT_MC_VERSION);
        let login_success_id = CLoginSuccess::to_id(CURRENT_MC_VERSION);
        let login_disconnect_id = CLoginDisconnect::to_id(CURRENT_MC_VERSION);
        let mut compression_threshold = None;
        loop {
            let pkt = self.next_packet().await?;
            if pkt.id == set_compression_id {
                let packet = CSetCompression::read(&mut &pkt.payload[..], &CURRENT_MC_VERSION)
                    .map_err(|err| format!("Failed to read CSetCompression: {err}"))?;
                compression_threshold = usize::try_from(packet.threshold.0).ok();
            } else if pkt.id == login_success_id {
                break;
            } else if pkt.id == login_disconnect_id {
                let packet = CLoginDisconnect::read(&mut &pkt.payload[..], &CURRENT_MC_VERSION)
                    .map_err(|err| format!("Failed to read CLoginDisconnect: {err}"))?;
                return Err(format!("Refused: {}", packet.json_reason));
            }
        }

        self.send_packet(&SLoginAcknowledged).await?;
        // Since 26.4 the threshold only applies once the login is acknowledged.
        if let Some(threshold) = compression_threshold {
            self.compressed = true;
            self.reader.set_compression(threshold);
            self.writer.set_compression((threshold, COMPRESSION_LEVEL));
        }
        Ok(())
    }

    pub async fn join(
        read_half: ReadHalf,
        write_half: WriteHalf,
        port: u16,
        name: &str,
        view_distance: i8,
    ) -> Result<Self, String> {
        let mut bot = Self {
            name: name.to_string(),
            reader: TCPNetworkDecoder::new(BufReader::new(read_half)),
            writer: TCPNetworkEncoder::new(BufWriter::new(write_half)),
            position: Vector3::new(0.0, 0.0, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            entity_id: 0,
            compressed: false,
            config_packets: Vec::new(),
            early_packets: Vec::new(),
        };

        bot.log_in(port).await?;

        // Configuration state
        bot.send_packet(&SClientInformationConfig {
            locale: "en_us",
            view_distance,
            chat_mode: VarInt(0),
            chat_colors: true,
            skin_parts: 0x7F,
            main_hand: VarInt(1),
            text_filtering: false,
            server_listing: true,
            particle_status: VarInt(0),
        })
        .await?;

        let known_packs_id = CKnownPacks::to_id(CURRENT_MC_VERSION);
        let finish_config_id = CFinishConfig::to_id(CURRENT_MC_VERSION);
        let config_disconnect_id = CConfigDisconnect::to_id(CURRENT_MC_VERSION);
        loop {
            let pkt = bot.next_packet().await?;
            if pkt.id == known_packs_id {
                bot.send_packet(&SKnownPacks {
                    known_packs: Vec::new(),
                })
                .await?;
            } else if pkt.id == finish_config_id {
                bot.send_packet(&SAcknowledgeFinishConfig).await?;
                break;
            } else if pkt.id == config_disconnect_id {
                return Err(kick_reason(&pkt.payload));
            }
            bot.config_packets.push(pkt);
        }

        // Play state: wait for CLogin and initial CPlayerPosition synchronize packet
        let play_login_id = CLogin::to_id(CURRENT_MC_VERSION);
        let player_pos_id = CPlayerPosition::to_id(CURRENT_MC_VERSION);
        let batch_end_id = CChunkBatchEnd::to_id(CURRENT_MC_VERSION);
        let keep_alive_id = CKeepAlive::to_id(CURRENT_MC_VERSION);
        let disconnect_id = CPlayDisconnect::to_id(CURRENT_MC_VERSION);
        let mut saw_play_login = false;
        let mut saw_initial_pos = false;

        while !(saw_play_login && saw_initial_pos) {
            let pkt = bot.next_packet().await?;
            if pkt.id == play_login_id {
                bot.entity_id = (&pkt.payload[..])
                    .get_i32_be()
                    .map_err(|err| format!("Failed to read CLogin: {err}"))?;
                saw_play_login = true;
            } else if pkt.id == player_pos_id {
                accept_teleport(
                    &mut bot.writer,
                    &pkt.payload,
                    &mut bot.position,
                    &mut bot.yaw,
                    &mut bot.pitch,
                )
                .await?;
                bot.send_packet(&SPlayerLoaded).await?;
                saw_initial_pos = true;
                continue;
            } else if pkt.id == batch_end_id {
                // The first batch can overtake the position, and the server sends no other
                // chunk before it is acknowledged.
                bot.send_packet(&SChunkBatch {
                    chunks_per_tick: CHUNKS_PER_TICK,
                })
                .await?;
            } else if pkt.id == keep_alive_id {
                let CKeepAlive { keep_alive_id } =
                    CKeepAlive::read(&mut &pkt.payload[..], &CURRENT_MC_VERSION)
                        .map_err(|err| format!("Failed to read CKeepAlive: {err}"))?;
                bot.send_packet(&SKeepAlive { keep_alive_id }).await?;
            } else if pkt.id == disconnect_id {
                return Err(kick_reason(&pkt.payload));
            }
            bot.early_packets.push(pkt);
        }

        Ok(bot)
    }

    pub async fn move_to(&mut self, position: Vector3<f64>, on_ground: bool) -> Result<(), String> {
        self.position = position;
        self.send_packet(&SPlayerPosition {
            position,
            collision: u8::from(on_ground),
        })
        .await
    }
}

/// The text of a disconnect packet of the configuration or play state.
#[must_use]
pub fn kick_reason(payload: &[u8]) -> String {
    (&mut &payload[..])
        .get_component(&CURRENT_MC_VERSION)
        .map_or_else(
            |err| format!("Kicked, unreadable reason: {err}"),
            |reason| format!("Kicked: {}", reason.get_text()),
        )
}

/// Applies a [`CPlayerPosition`] to the bot's pose and confirms it.
pub async fn accept_teleport<W: AsyncWrite + Unpin>(
    writer: &mut TCPNetworkEncoder<BufWriter<W>>,
    payload: &[u8],
    position: &mut Vector3<f64>,
    yaw: &mut f32,
    pitch: &mut f32,
) -> Result<(), String> {
    let packet = CPlayerPosition::read(&mut &payload[..], &CURRENT_MC_VERSION)
        .map_err(|err| format!("Failed to read CPlayerPosition: {err}"))?;
    let previous = (*position, *yaw, *pitch);
    *position = packet.position;
    *yaw = packet.yaw;
    *pitch = packet.pitch;
    for flag in &packet.relatives {
        match flag {
            PositionFlag::X => position.x += previous.0.x,
            PositionFlag::Y => position.y += previous.0.y,
            PositionFlag::Z => position.z += previous.0.z,
            PositionFlag::YRot => *yaw += previous.1,
            PositionFlag::XRot => *pitch += previous.2,
            PositionFlag::DeltaX
            | PositionFlag::DeltaY
            | PositionFlag::DeltaZ
            | PositionFlag::RotateDelta => {}
        }
    }
    send_framed_packet(
        writer,
        &SConfirmTeleport {
            teleport_id: packet.teleport_id,
            position: *position,
            yaw: *yaw,
            pitch: *pitch,
        },
    )
    .await
}

pub async fn send_framed_packet<P: ClientPacket + MultiVersionJavaPacket, W: AsyncWrite + Unpin>(
    writer: &mut TCPNetworkEncoder<BufWriter<W>>,
    packet: &P,
) -> Result<(), String> {
    buffer_packet(writer, packet).await?;
    flush(writer).await
}

/// Like [`send_framed_packet`], but the packet waits for [`flush`].
pub async fn buffer_packet<P: ClientPacket + MultiVersionJavaPacket, W: AsyncWrite + Unpin>(
    writer: &mut TCPNetworkEncoder<BufWriter<W>>,
    packet: &P,
) -> Result<(), String> {
    let packet_id = P::to_id(CURRENT_MC_VERSION);
    let mut buf = Vec::new();
    buf.write_var_int(&VarInt(packet_id))
        .map_err(|err| format!("Failed to write packet id {packet_id}: {err:?}"))?;
    packet
        .write_packet_data(&mut buf, &CURRENT_MC_VERSION)
        .map_err(|err| format!("Failed to serialize packet {packet_id}: {err:?}"))?;
    writer
        .write_packet(Bytes::from(buf))
        .await
        .map_err(|err| format!("Failed to write packet to socket: {err}"))
}

pub async fn flush<W: AsyncWrite + Unpin>(
    writer: &mut TCPNetworkEncoder<BufWriter<W>>,
) -> Result<(), String> {
    writer
        .flush()
        .await
        .map_err(|err| format!("Failed to flush socket: {err}"))
}
