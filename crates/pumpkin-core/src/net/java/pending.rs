use std::{
    net::SocketAddr,
    num::NonZero,
    sync::{
        Arc, Weak,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use crossbeam::atomic::AtomicCell;
use pumpkin_config::networking::compression::CompressionInfo;
use pumpkin_data::{packet::CURRENT_MC_VERSION, translation};
use pumpkin_java_versions::{Change, Phase, ToClient};
use pumpkin_protocol::{
    ClientPacket, ConnectionState, PacketDecodeError, RawPacket, ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::config::{CConfigDisconnect, CConfigKeepAlive},
        client::login::CLoginDisconnect,
        client::play::CPlayDisconnect,
        packet_decoder::TCPNetworkDecoder,
        packet_encoder::TCPNetworkEncoder,
        server::config::{
            SAcceptCodeOfConduct, SAcknowledgeFinishConfig, SClientInformationConfig,
            SConfigCookieResponse, SConfigPong, SConfigResourcePack, SKeepAlive, SKnownPacks,
            SPluginMessage,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, NetworkWriteExt, ReadingError},
};
use pumpkin_util::{Hand, text::TextComponent, version::JavaMinecraftVersion};
use tokio::{
    io::{BufReader, BufWriter},
    net::TcpStream,
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};

use crate::{
    entity::player::ChatMode,
    net::{
        DisconnectReason, EncryptionError, GameProfile, PacketHandlerResult, PacketRateLimiter,
        PendingSlot, PlayerConfig, canonical_address, is_kept_out,
    },
    plugin::server::packet::{JavaConnectionPacketReceivedEvent, JavaConnectionPacketSentEvent},
    server::{
        Server,
        session_key_exchange::{SessionKeyExchange, StreamKeys},
    },
};

use super::{JavaClient, JavaReadHalf, JavaWriteHalf};

const BRAND_CHANNEL_PREFIX: &str = "minecraft:brand";

/// How long a connection may stay silent before login finishes.
///
/// Once a player is in game, [`JavaClient::progress_player_packets`] keeps the
/// connection honest with keep-alives. Nothing plays that role beforehand, and
/// accepted sockets have no TCP keep-alive either, so a peer that stops talking
/// without closing would otherwise hold its descriptor for the lifetime of the
/// server. The timer covers silence: it is reset on every packet.
const HANDSHAKE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long everything up to the configuration may take, like the login timeout of vanilla.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

/// How long everything before play may take.
const CONFIGURATION_TIMEOUT: Duration = Duration::from_mins(2);

/// Replaces [`CONFIGURATION_TIMEOUT`] if the player has to decide about a resource pack and load it.
const RESOURCE_PACK_TIMEOUT: Duration = Duration::from_mins(10);

/// Vanilla `ServerCommonPacketListenerImpl.LATENCY_CHECK_INTERVAL`. A client that says nothing
/// from one of them to the next is gone.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// How long a client may take to receive one packet.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// How often one run says that a proxy needs a setting.
const MAX_PROXY_HINTS: u8 = 3;

/// No client needs larger packets before play. Until then nobody knows who sends them.
const MAX_PENDING_PACKET_SIZE: u64 = 1 << 17;

pub struct PendingConnection {
    pub id: u64,
    pub address: SocketAddr,
    pub server_address: String,
    pub server_port: u16,
    /// As the client sent it, even if we don't know this version.
    pub client_protocol: i32,
    pub version: AtomicCell<JavaMinecraftVersion>,
    /// For a client with another version that no plugin translates for.
    pub translator: Option<ToClient>,
    pub connection_state: AtomicCell<ConnectionState>,
    pub close_token: CancellationToken,
    pub network_writer: TCPNetworkEncoder<BufWriter<JavaWriteHalf>>,
    pub network_reader: TCPNetworkDecoder<BufReader<JavaReadHalf>>,
    pub gameprofile: Option<GameProfile>,
    pub config: Option<PlayerConfig>,
    pub brand: Option<String>,
    pub packet_limiter: PacketRateLimiter,
    pub verify_token: Option<[u8; 4]>,
    pub session_key_exchange: Option<SessionKeyExchange>,
    pub vine_challenge: Option<[u8; 16]>,
    pub velocity_message_id: Option<i32>,
    /// Whether a login was started. Used to reject a second `SLoginStart`, which
    /// would otherwise replace an already authenticated profile.
    pub login_started: bool,
    /// Whether `CLoginSuccess` has been sent, mirroring vanilla's
    /// `State::PROTOCOL_SWITCHING`. Login acknowledgement is only valid after it.
    pub login_success_sent: bool,
    /// The verified stream keys, switched on once the client answers `CApplyOptions`.
    pub pending_stream_keys: Option<StreamKeys>,
    /// Compression announced to the client, switched on at login acknowledgement.
    pub requested_compression: Option<CompressionInfo>,
    /// Whether the known packs exchange was started. It runs once, like a vanilla config task.
    pub known_packs_started: bool,
    /// Whether `CKnownPacks` was sent and its answer is still awaited.
    pub awaiting_known_packs: bool,
    /// Whether `CFinishConfig` was sent. `SAcknowledgeFinishConfig` is only valid after it.
    pub finish_config_sent: bool,
    /// Whether the client was asked to load a resource pack.
    pub resource_pack_sent: bool,
    /// For the connection packet events.
    server: Weak<Server>,
    since: Instant,
    /// Held until play begins.
    pub slot: Option<PendingSlot>,
}

impl PendingConnection {
    #[must_use]
    pub fn new(
        tcp_stream: TcpStream,
        address: SocketAddr,
        id: u64,
        packet_limiter: PacketRateLimiter,
        server: Weak<Server>,
    ) -> Self {
        let (read, write) = tcp_stream.into_split();
        Self::from_transport(
            Box::new(read),
            Box::new(write),
            address,
            id,
            packet_limiter,
            server,
        )
    }

    /// A connection over any byte stream, such as the in-memory pipe of an integrated server.
    #[must_use]
    pub fn from_transport(
        read: JavaReadHalf,
        write: JavaWriteHalf,
        address: SocketAddr,
        id: u64,
        packet_limiter: PacketRateLimiter,
        server: Weak<Server>,
    ) -> Self {
        let mut network_reader = TCPNetworkDecoder::new(BufReader::new(read));
        network_reader.set_max_packet_size(MAX_PENDING_PACKET_SIZE);
        Self {
            id,
            address: canonical_address(address),
            server_address: String::new(),
            server_port: 0,
            client_protocol: 0,
            version: AtomicCell::new(CURRENT_MC_VERSION),
            translator: None,
            connection_state: AtomicCell::new(ConnectionState::HandShake),
            close_token: CancellationToken::new(),
            network_writer: TCPNetworkEncoder::new(BufWriter::new(write)),
            network_reader,
            gameprofile: None,
            config: None,
            brand: None,
            packet_limiter,
            login_started: false,
            login_success_sent: false,
            known_packs_started: false,
            awaiting_known_packs: false,
            finish_config_sent: false,
            resource_pack_sent: false,
            pending_stream_keys: None,
            requested_compression: None,
            verify_token: None,
            session_key_exchange: None,
            vine_challenge: None,
            velocity_message_id: None,
            server,
            since: Instant::now(),
            slot: None,
        }
    }

    /// When the client must have got further.
    fn deadline(&self) -> Instant {
        if self.connection_state.load() == ConnectionState::Config {
            // Silence is normal here: the player may be looking at the question for a resource pack.
            let timeout = if self.resource_pack_sent {
                RESOURCE_PACK_TIMEOUT
            } else {
                CONFIGURATION_TIMEOUT
            };
            return self.since + timeout;
        }
        (self.since + LOGIN_TIMEOUT).min(Instant::now() + HANDSHAKE_IDLE_TIMEOUT)
    }

    pub fn close(&self) {
        self.close_token.cancel();
    }

    pub fn is_closed(&self) -> bool {
        self.close_token.is_cancelled()
    }

    pub async fn await_close_interrupt(&self) {
        self.close_token.cancelled().await;
    }

    pub async fn set_encryption(&mut self, keys: &StreamKeys) -> Result<(), EncryptionError> {
        // Drain all unencrypted outgoing bytes before switching the wire cipher.
        // A failed flush is fatal; the client must not see mixed wire modes.
        self.network_writer
            .flush()
            .await
            .map_err(|err| EncryptionError::UnencryptedFlushFailed(err.to_string()))?;
        self.network_writer
            .set_encryption(&keys.outbound_key, &keys.outbound_iv)
            .map_err(|_| EncryptionError::AlreadyEncrypted)?;
        self.network_reader
            .set_encryption(&keys.inbound_key, &keys.inbound_iv)
            .map_err(|_| EncryptionError::AlreadyEncrypted)?;
        Ok(())
    }

    pub fn set_compression(&mut self, compression: &CompressionInfo) {
        if compression.level > 9 {
            error!("Invalid compression level! Clients will not be able to read this!");
        }

        self.network_reader
            .set_compression(compression.threshold as usize);

        self.network_writer
            .set_compression((compression.threshold as usize, compression.level));
    }

    pub async fn get_packet(&mut self) -> Option<RawPacket> {
        let close_token = self.close_token.clone();
        let deadline = self.deadline();
        // After the end of the configuration, the client reads the next packet as one of play.
        let asks = self.connection_state.load() == ConnectionState::Config
            && !self.finish_config_sent
            && (self.version.load() == CURRENT_MC_VERSION || self.translator.is_some());
        let mut asked = false;
        let mut keep_alive =
            tokio::time::interval_at(Instant::now() + KEEP_ALIVE_INTERVAL, KEEP_ALIVE_INTERVAL);
        let packet_result = {
            // One future for all rounds: a packet that was read in part would be lost with it.
            let mut read = std::pin::pin!(self.network_reader.get_raw_packet());
            loop {
                tokio::select! {
                    () = close_token.cancelled() => {
                        debug!("Canceling pending connection packet processing");
                        return None;
                    },
                    // The shutdown waits for every connection.
                    () = crate::STOP_INTERRUPT.cancelled() => return None,
                    () = tokio::time::sleep_until(deadline) => {
                        debug!("Client {} took too long before play, dropping it", self.id);
                        return None;
                    },
                    res = &mut read => break res,
                    _ = keep_alive.tick(), if asks => {
                        if asked {
                            debug!("Client {} went silent before play, dropping it", self.id);
                            return None;
                        }
                        asked = true;
                        let packet = CConfigKeepAlive {
                            keep_alive_id: self.since.elapsed().as_millis() as i64,
                        };
                        let mut payload = Vec::new();
                        if JavaClient::write_packet_for_version(&packet, CURRENT_MC_VERSION, &mut payload)
                            .is_err()
                        {
                            return None;
                        }
                        let send = async {
                            self.network_writer.write_packet(payload.into()).await?;
                            self.network_writer.flush().await
                        };
                        if !matches!(tokio::time::timeout(SEND_TIMEOUT, send).await, Ok(Ok(()))) {
                            debug!("Client {} takes no packets, dropping it", self.id);
                            return None;
                        }
                    },
                }
            }
        };

        match packet_result {
            Ok(packet) => Some(packet),
            Err(err) => {
                if !matches!(err, PacketDecodeError::ConnectionClosed) {
                    debug!("Failed to decode packet from client {}: {}", self.id, err);
                    let text = format!("Error while reading incoming packet {err}");
                    self.kick(TextComponent::text(text)).await;
                }
                None
            }
        }
    }

    /// Server for the connection packet events, for older clients that a plugin translates, after the handshake.
    fn translating_server(&self) -> Option<Arc<Server>> {
        if self.version.load() == CURRENT_MC_VERSION
            || self.translator.is_some()
            || self.connection_state.load() == ConnectionState::HandShake
        {
            return None;
        }
        self.server.upgrade()
    }

    /// Clients before 26.4 log in with RSA and a verify token instead of the key exchange.
    pub(super) fn uses_rsa_login(&self) -> bool {
        self.version.load() < JavaMinecraftVersion::V_26_4
    }

    /// The layout of the encryption request and response. The current packets have no field for
    /// the RSA verify token, so an RSA login uses 26.3's.
    pub(super) fn encryption_layout(&self) -> JavaMinecraftVersion {
        if self.uses_rsa_login() {
            JavaMinecraftVersion::V_26_3
        } else {
            CURRENT_MC_VERSION
        }
    }

    /// Encoded as `CURRENT_MC_VERSION`. `JavaConnectionPacketSentEvent` can rewrite it.
    pub async fn send_packet_now<P: ClientPacket>(&mut self, packet: &P) {
        self.send_packet_now_as(packet, CURRENT_MC_VERSION).await;
    }

    /// [`Self::send_packet_now`] with the packet encoded as `layout`.
    pub(super) async fn send_packet_now_as<P: ClientPacket>(
        &mut self,
        packet: &P,
        layout: JavaMinecraftVersion,
    ) {
        let mut packet_buf = Vec::new();
        if let Err(err) = JavaClient::write_packet_for_version(packet, layout, &mut packet_buf) {
            error!("Failed to write packet: {err:?}");
            return;
        }
        let (payload, extras) = self.translate_outgoing(Bytes::from(packet_buf)).await;
        let send = async {
            for payload in payload.into_iter().chain(extras) {
                self.network_writer.write_packet(payload).await?;
            }
            self.network_writer.flush().await
        };
        match tokio::time::timeout(SEND_TIMEOUT, send).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                warn!("Failed to send packet to client {}: {}", self.id, err);
                self.close();
            }
            Err(_) => {
                debug!("Client {} does not read its packets, dropping it", self.id);
                self.close();
            }
        }
    }

    fn frame_raw_packet(packet_id: i32, payload: &[u8]) -> Option<Bytes> {
        let mut framed = Vec::with_capacity(5 + payload.len());
        framed.write_var_int(&VarInt(packet_id)).ok()?;
        framed.extend_from_slice(payload);
        Some(framed.into())
    }

    /// The packet for an older client, from our translator or from the plugins with
    /// `JavaConnectionPacketSentEvent`. `(None, extras)` when it is dropped.
    async fn translate_outgoing(&mut self, packet_data: Bytes) -> (Option<Bytes>, Vec<Bytes>) {
        if let Some(translator) = &mut self.translator {
            let phase = match self.connection_state.load() {
                ConnectionState::HandShake | ConnectionState::Status => {
                    return (Some(packet_data), Vec::new());
                }
                ConnectionState::Login | ConnectionState::Transfer => Phase::Login,
                ConnectionState::Config => Phase::Configuration,
                ConnectionState::Play => Phase::Play,
            };
            let packet = match translator.change(phase, &packet_data) {
                Ok(Change::Same) => Some(packet_data),
                Ok(Change::To(packet)) => Some(packet),
                Ok(Change::Drop) => None,
                Err(error) => {
                    warn!(
                        "Failed to translate a packet for client {}: {error}",
                        self.id
                    );
                    None
                }
            };
            return (packet, Vec::new());
        }
        let Some(server) = self.translating_server() else {
            return (Some(packet_data), Vec::new());
        };
        if !server
            .plugin_manager
            .has_handlers::<JavaConnectionPacketSentEvent>()
        {
            return (Some(packet_data), Vec::new());
        }

        let mut reader = &packet_data[..];
        let Ok(packet_id) = reader.get_var_int() else {
            return (Some(packet_data), Vec::new());
        };
        let payload = packet_data.slice(packet_data.len() - reader.len()..);
        let mut event = JavaConnectionPacketSentEvent::new(
            self.id,
            self.version.load(),
            self.connection_state.load(),
            packet_id.0,
            payload,
        );
        event = server.plugin_manager.fire(&server, event).await;
        let extras = event
            .extra_packets
            .iter()
            .filter_map(|(id, payload)| Self::frame_raw_packet(*id, payload))
            .collect();
        if event.cancelled {
            return (None, extras);
        }

        (
            Self::frame_raw_packet(event.packet_id, &event.payload),
            extras,
        )
    }

    /// `JavaConnectionPacketReceivedEvent` with the client's packet; handlers rewrite it to 26.3.
    /// `None` when cancelled.
    async fn translate_incoming(&self, packet: &RawPacket) -> Option<RawPacket> {
        let unchanged = || RawPacket {
            id: packet.id,
            payload: packet.payload.clone(),
        };
        let Some(server) = self.translating_server() else {
            return Some(unchanged());
        };
        if !server
            .plugin_manager
            .has_handlers::<JavaConnectionPacketReceivedEvent>()
        {
            return Some(unchanged());
        }

        let mut event = JavaConnectionPacketReceivedEvent::new(
            self.id,
            self.version.load(),
            self.connection_state.load(),
            packet.id,
            packet.payload.clone(),
        );
        event = server.plugin_manager.fire(&server, event).await;
        (!event.cancelled).then(|| RawPacket {
            id: event.packet_id,
            payload: event.payload,
        })
    }

    pub async fn kick(&mut self, reason: TextComponent) {
        let reason = reason.flame_if_plain();
        match self.connection_state.load() {
            ConnectionState::Login => {
                self.send_packet_now(&CLoginDisconnect::new(
                    serde_json::to_string(&reason.0).unwrap_or_else(|_| String::new()),
                ))
                .await;
            }
            ConnectionState::Config => {
                self.send_packet_now(&CConfigDisconnect::new(&reason.get_text()))
                    .await;
            }
            ConnectionState::Play => {
                self.send_packet_now(&CPlayDisconnect::new(&reason)).await;
            }
            _ => {}
        }
        debug!("Closing connection for {}", self.id);
        self.close();
    }

    async fn read_haproxy_header(&mut self) -> bool {
        let Some(reader) = self.network_reader.reader_mut() else {
            return false;
        };
        let close_token = self.close_token.clone();
        let result = tokio::select! {
            () = close_token.cancelled() => {
                debug!("Canceling pending connection HAProxy header read");
                return false;
            },
            () = crate::STOP_INTERRUPT.cancelled() => return false,
            () = tokio::time::sleep(HANDSHAKE_IDLE_TIMEOUT) => {
                debug!(
                    "Client {} sent no HAProxy header for {}s, dropping it",
                    self.id,
                    HANDSHAKE_IDLE_TIMEOUT.as_secs()
                );
                return false;
            },
            res = crate::net::proxy::haproxy::read_header(reader) => res,
        };

        match result {
            Ok(Some(address)) => {
                debug!("Updated address from HAProxy header for client {}", self.id);
                self.address = canonical_address(address);
                true
            }
            Ok(None) => true,
            Err(err) => {
                debug!(
                    "Failed to read HAProxy header from client {}: {}",
                    self.id, err
                );
                false
            }
        }
    }

    pub async fn handle_login_sequence(&mut self, server: &Arc<Server>) -> PacketHandlerResult {
        if server.advanced_config.networking.proxy.enabled
            && server.advanced_config.networking.proxy.haproxy.enabled
            && !self.read_haproxy_header().await
        {
            return PacketHandlerResult::Stop;
        }

        while let Some(packet) = self.get_packet().await {
            if !self.packet_limiter.wait_for_packet().await {
                warn!(
                    "Pending client {} exceeded packet rate limit (rate: {}/s)",
                    self.id,
                    self.packet_limiter.max_rate()
                );
                self.kick(TextComponent::text(
                    server
                        .advanced_config
                        .networking
                        .java
                        .packet_limiter
                        .kick_message
                        .clone(),
                ))
                .await;
                return PacketHandlerResult::Stop;
            }

            match self.handle_packet(server, &packet).await {
                Ok(result) => {
                    if let Some(result) = result {
                        return result;
                    }
                }
                Err(error) => {
                    let text = format!("Error while reading incoming packet {error}");
                    debug!(
                        "Failed to read incoming packet with id {}: {}",
                        packet.id, error
                    );
                    self.kick(TextComponent::text(text)).await;
                }
            }
        }
        // Both are taken by the answer. A client can also give up here, so it is said only a few times.
        if self.session_key_exchange.is_some() || self.verify_token.is_some() {
            static HINTS: AtomicU8 = AtomicU8::new(0);
            if HINTS.fetch_add(1, Ordering::Relaxed) < MAX_PROXY_HINTS {
                warn!(
                    "A client left when it was asked for encryption. If it was your proxy, turn on networking.proxy, see \"Behind a proxy\" in the README"
                );
            }
        }
        PacketHandlerResult::Stop
    }

    pub async fn handle_packet(
        &mut self,
        server: &Arc<Server>,
        packet: &RawPacket,
    ) -> Result<Option<PacketHandlerResult>, ReadingError> {
        let Some(packet) = self.translate_incoming(packet).await else {
            return Ok(None);
        };
        let packet = &packet;
        match self.connection_state.load() {
            ConnectionState::HandShake => self.handle_handshake_packet(server, packet).await,
            ConnectionState::Status => self.handle_status_packet(server, packet).await,
            ConnectionState::Login | ConnectionState::Transfer => {
                self.handle_login_packet(server, packet).await
            }
            ConnectionState::Config => self.handle_config_packet(server, packet).await,
            ConnectionState::Play => Ok(None),
        }
    }

    async fn handle_handshake_packet(
        &mut self,
        server: &Arc<Server>,
        packet: &RawPacket,
    ) -> Result<Option<PacketHandlerResult>, ReadingError> {
        debug!("Handling handshake group");
        let mut payload = &packet.payload[..];
        match packet.id {
            0 => {
                self.handle_handshake(
                    server,
                    pumpkin_protocol::java::server::handshake::SHandShake::read(
                        &mut payload,
                        &CURRENT_MC_VERSION,
                    )?,
                )
                .await;
                Ok(None)
            }
            _ => Err(ReadingError::Message(format!(
                "Failed to handle packet id {} in Handshake State",
                packet.id
            ))),
        }
    }

    async fn handle_status_packet(
        &mut self,
        server: &Arc<Server>,
        packet: &RawPacket,
    ) -> Result<Option<PacketHandlerResult>, ReadingError> {
        debug!("Handling status group");
        let mut payload = &packet.payload[..];
        let version = CURRENT_MC_VERSION;

        match packet.id {
            id if id == pumpkin_protocol::java::server::status::SStatusRequest::to_id(version) => {
                self.handle_status_request(server).await;
                Ok(None)
            }
            id if id
                == pumpkin_protocol::java::server::status::SStatusPingRequest::to_id(version) =>
            {
                self.handle_ping_request(
                    pumpkin_protocol::java::server::status::SStatusPingRequest::read(
                        &mut payload,
                        &version,
                    )?,
                )
                .await;
                Ok(None)
            }
            _ => Err(ReadingError::Message(format!(
                "Failed to handle java client packet id {} in Status State",
                packet.id
            ))),
        }
    }

    async fn handle_login_packet(
        &mut self,
        server: &Arc<Server>,
        packet: &RawPacket,
    ) -> Result<Option<PacketHandlerResult>, ReadingError> {
        debug!("Handling login group");
        let mut payload = &packet.payload[..];
        let version = CURRENT_MC_VERSION;

        match packet.id {
            id if id == pumpkin_protocol::java::server::login::SLoginStart::to_id(version) => {
                Ok(self
                    .handle_login_start(
                        server,
                        pumpkin_protocol::java::server::login::SLoginStart::read(
                            &mut payload,
                            &version,
                        )?,
                    )
                    .await)
            }
            id if id
                == pumpkin_protocol::java::server::login::SEncryptionResponse::to_id(version) =>
            {
                Ok(self
                    .handle_encryption_response(
                        server,
                        pumpkin_protocol::java::server::login::SEncryptionResponse::read(
                            &mut payload,
                            &self.encryption_layout(),
                        )?,
                    )
                    .await)
            }
            id if id
                == pumpkin_protocol::java::server::login::SLoginPluginResponse::to_id(version) =>
            {
                Ok(self
                    .handle_plugin_response(
                        server,
                        pumpkin_protocol::java::server::login::SLoginPluginResponse::read(
                            &mut payload,
                            &version,
                        )?,
                    )
                    .await)
            }
            id if id
                == pumpkin_protocol::java::server::login::SLoginCookieResponse::to_id(version) =>
            {
                self.handle_login_cookie_response(
                    &pumpkin_protocol::java::server::login::SLoginCookieResponse::read(
                        &mut payload,
                        &version,
                    )?,
                );
                Ok(None)
            }
            id if id == pumpkin_protocol::java::server::login::SOptionsApplied::to_id(version) => {
                Ok(self.handle_options_applied(server).await)
            }
            id if id
                == pumpkin_protocol::java::server::login::SLoginAcknowledged::to_id(version) =>
            {
                Ok(self.handle_login_acknowledged(server).await)
            }
            _ => Err(ReadingError::Message(format!(
                "Failed to handle packet id {} in Login State",
                packet.id
            ))),
        }
    }

    /// Kicks a still-registered session with this UUID and waits until it has been removed and
    /// saved, so the new session cannot load stale player data or run next to a ghost. Runs last,
    /// because the data is loaded right after it.
    ///
    /// Returns `false` when the old session is still there after the timeout (for example when a
    /// plugin cancelled the kick); the caller must then reject the new login.
    async fn evict_previous_session(server: &Server, profile: &GameProfile) -> bool {
        let Some(old_player) = server.session(profile.id) else {
            return true;
        };
        if !old_player.client.closed() {
            warn!(
                "Disconnecting stale session for {} ({}) on new login",
                profile.name, profile.id
            );
            old_player.kick(
                DisconnectReason::Kicked,
                &TextComponent::translate_cross(
                    translation::java::MULTIPLAYER_DISCONNECT_DUPLICATE_LOGIN,
                    translation::bedrock::DISCONNECTIONSCREEN_LOGGEDINOTHERLOCATION,
                    [],
                ),
            );
        }
        server.wait_for_session_end(profile.id).await
    }

    /// The end of every login, right before the data of the player is loaded.
    pub(super) async fn enter_play(
        &mut self,
        server: &Arc<Server>,
        profile: GameProfile,
    ) -> PacketHandlerResult {
        self.connection_state.store(ConnectionState::Play);
        // Whether there is room is decided when the player is added.
        if let Some(reason) = is_kept_out(&profile, &self.address, server) {
            self.kick(reason).await;
            return PacketHandlerResult::Stop;
        }
        if !Self::evict_previous_session(server, &profile).await {
            self.kick(TextComponent::text(
                "Your previous session is still closing, please try again",
            ))
            .await;
            return PacketHandlerResult::Stop;
        }
        PacketHandlerResult::ReadyToPlay(profile, self.config.clone().unwrap_or_default())
    }

    async fn handle_config_packet(
        &mut self,
        server: &Arc<Server>,
        packet: &RawPacket,
    ) -> Result<Option<PacketHandlerResult>, ReadingError> {
        debug!("Handling config group");
        let mut payload = &packet.payload[..];
        let version = CURRENT_MC_VERSION;

        match packet.id {
            id if id == SClientInformationConfig::to_id(version) => {
                self.handle_client_information_config(SClientInformationConfig::read(
                    &mut payload,
                    &version,
                )?)
                .await;
                Ok(None)
            }
            id if id == SPluginMessage::to_id(version) => {
                self.handle_plugin_message(SPluginMessage::read(&mut payload, &version)?)
                    .await;
                Ok(None)
            }
            id if id == SAcknowledgeFinishConfig::to_id(version) => {
                if !self.finish_config_sent {
                    return Err(ReadingError::Message(
                        "Unexpected finish configuration acknowledgement".into(),
                    ));
                }
                let Some(profile) = self.gameprofile.clone() else {
                    return Ok(Some(PacketHandlerResult::Stop));
                };
                Ok(Some(self.enter_play(server, profile).await))
            }
            id if id == SKnownPacks::to_id(version) => {
                if !std::mem::take(&mut self.awaiting_known_packs) {
                    return Err(ReadingError::Message(
                        "Unexpected known packs response".into(),
                    ));
                }
                self.handle_known_packs(server).await;
                Ok(None)
            }
            id if id == SKeepAlive::to_id(version) => {
                let _keep_alive = SKeepAlive::read(&mut payload, &version)?;
                Ok(None)
            }
            id if id == SConfigResourcePack::to_id(version) => {
                self.handle_resource_pack_response(
                    server,
                    SConfigResourcePack::read(&mut payload, &version)?,
                )
                .await;
                Ok(None)
            }
            id if id == SConfigCookieResponse::to_id(version) => {
                self.handle_config_cookie_response(&SConfigCookieResponse::read(
                    &mut payload,
                    &version,
                )?);
                Ok(None)
            }
            id if id == SConfigPong::to_id(version) => {
                let _pong = SConfigPong::read(&mut payload, &version)?;
                Ok(None)
            }
            id if id == SAcceptCodeOfConduct::to_id(version) => {
                let _accept = SAcceptCodeOfConduct::read(&mut payload, &version)?;
                Ok(None)
            }
            _ => Err(ReadingError::Message(format!(
                "Failed to handle packet id {} in Config State",
                packet.id
            ))),
        }
    }

    pub async fn handle_client_information_config(
        &mut self,
        client_information: SClientInformationConfig<'_>,
    ) {
        debug!("Handling client settings");
        if let (Ok(main_hand), Ok(chat_mode)) = (
            Hand::try_from(client_information.main_hand.0),
            ChatMode::try_from(client_information.chat_mode.0),
        ) {
            self.config = Some(PlayerConfig {
                locale: client_information.locale.to_string(),
                view_distance: NonZero::new(client_information.view_distance as u8)
                    .unwrap_or(NonZero::<u8>::MIN),
                chat_mode,
                chat_colors: client_information.chat_colors,
                skin_parts: client_information.skin_parts,
                main_hand,
                text_filtering: client_information.text_filtering,
                server_listing: client_information.server_listing,
            });
        } else {
            self.kick(TextComponent::text("Invalid hand or chat type"))
                .await;
        }
    }

    pub async fn handle_plugin_message(&mut self, plugin_message: SPluginMessage<'_>) {
        debug!("Handling plugin message");
        if plugin_message.channel.starts_with(BRAND_CHANNEL_PREFIX) {
            debug!("Got a client brand");
            let mut brand_slice = plugin_message.data;
            match brand_slice.get_str_bounded_borrowed(256) {
                Ok(brand) => self.brand = Some(brand.to_string()),
                Err(e) => self.kick(TextComponent::text(e.to_string())).await,
            }
        }
    }

    pub async fn handle_resource_pack_response(
        &mut self,
        server: &Arc<Server>,
        packet: SConfigResourcePack,
    ) {
        use pumpkin_protocol::java::server::config::ResourcePackResponseResult;

        let resource_config = &server.advanced_config.resource_pack.java;
        // The owner may have turned it off since the server asked, and then nobody is forced.
        let force = resource_config.enabled && resource_config.force;
        let failure = match packet.response_result() {
            // The client still loads it and answers again.
            ResourcePackResponseResult::Accepted | ResourcePackResponseResult::Downloaded => return,
            ResourcePackResponseResult::DownloadSuccess
            | ResourcePackResponseResult::Discarded
            | ResourcePackResponseResult::Unknown(_) => None,
            ResourcePackResponseResult::Declined => Some("Required resource pack was declined"),
            ResourcePackResponseResult::DownloadFail => Some("Failed to download resource pack"),
            ResourcePackResponseResult::InvalidUrl => Some("Invalid resource pack URL"),
            ResourcePackResponseResult::ReloadFailed => Some("Failed to reload resource pack"),
        };
        if let Some(reason) = failure
            && force
        {
            self.kick(TextComponent::text(reason)).await;
        } else {
            self.start_known_packs(server).await;
        }
    }

    pub fn handle_config_cookie_response(&self, packet: &SConfigCookieResponse<'_>) {
        debug!(
            "Received cookie_response[config]: key: \"{}\", payload_length: \"{:?}\"",
            packet.key,
            packet.payload.as_ref().map(|p| p.len())
        );
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncWriteExt, DuplexStream, duplex};

    use super::*;

    fn connection(buffer: usize) -> (PendingConnection, DuplexStream) {
        let (client, server) = duplex(buffer);
        let (read, write) = tokio::io::split(server);
        let connection = PendingConnection::from_transport(
            Box::new(read),
            Box::new(write),
            SocketAddr::from(([127, 0, 0, 1], 1)),
            1,
            PacketRateLimiter::new(false, 0.0, 0.0),
            Weak::new(),
        );
        (connection, client)
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_that_goes_on_forever_is_cut_off() {
        let (mut connection, mut client) = connection(64);
        let trickle = tokio::spawn(async move {
            while client.write_all(&[1, 0]).await.is_ok() {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
        let read_all = async { while connection.get_packet().await.is_some() {} };
        let cut_off = tokio::time::timeout(2 * LOGIN_TIMEOUT, read_all).await;
        trickle.abort();
        assert!(cut_off.is_ok());
    }

    /// Reads what a client in the configuration sends, and says how long that went on.
    async fn configure(answers: bool, resource_pack: bool) -> Duration {
        let (mut connection, client) = connection(4096);
        connection.connection_state.store(ConnectionState::Config);
        connection.resource_pack_sent = resource_pack;
        connection.version.store(CURRENT_MC_VERSION);
        let (client_read, client_write) = tokio::io::split(client);
        let peer = tokio::spawn(async move {
            let mut read = TCPNetworkDecoder::new(client_read);
            let mut write = TCPNetworkEncoder::new(client_write);
            while let Ok(asked) = read.get_raw_packet().await {
                assert_eq!(asked.id, CConfigKeepAlive::to_id(CURRENT_MC_VERSION));
                if answers {
                    let mut answer = vec![SKeepAlive::to_id(CURRENT_MC_VERSION) as u8];
                    answer.extend_from_slice(&asked.payload);
                    let _ = write.write_packet(answer.into()).await;
                    let _ = write.flush().await;
                }
            }
        });
        let start = Instant::now();
        while connection.get_packet().await.is_some() {}
        peer.abort();
        start.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_client_that_answers_may_take_its_time_in_the_configuration() {
        assert!(configure(false, true).await <= 2 * KEEP_ALIVE_INTERVAL);
        assert_eq!(configure(true, true).await.as_secs(), 600);
        assert_eq!(configure(true, false).await.as_secs(), 120);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_does_not_read_is_dropped() {
        let (mut connection, _client) = connection(16);
        let packet = CLoginDisconnect::new("x".repeat(30_000));
        let send = connection.send_packet_now(&packet);
        assert!(tokio::time::timeout(2 * SEND_TIMEOUT, send).await.is_ok());
        assert!(connection.is_closed());
    }
}
