use std::{
    io::IoSliceMut,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{Arc, OnceLock, Weak},
    task::{Context, Poll},
    time::Duration,
};

use async_trait::async_trait;
use tokio::sync::mpsc;
use tracing::{debug, trace};
use webrtc::{
    data_channel::DataChannel,
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfiguration,
        RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceCandidateType, RTCIceConnectionState,
        RTCIceGatheringState, RTCIceServer, RTCPeerConnectionState, RTCSessionDescription,
        SettingEngineBuilder,
    },
    runtime::{
        AsyncInterval, AsyncTcpListener, AsyncTcpStream, AsyncUdpSocket, JoinHandle, RecvMeta,
        Runtime, Transmit, default_runtime,
    },
};

use crate::containment::{contain_future, contain_job};

use super::{
    ice_router::{proxy_answer, proxy_offer},
    identity::{add_server_identity, authenticate_client_offer},
    session::{NetherNetSession, SEND_BUFFER_LIMIT},
    state::NetherNetState,
};
use crate::net::logged;

/// ICE checks each candidate against each local one, so their number has to be small.
pub(super) const MAX_CANDIDATES: usize = 32;
/// An offer describes the data channels in one section. Each section costs work and memory.
const MAX_MEDIA_SECTIONS: usize = 4;
/// The client uses two data channels, but may choose their numbers. Every stream costs memory.
const MAX_STREAMS: u16 = 1024;

fn check_offer_size(offer: &str) -> Result<(), String> {
    let count = |prefix: &str| {
        offer
            .lines()
            .filter(|line| line.starts_with(prefix))
            .count()
    };
    if count("a=candidate:") > MAX_CANDIDATES || count("m=") > MAX_MEDIA_SECTIONS {
        return Err("The SDP offer is too large".to_string());
    }
    Ok(())
}

pub(super) async fn negotiate(
    state: &NetherNetState,
    address: SocketAddr,
    offer: &str,
    candidates: Option<mpsc::Receiver<RTCIceCandidateInit>>,
) -> Result<(String, Arc<NetherNetSession>), String> {
    Box::pin(negotiate_inner(state, address, offer, candidates, None)).await
}

pub(super) async fn negotiate_direct(
    state: &NetherNetState,
    address: SocketAddr,
    offer: &str,
    advertised_ip: Option<IpAddr>,
) -> Result<(String, Arc<NetherNetSession>), String> {
    Box::pin(negotiate_inner(state, address, offer, None, advertised_ip)).await
}

#[expect(
    clippy::too_many_lines,
    reason = "Negotiation coordinates the complete peer lifecycle"
)]
async fn negotiate_inner(
    state: &NetherNetState,
    address: SocketAddr,
    offer: &str,
    candidates: Option<mpsc::Receiver<RTCIceCandidateInit>>,
    advertised_ip: Option<IpAddr>,
) -> Result<(String, Arc<NetherNetSession>), String> {
    let signaling = if candidates.is_some() { "LAN" } else { "HTTP" };
    let direct_ip = candidates.is_none();
    let too_many = || "Too many open connections".to_string();
    let lan_slot = if direct_ip {
        None
    } else {
        let slot = state.lan_slots.clone().try_acquire_owned();
        Some(slot.map_err(|_| too_many())?)
    };
    let slot = state
        .pending_slots
        .take(address.ip(), false)
        .ok_or_else(too_many)?;
    check_offer_size(offer)?;
    let advertised_ip = state.external_ip.or(advertised_ip);
    let (offer, client_public_key) = {
        let offer = offer.to_string();
        let require_identity = direct_ip && state.require_client_identity;
        let oidc_verifier = if require_identity {
            Some(
                state
                    .oidc_verifier
                    .as_ref()
                    .and_then(|cell| cell.get())
                    .cloned()
                    .ok_or_else(|| "Bedrock authentication keys are not ready".to_owned())?,
            )
        } else {
            state
                .oidc_verifier
                .as_ref()
                .and_then(|cell| cell.get())
                .cloned()
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let compute_pool = state.server.upgrade().map(|s| s.compute_pool.clone());
        let compute_task = contain_job("the identity of a login", move || {
            let res = authenticate_client_offer(&offer, require_identity, oidc_verifier.as_ref());
            let _ = tx.send(res);
        });
        if let Some(pool) = compute_pool {
            pool.spawn(compute_task);
        } else {
            rayon::spawn(compute_task);
        }
        rx.await.map_err(|_| "Task cancelled".to_string())?
    }?;

    let gathering_notify = Arc::new(tokio::sync::Notify::new());
    let handler = Arc::new(NetherNetEventHandler {
        session: OnceLock::new(),
        address,
        gathering_notify: gathering_notify.clone(),
    });

    let configuration = rtc_configuration(&state.stun_servers);

    let (offer, remote_candidates) = if direct_ip {
        proxy_offer(&offer, state.ice_router.internal_addr())
    } else {
        (offer, Vec::new())
    };
    let peer = Box::pin(build_peer(
        state,
        configuration,
        handler.clone(),
        direct_ip,
        advertised_ip,
    ))
    .await?;
    let session = Arc::new(NetherNetSession::new(
        peer.clone(),
        client_public_key,
        address,
        state.incoming.clone(),
    ));
    session.supervise((slot, lan_slot), state.stop_token.clone());
    let _ = handler.session.set(Arc::downgrade(&session));

    let result: Result<String, String> = async {
        let offer = RTCSessionDescription::offer(offer).map_err(|error| error.to_string())?;
        peer.set_remote_description(offer)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(mut candidates) = candidates {
            let peer = peer.clone();
            let session = session.clone();
            let add = async move {
                for _ in 0..MAX_CANDIDATES {
                    let Some(candidate) = (tokio::select! {
                        () = session.closed() => None,
                        candidate = candidates.recv() => candidate,
                    }) else {
                        break;
                    };
                    if let Err(error) = peer.add_ice_candidate(candidate).await {
                        debug!("Failed to add NetherNet LAN ICE candidate: {error}");
                    }
                }
            };
            tokio::spawn(async {
                let _ = contain_future("the candidates of a login", add).await;
            });
        }
        let answer = peer
            .create_answer(None)
            .await
            .map_err(|error| error.to_string())?;
        peer.set_local_description(answer)
            .await
            .map_err(|error| error.to_string())?;
        let _ = tokio::time::timeout(Duration::from_secs(2), gathering_notify.notified()).await;
        let answer = peer
            .local_description()
            .await
            .ok_or_else(|| "WebRTC did not produce a local description".to_string())?;
        let answer = remove_component_two_candidates(&answer.sdp);
        let answer = if direct_ip {
            let (answer, ufrag, internal) = proxy_answer(
                &answer,
                advertised_ip,
                state.ice_router.public_addr().port(),
            )?;
            session.set_ice_route(
                state
                    .ice_router
                    .register(ufrag, internal, remote_candidates),
            );
            answer
        } else {
            answer
        };
        trace!(address = %logged(address), signaling, "Completed NetherNet negotiation");

        let identity_key = state.identity_key.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let compute_pool = state.server.upgrade().map(|s| s.compute_pool.clone());
        let compute_task = contain_job("the answer to a login", move || {
            let res = add_server_identity(&answer, &identity_key);
            let _ = tx.send(res);
        });
        if let Some(pool) = compute_pool {
            pool.spawn(compute_task);
        } else {
            rayon::spawn(compute_task);
        }
        rx.await.map_err(|_| "Task cancelled".to_string())?
    }
    .await;

    match result {
        Ok(answer) => Ok((answer, session)),
        Err(error) => {
            session.close().await;
            Err(error)
        }
    }
}

async fn build_peer(
    state: &NetherNetState,
    configuration: RTCConfiguration,
    handler: Arc<NetherNetEventHandler>,
    direct_ip: bool,
    advertised_ip: Option<IpAddr>,
) -> Result<Arc<dyn PeerConnection>, String> {
    let ice_bind_addr = if direct_ip {
        // Direct connections are relayed through the router's loopback socket.
        // Binding every interface would make the inner ICE source differ from
        // the loopback route registered after SDP generation.
        SocketAddr::new(state.ice_router.internal_addr().ip(), 0)
    } else {
        SocketAddr::new(state.ice_local_addr.ip(), 0)
    };
    let mut setting_engine_builder =
        SettingEngineBuilder::default().with_sctp_max_inbound_streams(MAX_STREAMS);
    if direct_ip && let Some(external_ip) = advertised_ip {
        setting_engine_builder = setting_engine_builder
            .with_nat_1to1_ips(vec![external_ip.to_string()], RTCIceCandidateType::Host);
    }
    let setting_engine = setting_engine_builder.build();
    let runtime = default_runtime().ok_or("WebRTC has no runtime")?;
    let runtime = Arc::new(ContainedRuntime {
        runtime,
        handler: Arc::downgrade(&handler),
    });
    Ok(Arc::new(
        Box::pin(
            PeerConnectionBuilder::new()
                .with_configuration(configuration)
                .with_setting_engine(setting_engine)
                .with_handler(handler)
                .with_runtime(runtime)
                .with_udp_addrs(vec![ice_bind_addr])
                .with_data_channel_send_buffer_limit(SEND_BUFFER_LIMIT)
                .build(),
        )
        .await
        .map_err(|error| error.to_string())?,
    ))
}

fn rtc_configuration(stun_servers: &[String]) -> RTCConfiguration {
    if stun_servers.is_empty() {
        RTCConfigurationBuilder::default().build()
    } else {
        RTCConfigurationBuilder::default()
            .with_ice_servers(vec![RTCIceServer {
                urls: stun_servers.to_vec(),
                ..Default::default()
            }])
            .build()
    }
}

/// Drops media, of which the connection would remember every source without a limit.
#[derive(Debug)]
struct DataSocket(Arc<dyn AsyncUdpSocket>);

impl AsyncUdpSocket for DataSocket {
    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.0.local_addr()
    }

    fn poll_send(
        &self,
        cx: &mut Context<'_>,
        transmit: &Transmit<'_>,
    ) -> Poll<std::io::Result<usize>> {
        self.0.poll_send(cx, transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<std::io::Result<usize>> {
        let result = self.0.poll_recv(cx, bufs, meta);
        if let Poll::Ready(Ok(count)) = &result {
            for (buffer, meta) in bufs.iter_mut().zip(meta).take(*count) {
                hide_media(&mut buffer[..meta.len], meta.stride);
            }
        }
        result
    }

    fn max_gso_segments(&self) -> usize {
        self.0.max_gso_segments()
    }

    fn max_gro_segments(&self) -> usize {
        self.0.max_gro_segments()
    }
}

/// Gives every media datagram a first byte that belongs to no protocol (RFC 7983).
fn hide_media(datagrams: &mut [u8], stride: usize) {
    for datagram in datagrams.chunks_mut(stride.max(1)) {
        if let Some(first @ 128..=191) = datagram.first_mut() {
            *first = u8::MAX;
        }
    }
}

/// Runs the connection's own tasks, which read what the client sends.
struct ContainedRuntime {
    runtime: Arc<dyn Runtime>,
    handler: Weak<NetherNetEventHandler>,
}

impl ContainedRuntime {
    fn contained(
        &self,
        future: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let handler = self.handler.clone();
        Box::pin(async move {
            if contain_future("a NetherNet connection", future)
                .await
                .is_err()
                && let Some(handler) = handler.upgrade()
                && let Some(session) = handler.session.get().and_then(Weak::upgrade)
            {
                session.mark_closed();
            }
        })
    }
}

impl std::fmt::Debug for ContainedRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.runtime.fmt(f)
    }
}

impl Runtime for ContainedRuntime {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send>>) -> Box<dyn JoinHandle> {
        self.runtime.spawn(self.contained(future))
    }

    fn spawn_reactor(
        &self,
        reactor_pool_size: usize,
        future: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Box<dyn JoinHandle> {
        self.runtime
            .spawn_reactor(reactor_pool_size, self.contained(future))
    }

    fn wrap_udp_socket(
        &self,
        socket: std::net::UdpSocket,
    ) -> std::io::Result<Arc<dyn AsyncUdpSocket>> {
        let socket = self.runtime.wrap_udp_socket(socket)?;
        Ok(Arc::new(DataSocket(socket)))
    }

    fn wrap_tcp_listener(
        &self,
        listener: std::net::TcpListener,
    ) -> std::io::Result<Arc<dyn AsyncTcpListener>> {
        self.runtime.wrap_tcp_listener(listener)
    }

    fn connect_tcp<'a>(
        &'a self,
        remote_addr: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<Arc<dyn AsyncTcpStream>>> + Send + 'a>> {
        self.runtime.connect_tcp(remote_addr)
    }

    fn resolve_host<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
        self.runtime.resolve_host(host)
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        self.runtime.sleep(duration)
    }

    fn interval(&self, period: Duration) -> Box<dyn AsyncInterval> {
        self.runtime.interval(period)
    }

    fn block_on(&self, future: Pin<Box<dyn Future<Output = ()> + '_>>) {
        self.runtime.block_on(future);
    }

    fn yield_now(&self) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        self.runtime.yield_now()
    }

    fn name(&self) -> &'static str {
        self.runtime.name()
    }
}

struct NetherNetEventHandler {
    /// Weak, because the session holds the peer and the peer holds this handler.
    session: OnceLock<Weak<NetherNetSession>>,
    address: SocketAddr,
    gathering_notify: Arc<tokio::sync::Notify>,
}

impl NetherNetEventHandler {
    fn session(&self) -> Option<Arc<NetherNetSession>> {
        self.session.get()?.upgrade()
    }
}

#[async_trait]
impl PeerConnectionEventHandler for NetherNetEventHandler {
    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        if let Some(session) = self.session()
            && let Err(error) = session.attach_channel(channel).await
        {
            debug!("Rejected NetherNet data channel: {error}");
            session.mark_closed();
        }
    }

    async fn on_connection_state_change(&self, connection_state: RTCPeerConnectionState) {
        trace!(?connection_state, address = %logged(self.address), "NetherNet peer connection state changed");
        if matches!(
            connection_state,
            RTCPeerConnectionState::Failed
                | RTCPeerConnectionState::Disconnected
                | RTCPeerConnectionState::Closed
        ) && let Some(session) = self.session()
        {
            session.mark_closed();
        }
    }

    async fn on_ice_connection_state_change(&self, connection_state: RTCIceConnectionState) {
        trace!(?connection_state, address = %logged(self.address), "NetherNet ICE connection state changed");
    }

    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        trace!(?state, address = %logged(self.address), "NetherNet ICE gathering state changed");
        if state == RTCIceGatheringState::Complete {
            self.gathering_notify.notify_one();
        }
    }
}

fn remove_component_two_candidates(sdp: &str) -> String {
    let mut filtered = String::with_capacity(sdp.len());
    for line in sdp.lines().filter(|line| {
        line.strip_prefix("a=candidate:")
            .and_then(|candidate| candidate.split_whitespace().nth(1))
            != Some("2")
    }) {
        filtered.push_str(line);
        filtered.push_str("\r\n");
    }
    filtered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_channel_sdp_only_advertises_component_one() {
        let sdp = "v=0\r\na=candidate:1 1 udp 1 192.0.2.1 19134 typ host\r\na=candidate:1 2 udp 1 192.0.2.1 19134 typ host\r\na=end-of-candidates\r\n";
        assert_eq!(
            remove_component_two_candidates(sdp),
            "v=0\r\na=candidate:1 1 udp 1 192.0.2.1 19134 typ host\r\na=end-of-candidates\r\n"
        );
    }
}
