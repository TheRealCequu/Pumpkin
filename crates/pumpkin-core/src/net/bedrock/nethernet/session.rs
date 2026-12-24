use std::{
    future::Future,
    net::SocketAddr,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use bytes::{BufMut, Bytes, BytesMut};
use crossbeam::atomic::AtomicCell;
use pumpkin_auth::p384::PublicKey;
use tokio::sync::{Mutex, OnceCell, OwnedSemaphorePermit, RwLock, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent},
    peer_connection::PeerConnection,
};

use super::ice_router::Registration;
use crate::containment::contain_task;
use crate::net::{PendingSlot, logged};

const RELIABLE_CHANNEL: &str = "ReliableDataChannel";
const UNRELIABLE_CHANNEL: &str = "UnreliableDataChannel";
// NetherNet splits encoded packets that exceed 10,000 bytes into application-level
// segments. Larger SCTP messages are rejected by some Bedrock clients.
const MAX_FRAGMENT_SIZE: usize = 10_000;
const MAX_FRAGMENTS: usize = u8::MAX as usize + 1;
pub const MAX_FRAME_SIZE: usize = MAX_FRAGMENT_SIZE * MAX_FRAGMENTS;
/// Bytes of received packets that wait for the server. The client is held back above them.
const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
/// Bytes a client may send before both channels are open. Its first packet is a tiny one.
const MAX_EARLY_BYTES: usize = 64 * 1024;
/// Bytes per channel that wait to be sent or acknowledged. Sending waits above them.
/// A closing connection has little time to empty them.
pub(super) const SEND_BUFFER_LIMIT: usize = 1024 * 1024;
/// How long a client may take to make room for one more segment.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a client may take from its offer to the end of the login.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
const RELIABLE_FLUSH_POLL_INTERVAL: Duration = Duration::from_millis(5);

pub(super) type IncomingSession = (Arc<NetherNetSession>, SocketAddr);

async fn wait_for_reliable_delivery<F, Fut>(
    timeout: Duration,
    mut outstanding_bytes: F,
) -> Result<(), String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<usize, String>>,
{
    tokio::time::timeout(timeout, async {
        loop {
            match outstanding_bytes().await {
                Ok(0) => return Ok(()),
                Ok(_) => tokio::time::sleep(RELIABLE_FLUSH_POLL_INTERVAL).await,
                Err(error) => return Err(error),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for reliable messages to be acknowledged".to_string())?
}

/// A WebRTC connection carrying complete Bedrock batch packets.
pub struct NetherNetSession {
    peer: Arc<dyn PeerConnection>,
    reliable: RwLock<Option<Arc<dyn DataChannel>>>,
    unreliable: RwLock<Option<Arc<dyn DataChannel>>>,
    fragments: Mutex<FragmentBuffer>,
    packets: Mutex<mpsc::Receiver<(Bytes, OwnedSemaphorePermit)>>,
    packet_sender: mpsc::Sender<(Bytes, OwnedSemaphorePermit)>,
    queue_space: Arc<Semaphore>,
    /// When the client last sent anything. A large packet can take a slow client a while.
    last_received: AtomicCell<Instant>,
    early_bytes: AtomicUsize,
    open_channels: AtomicU8,
    accepted: AtomicBool,
    joined: CancellationToken,
    closed: CancellationToken,
    peer_closed: OnceCell<()>,
    client_public_key: Option<PublicKey>,
    address: SocketAddr,
    incoming: mpsc::Sender<IncomingSession>,
    ice_route: StdMutex<Option<Registration>>,
}

impl NetherNetSession {
    pub(super) fn new(
        peer: Arc<dyn PeerConnection>,
        client_public_key: Option<PublicKey>,
        address: SocketAddr,
        incoming: mpsc::Sender<IncomingSession>,
    ) -> Self {
        let (packet_sender, packets) = mpsc::channel(4096);
        Self {
            peer,
            reliable: RwLock::new(None),
            unreliable: RwLock::new(None),
            fragments: Mutex::new(FragmentBuffer::default()),
            packets: Mutex::new(packets),
            packet_sender,
            queue_space: Arc::new(Semaphore::new(MAX_QUEUED_BYTES)),
            last_received: AtomicCell::new(Instant::now()),
            early_bytes: AtomicUsize::new(0),
            open_channels: AtomicU8::new(0),
            accepted: AtomicBool::new(false),
            joined: CancellationToken::new(),
            closed: CancellationToken::new(),
            peer_closed: OnceCell::new(),
            client_public_key,
            address,
            incoming,
            ice_route: StdMutex::new(None),
        }
    }

    /// Frees the peer once the session is closed, whoever closes it, and closes the session of a
    /// client that has not joined in time or when the server stops. Until then only this task keeps
    /// the session alive.
    pub(super) fn supervise(
        self: &Arc<Self>,
        slot: (PendingSlot, Option<OwnedSemaphorePermit>),
        stop_token: CancellationToken,
    ) {
        let session = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = session.closed.cancelled() => {}
                () = session.joined.cancelled() => {
                    drop(slot);
                    session.closed.cancelled().await;
                    session.close().await;
                    return;
                }
                () = stop_token.cancelled() => {}
                () = tokio::time::sleep(LOGIN_TIMEOUT) => {
                    debug!("Bedrock client {} did not join in time", logged(session.address));
                }
            }
            session.close().await;
            drop(slot);
        });
    }

    /// The client is a player now, which ends the login timeout.
    pub fn set_joined(&self) {
        self.joined.cancel();
    }

    pub(super) fn set_ice_route(&self, route: Registration) {
        if !self.closed.is_cancelled() {
            *self
                .ice_route
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(route);
        }
    }

    pub(super) async fn attach_channel(
        self: &Arc<Self>,
        channel: Arc<dyn DataChannel>,
    ) -> Result<(), String> {
        let label = channel.label().await.map_err(|e| e.to_string())?;
        let ordered = channel.ordered().await.map_err(|e| e.to_string())?;
        let protocol = channel.protocol().await.map_err(|e| e.to_string())?;
        let negotiated = channel.negotiated().await.map_err(|e| e.to_string())?;
        let max_packet_lifetime = channel
            .max_packet_life_time()
            .await
            .map_err(|e| e.to_string())?;
        let max_retransmits = channel.max_retransmits().await.map_err(|e| e.to_string())?;

        let has_default_parameters =
            protocol.is_empty() && !negotiated && max_packet_lifetime.is_none();
        let (bit, slot) = match label.as_str() {
            RELIABLE_CHANNEL if ordered && has_default_parameters && max_retransmits.is_none() => {
                (1, &self.reliable)
            }
            UNRELIABLE_CHANNEL
                if !ordered
                    && has_default_parameters
                    && (max_retransmits.is_none() || max_retransmits == Some(0)) =>
            {
                (2, &self.unreliable)
            }
            _ => return Err("invalid channel".to_string()),
        };
        let mut slot = slot.write().await;
        if slot.is_some() {
            return Err("the channel is already open".to_string());
        }
        *slot = Some(channel.clone());
        drop(slot);

        let session = self.clone();
        let failed = self.clone();
        let task = contain_task(
            "the messages of a NetherNet connection",
            move || failed.mark_closed(),
            async move {
                let mut opened = false;
                while let Some(event) = tokio::select! {
                    () = session.closed.cancelled() => None,
                    event = channel.poll() => event,
                } {
                    match event {
                        DataChannelEvent::OnOpen => {
                            opened = true;
                            session.channel_opened(bit).await;
                        }
                        DataChannelEvent::OnMessage(msg) => {
                            if !opened {
                                opened = true;
                                session.channel_opened(bit).await;
                            }
                            if let Err(error) = session.receive_segment(bit, msg.data.into()).await
                            {
                                debug!(
                                    "Invalid NetherNet message from {}: {error}",
                                    logged(session.address)
                                );
                                break;
                            }
                        }
                        DataChannelEvent::OnClose => break,
                        DataChannelEvent::OnError => {
                            debug!(address = %logged(session.address), "Failed to read NetherNet data channel");
                            break;
                        }
                        _ => {}
                    }
                }
                session.close().await;
            },
        );
        tokio::spawn(task);

        Ok(())
    }

    async fn channel_opened(self: &Arc<Self>, bit: u8) {
        let open = self.open_channels.fetch_or(bit, Ordering::AcqRel) | bit;
        if open == 3 && !self.accepted.swap(true, Ordering::AcqRel) {
            debug!(
                "Accepted Bedrock NetherNet connection from {}",
                logged(self.address)
            );
            let accepted = tokio::select! {
                () = self.closed.cancelled() => return,
                accepted = self.incoming.send((self.clone(), self.address)) => accepted,
            };
            if accepted.is_err() {
                self.close().await;
            }
        }
    }

    async fn receive_segment(&self, channel: u8, data: Bytes) -> Result<(), String> {
        self.last_received.store(Instant::now());
        let (&remaining, payload) = data
            .split_first()
            .ok_or_else(|| "empty data-channel message".to_string())?;
        if payload.is_empty() {
            return Err("empty NetherNet packet segment".to_string());
        }
        if !self.accepted.load(Ordering::Acquire)
            && self.early_bytes.fetch_add(data.len(), Ordering::Relaxed) + data.len()
                > MAX_EARLY_BYTES
        {
            return Err("too much data before the connection is open".to_string());
        }
        if channel == 2 {
            if remaining != 0 {
                return Err("fragmented unreliable message".to_string());
            }
            return self.queue_packet(Bytes::copy_from_slice(payload)).await;
        }

        let packet = {
            let mut fragments = self.fragments.lock().await;
            fragments.push(remaining, payload)?
        };
        match packet {
            Some(packet) => self.queue_packet(packet).await,
            None => Ok(()),
        }
    }

    /// Waits while the server is behind. The receive window of the channel then closes, so the
    /// client has to wait too.
    async fn queue_packet(&self, packet: Bytes) -> Result<(), String> {
        let queue = async {
            let bytes = u32::try_from(packet.len()).unwrap_or(u32::MAX);
            let space = self
                .queue_space
                .clone()
                .acquire_many_owned(bytes)
                .await
                .ok()?;
            self.packet_sender.send((packet, space)).await.ok()
        };
        tokio::select! {
            () = self.closed.cancelled() => Err("connection is closed".to_string()),
            queued = queue => queued.ok_or_else(|| "connection is closed".to_string()),
        }
    }

    pub async fn recv(&self) -> Option<Bytes> {
        let mut packets = self.packets.lock().await;
        tokio::select! {
            () = self.closed.cancelled() => None,
            packet = packets.recv() => packet.map(|(packet, _)| packet),
        }
    }

    pub async fn send(&self, data: Bytes) -> Result<(), String> {
        if self.is_closed() {
            return Err("connection is closed".to_string());
        }
        let channel = self
            .reliable
            .read()
            .await
            .clone()
            .ok_or_else(|| "reliable channel is not open".to_string())?;
        let segment_count = data.len().div_ceil(MAX_FRAGMENT_SIZE).max(1);
        if data.len() > MAX_FRAME_SIZE {
            return Err("Bedrock batch is too large for NetherNet".to_string());
        }
        for (index, chunk) in data.chunks(MAX_FRAGMENT_SIZE).enumerate() {
            let mut segment = BytesMut::with_capacity(chunk.len() + 1);
            segment.put_u8((segment_count - index - 1) as u8);
            segment.extend_from_slice(chunk);
            self.send_segment(&*channel, segment).await?;
        }
        Ok(())
    }

    /// Waits for room in the send buffer, and gives up on a client that does not make any.
    async fn send_segment(
        &self,
        channel: &dyn DataChannel,
        segment: BytesMut,
    ) -> Result<(), String> {
        tokio::select! {
            () = self.closed.cancelled() => Err("connection is closed".to_string()),
            sent = tokio::time::timeout(SEND_TIMEOUT, channel.send(segment)) => sent
                .map_err(|_| "the client does not read its data".to_string())?
                .map_err(|error| error.to_string()),
        }
    }

    pub async fn send_unreliable(&self, data: Bytes) -> Result<(), String> {
        if self.is_closed() {
            return Err("connection is closed".to_string());
        }
        if data.len() > MAX_FRAGMENT_SIZE {
            return Err("unreliable NetherNet packet is too large".to_string());
        }
        let channel = self
            .unreliable
            .read()
            .await
            .clone()
            .ok_or_else(|| "unreliable channel is not open".to_string())?;
        let mut segment = BytesMut::with_capacity(data.len() + 1);
        segment.put_u8(0);
        segment.extend_from_slice(&data);
        self.send_segment(&*channel, segment).await
    }

    /// Waits for reliable messages to be acknowledged; [`DataChannel::send`] only queues them,
    /// so closing immediately afterwards could discard the final message.
    pub(in crate::net::bedrock) async fn flush_reliable(
        &self,
        timeout: Duration,
    ) -> Result<(), String> {
        let channel = self
            .reliable
            .read()
            .await
            .clone()
            .ok_or_else(|| "reliable channel is not open".to_string())?;

        wait_for_reliable_delivery(timeout, || {
            let channel = channel.clone();
            async move {
                channel
                    .outstanding_bytes()
                    .await
                    .map_err(|error| error.to_string())
            }
        })
        .await
    }

    pub const fn client_public_key(&self) -> Option<&PublicKey> {
        self.client_public_key.as_ref()
    }

    pub(in crate::net::bedrock) fn last_received(&self) -> Instant {
        self.last_received.load()
    }

    pub(super) async fn closed(&self) {
        self.closed.cancelled().await;
    }

    pub fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }

    /// Ends the session without waiting for its peer, which the supervising task closes.
    pub(in crate::net::bedrock) fn mark_closed(&self) {
        self.closed.cancel();
        self.ice_route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    pub async fn close(&self) {
        self.mark_closed();
        self.peer_closed
            .get_or_init(|| async {
                if let Err(error) = self.peer.close().await {
                    warn!(
                        "Failed to close the NetherNet peer of {}: {error}",
                        logged(self.address)
                    );
                }
            })
            .await;
    }
}

#[derive(Default)]
struct FragmentBuffer {
    next_remaining: Option<u8>,
    data: Vec<u8>,
}

impl FragmentBuffer {
    fn push(&mut self, remaining: u8, payload: &[u8]) -> Result<Option<Bytes>, String> {
        match self.next_remaining {
            None if remaining > 0 => self.next_remaining = Some(remaining - 1),
            None => return Ok(Some(Bytes::copy_from_slice(payload))),
            Some(expected) if expected == remaining => {
                self.next_remaining = remaining.checked_sub(1);
            }
            Some(expected) => {
                self.next_remaining = None;
                self.data.clear();
                return Err(format!(
                    "out-of-order fragment: expected {expected}, got {remaining}"
                ));
            }
        }
        if self.data.len() + payload.len() > MAX_FRAME_SIZE {
            return Err("Bedrock batch is too large".to_string());
        }
        self.data.extend_from_slice(payload);
        if remaining == 0 {
            self.next_remaining = None;
            return Ok(Some(Bytes::from(std::mem::take(&mut self.data))));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn reliable_delivery_waits_until_no_bytes_are_outstanding() {
        let polls = Arc::new(AtomicUsize::new(0));
        let result = wait_for_reliable_delivery(Duration::from_secs(1), || {
            let polls = polls.clone();
            async move {
                let poll = polls.fetch_add(1, Ordering::Relaxed);
                Ok(usize::from(poll == 0))
            }
        })
        .await;

        assert!(result.is_ok());
        assert_eq!(polls.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn reliable_delivery_wait_is_bounded() {
        let result = wait_for_reliable_delivery(Duration::from_millis(1), || async { Ok(1) }).await;

        assert_eq!(
            result.unwrap_err(),
            "timed out waiting for reliable messages to be acknowledged"
        );
    }

    #[test]
    fn fragments_round_trip() {
        let mut fragments = FragmentBuffer::default();
        assert!(fragments.push(2, b"one").unwrap().is_none());
        assert!(fragments.push(1, b"two").unwrap().is_none());
        assert_eq!(fragments.push(0, b"three").unwrap().unwrap(), "onetwothree");
    }

    #[test]
    fn rejects_out_of_order_fragments_and_recovers() {
        let mut fragments = FragmentBuffer::default();
        assert!(fragments.push(2, b"one").unwrap().is_none());
        assert!(fragments.push(0, b"three").is_err());
        assert_eq!(fragments.push(0, b"complete").unwrap().unwrap(), "complete");
    }
}
