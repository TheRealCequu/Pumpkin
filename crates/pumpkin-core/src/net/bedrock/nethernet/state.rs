use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Weak},
};

use pumpkin_auth::{jwt::Jwks, p384::ecdsa::SigningKey};
use tokio::sync::{OnceCell, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{net::PendingSlots, server::Server};

use super::{ice_router::IceRouter, session::IncomingSession};

/// Clients of the LAN discovery that may be on their way into the server at once.
pub(super) const MAX_LAN_LOGINS: usize = 32;

#[derive(Clone)]
pub(super) struct NetherNetState {
    pub(super) server: Weak<Server>,
    pub(super) incoming: mpsc::Sender<IncomingSession>,
    pub(super) identity_key: Arc<SigningKey>,
    pub(super) require_client_identity: bool,
    pub(super) oidc_verifier: Option<Arc<OnceCell<(String, Jwks)>>>,
    pub(super) stun_servers: Arc<[String]>,
    pub(super) ice_local_addr: SocketAddr,
    pub(super) external_ip: Option<IpAddr>,
    pub(super) ice_router: Arc<IceRouter>,
    /// Shared with everybody else who has not joined yet.
    pub(super) pending_slots: Arc<PendingSlots>,
    /// Senders on the LAN port can forge their address, so they get only a few of those slots.
    pub(super) lan_slots: Arc<Semaphore>,
    /// The server's own stop token, so `NetherNet` ends with an embedded server too.
    pub(super) stop_token: CancellationToken,
}
