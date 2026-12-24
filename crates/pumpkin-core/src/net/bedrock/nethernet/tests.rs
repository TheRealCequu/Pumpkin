//! What a client can do to the server before it has joined, with real peers on the loopback.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Weak},
    time::Duration,
};

use bytes::{BufMut, BytesMut};
use pumpkin_auth::p384::ecdsa::SigningKey;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{Semaphore, mpsc},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent, RTCDataChannelInit},
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCSessionDescription,
    },
};

use pumpkin_config::{AdvancedConfiguration, networking::compression::CompressionInfo};
use pumpkin_protocol::{codec::var_uint::VarUInt, packet::Packet, serial::PacketWrite};

use super::{
    client_of,
    endpoint::serve_signaling,
    ice_router::IceRouter,
    ice_socket::IceSocket,
    peer::{negotiate, negotiate_direct},
    session::{IncomingSession, NetherNetSession},
    state::{MAX_LAN_LOGINS, NetherNetState},
    test_client, test_server,
};
use crate::net::{
    DisconnectReason,
    bedrock::{frame_raw_packet, level_chunk::CLevelChunk},
};

const CLIENT: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 40_000);
const PATIENCE: Duration = Duration::from_secs(10);

struct SilentClient;

#[async_trait::async_trait]
impl PeerConnectionEventHandler for SilentClient {}

async fn test_state() -> (NetherNetState, mpsc::Receiver<IncomingSession>) {
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let stop_token = CancellationToken::new();
    let ice_router = IceRouter::bind(
        IceSocket::bind(loopback).await.unwrap(),
        Weak::new(),
        1,
        stop_token.clone(),
    )
    .await
    .unwrap();
    let (incoming, receiver) = mpsc::channel(128);
    let state = NetherNetState {
        server: Weak::new(),
        incoming,
        identity_key: Arc::new(SigningKey::from_slice(&[1; 48]).unwrap()),
        require_client_identity: false,
        oidc_verifier: None,
        stun_servers: Vec::new().into(),
        ice_local_addr: loopback,
        external_ip: None,
        ice_router: Arc::new(ice_router),
        stop_token,
        pending_slots: Arc::default(),
        lan_slots: Arc::new(Semaphore::new(MAX_LAN_LOGINS)),
    };
    (state, receiver)
}

/// A client that has made its offer and opens `channels` once it is connected.
struct Client {
    peer: Arc<dyn PeerConnection>,
    channels: Vec<Arc<dyn DataChannel>>,
    offer: String,
}

impl Client {
    async fn new(labels: &[&str]) -> Self {
        let peer = PeerConnectionBuilder::new()
            .with_udp_addrs(vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))])
            .with_handler(Arc::new(SilentClient));
        let peer: Arc<dyn PeerConnection> = Arc::new(Box::pin(peer.build()).await.unwrap());
        let mut channels = Vec::new();
        for label in labels {
            let reliable = *label == "ReliableDataChannel";
            let init = RTCDataChannelInit {
                ordered: reliable,
                max_retransmits: (!reliable).then_some(0),
                ..Default::default()
            };
            channels.push(peer.create_data_channel(label, Some(init)).await.unwrap());
        }
        let offer = peer.create_offer(None).await.unwrap();
        peer.set_local_description(offer).await.unwrap();
        // Its candidates belong to the offer, so wait for them.
        let offer = timeout(PATIENCE, async {
            loop {
                let sdp = peer.local_description().await.unwrap().sdp;
                if sdp.contains("a=candidate:") {
                    break sdp;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        Self {
            peer,
            channels,
            offer,
        }
    }

    async fn join(
        labels: &[&str],
        state: &NetherNetState,
    ) -> (Self, Arc<NetherNetSession>, SocketAddr) {
        let client = Self::new(labels).await;
        let (answer, session) = connect_request(state, CLIENT, &client.offer).await.unwrap();
        let socket = server_socket(&answer);
        let answer = RTCSessionDescription::answer(answer).unwrap();
        client.peer.set_remote_description(answer).await.unwrap();
        (client, session, socket)
    }
}

async fn connect_request(
    state: &NetherNetState,
    address: SocketAddr,
    offer: &str,
) -> Result<(String, Arc<NetherNetSession>), String> {
    let (_, candidates) = mpsc::channel(1);
    negotiate(state, address, offer, Some(candidates)).await
}

/// The UDP socket that the server opened for a peer.
fn server_socket(answer: &str) -> SocketAddr {
    let candidate = answer
        .lines()
        .find_map(|line| line.strip_prefix("a=candidate:"))
        .unwrap();
    let mut fields = candidate.split(' ').skip(4);
    let ip = fields.next().unwrap().parse().unwrap();
    SocketAddr::new(ip, fields.next().unwrap().parse().unwrap())
}

/// Whether the peer has given its socket back, waiting `patience` for it.
async fn is_freed(socket: SocketAddr, patience: Duration) -> bool {
    let deadline = Instant::now() + patience;
    loop {
        if UdpSocket::bind(socket).await.is_ok() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

async fn is_dropped(session: &Weak<NetherNetSession>) -> bool {
    let dropped = async {
        while session.strong_count() != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(PATIENCE, dropped).await.is_ok()
}

#[tokio::test]
async fn peer_that_never_connects_is_freed() {
    let (state, _incoming) = test_state().await;
    let client = Client::new(&["ReliableDataChannel"]).await;
    let (answer, session) = connect_request(&state, CLIENT, &client.offer)
        .await
        .unwrap();
    let session = {
        let weak = Arc::downgrade(&session);
        drop(session);
        weak
    };
    let socket = server_socket(&answer);
    assert!(!is_freed(socket, Duration::ZERO).await);

    tokio::time::pause();
    sleep(Duration::from_secs(60)).await;
    tokio::time::resume();

    assert!(is_freed(socket, PATIENCE).await, "the socket stays open");
    assert!(is_dropped(&session).await, "the session stays in memory");
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_is_freed_when_its_client_leaves() {
    let (state, mut incoming) = test_state().await;
    let (client, session, socket) =
        Client::join(&["ReliableDataChannel", "UnreliableDataChannel"], &state).await;
    timeout(PATIENCE, incoming.recv()).await.unwrap().unwrap();
    let session = {
        let weak = Arc::downgrade(&session);
        drop(session);
        weak
    };

    client.peer.close().await.unwrap();

    assert!(is_freed(socket, PATIENCE).await, "the socket stays open");
    assert!(is_dropped(&session).await, "the session stays in memory");
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_waits_for_a_client_that_does_not_read() {
    let (state, mut incoming) = test_state().await;
    // Nobody polls the channels of the client, so its receive window closes.
    let (_client, _, _) =
        Client::join(&["ReliableDataChannel", "UnreliableDataChannel"], &state).await;
    let (session, _) = timeout(PATIENCE, incoming.recv()).await.unwrap().unwrap();

    let mut accepted = 0;
    let sending = async {
        while accepted < 256 {
            session.send(vec![0; 256 * 1024].into()).await?;
            accepted += 1;
        }
        Ok::<_, String>(())
    };
    let result = timeout(Duration::from_secs(30), sending).await;

    assert!(accepted < 256, "64 MiB went into the send buffer");
    assert!(
        matches!(result, Ok(Err(_))),
        "a client that does not read must be given up on: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn data_before_the_login_is_limited() {
    let (state, _incoming) = test_state().await;
    let (client, session, _) = Client::join(&["ReliableDataChannel"], &state).await;
    let mut segment = BytesMut::new();
    segment.put_u8(0);
    segment.resize(10_000, 0);

    let _ = timeout(PATIENCE, async {
        while !session.is_closed() {
            let _ = client.channels[0].send(segment.clone()).await;
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await;

    assert!(session.is_closed());
}

#[tokio::test]
async fn open_negotiations_are_limited() {
    let (state, _incoming) = test_state().await;
    let client = Client::new(&["ReliableDataChannel"]).await;
    let mut sessions = Vec::new();
    for host in 1..=100 {
        let address = SocketAddr::from(([192, 168, 0, host], 40_000));
        if let Ok(session) = connect_request(&state, address, &client.offer).await {
            sessions.push(session);
        }
    }
    assert!(sessions.len() < 100, "a forged address opens any number");

    let direct = SocketAddr::from(([192, 0, 2, 1], 40_000));
    let mut direct_sessions = Vec::new();
    for _ in 0..100 {
        if let Ok(session) = negotiate_direct(&state, direct, &client.offer, None).await {
            direct_sessions.push(session);
        }
    }
    assert!(!direct_sessions.is_empty(), "the LAN takes every slot");
    assert!(direct_sessions.len() < 100, "one address opens any number");

    direct_sessions.pop().unwrap().1.close().await;
    let next = async {
        while negotiate_direct(&state, direct, &client.offer, None)
            .await
            .is_err()
        {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(PATIENCE, next)
        .await
        .expect("a closed peer makes room");
}

#[tokio::test]
async fn a_login_ends_when_the_server_stops() {
    let (state, _incoming) = test_state().await;
    let client = Client::new(&["ReliableDataChannel"]).await;
    let (_, session) = connect_request(&state, CLIENT, &client.offer)
        .await
        .unwrap();

    state.stop_token.cancel();

    timeout(Duration::from_secs(5), session.closed())
        .await
        .expect("the server waits for a client that has not joined");
}

#[tokio::test]
async fn silent_signaling_connections_end() {
    let (state, _incoming) = test_state().await;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve_signaling(listener, state));
    let mut connection = TcpStream::connect(address).await.unwrap();
    connection.write_all(b"GET /v1/ping HT").await.unwrap();
    let mut answer = Vec::new();

    let ended = timeout(Duration::from_secs(20), connection.read_to_end(&mut answer)).await;

    assert!(ended.is_ok(), "half a request keeps the connection open");
}

#[tokio::test]
async fn signaling_connections_take_a_slot() {
    let (state, _incoming) = test_state().await;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let slots: Vec<_> =
        std::iter::from_fn(|| state.pending_slots.take(CLIENT.ip(), false)).collect();
    tokio::spawn(serve_signaling(listener, state));
    let ask = async || {
        let mut connection = TcpStream::connect(address).await.unwrap();
        let request = b"GET /v1/ping HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let mut answer = String::new();
        let _ = connection.write_all(request).await;
        // The connection must end after the answer, or it would keep its slot.
        let _ = timeout(
            Duration::from_secs(5),
            connection.read_to_string(&mut answer),
        )
        .await
        .expect("the connection stays open");
        answer
    };

    assert_eq!(ask().await, "");
    drop(slots);
    assert!(ask().await.starts_with("HTTP/1.1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reason_of_a_kick_overtakes_chunks() {
    let folder = tempfile::tempdir().unwrap();
    let server = test_server(folder.path(), AdvancedConfiguration::default())
        .await
        .unwrap();
    let (state, mut incoming) = test_state().await;
    let (client, _, _) =
        Client::join(&["ReliableDataChannel", "UnreliableDataChannel"], &state).await;
    let (session, _) = timeout(PATIENCE, incoming.recv()).await.unwrap().unwrap();
    let player = client_of(session, &server);
    player.start_outgoing_packet_task();
    let chunk = frame_raw_packet(CLevelChunk::PACKET_ID, &vec![0; 50_000]).unwrap();
    for _ in 0..200 {
        player.try_enqueue_packet(chunk.clone());
    }
    player.try_kick(DisconnectReason::Kicked, "No more of this".into());

    let mut before = 0;
    let reason = async {
        while let Some(event) = client.channels[0].poll().await {
            if let DataChannelEvent::OnMessage(message) = event {
                let mut text = message.data.windows(15);
                if text.any(|text| text == b"No more of this") {
                    return true;
                }
                before += message.data.len();
            }
        }
        false
    };
    assert!(
        timeout(PATIENCE, reason).await.unwrap(),
        "no reason arrived"
    );
    assert!(before < 1_000_000, "{before} bytes of chunks came first");
}

#[tokio::test(flavor = "multi_thread")]
async fn kicked_client_gets_the_reason_and_is_freed() {
    let folder = tempfile::tempdir().unwrap();
    let server = test_server(folder.path(), AdvancedConfiguration::default())
        .await
        .unwrap();
    let (state, mut incoming) = test_state().await;
    let (client, _, socket) =
        Client::join(&["ReliableDataChannel", "UnreliableDataChannel"], &state).await;
    let (session, _) = timeout(PATIENCE, incoming.recv()).await.unwrap().unwrap();
    let player = client_of(session, &server);
    player.start_outgoing_packet_task();

    player.try_kick(DisconnectReason::Kicked, "No more of this".into());
    // The task that reads from the client closes it as soon as it sees the kick.
    player.close().await;
    drop(player);

    let reason = async {
        loop {
            match client.channels[0].poll().await {
                Some(DataChannelEvent::OnMessage(message)) => {
                    break message
                        .data
                        .windows(15)
                        .any(|text| text == b"No more of this");
                }
                Some(_) => {}
                None => break false,
            }
        }
    };
    assert!(
        timeout(PATIENCE, reason).await.unwrap(),
        "no reason arrived"
    );
    assert!(is_freed(socket, PATIENCE).await, "the socket stays open");
}

#[tokio::test(flavor = "multi_thread")]
async fn unpacked_bytes_are_limited() {
    let folder = tempfile::tempdir().unwrap();
    let server = test_server(folder.path(), AdvancedConfiguration::default())
        .await
        .unwrap();
    let client = test_client(&server).await.unwrap();
    client.start_outgoing_packet_task();
    client.set_prefixed_compression(false).await;
    client.set_compression(CompressionInfo::default()).await;
    // One packet of zeros after its length.
    let mut batch = Vec::new();
    VarUInt(4 * 1024 * 1024).write(&mut batch).unwrap();
    batch.resize(batch.len() + 4 * 1024 * 1024, 0);
    let mut packed = flate2::read::DeflateEncoder::new(&batch[..], flate2::Compression::fast());
    let mut bomb = Vec::new();
    std::io::Read::read_to_end(&mut packed, &mut bomb).unwrap();

    let mut accepted = 0;
    while accepted < 16 && !client.is_closed() {
        client
            .process_nethernet_packet(&server, bomb.clone().into())
            .await;
        accepted += 1;
    }

    assert!(accepted > 1, "honest packets must pass");
    assert!(accepted < 16, "64 MiB from {} bytes", 16 * bomb.len());
}
