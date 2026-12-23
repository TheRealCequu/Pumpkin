use pumpkin_config::LANBroadcastConfig;
use pumpkin_config::networking::NetworkingConfig;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::{select, time};
use tracing::{error, info, warn};

use crate::server::Server;

/// The standard Minecraft multicast address used for LAN discovery
///
/// Bedrock and Java editions use this specific multicast group to "shout"
/// server presence to clients on the same local network
const BROADCAST_ADDRESS: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 2, 60)), 4445);

pub struct LANBroadcast {
    port: u16,
}

/// The LAN list shows one line without colors.
fn motd(networking: &NetworkingConfig) -> String {
    match &networking.lan_broadcast.motd {
        Some(motd) if !motd.is_empty() => motd.clone(),
        _ => networking.java.motd.replace('\n', " "),
    }
}

impl LANBroadcast {
    /// Creates a new LAN broadcast instance from the provided configuration
    #[must_use]
    pub fn new(config: &LANBroadcastConfig) -> Self {
        if config.motd.as_ref().is_none_or(String::is_empty) {
            warn!(
                "Using the server MOTD as the LAN broadcast MOTD. Note that the LAN broadcast MOTD does not support multiple lines, RGB colors, or gradients so consider defining it accordingly."
            );
        }
        Self {
            port: config.port.unwrap_or(0),
        }
    }

    /// Starts the UDP broadcast loop. This should be spawned in a separate task
    ///
    /// The loop sends a packet every 1.5 seconds containing the MOTD and the
    /// port the actual game server is listening on.
    ///
    /// # Arguments
    /// * `server` - The server whose stop ends the broadcast
    /// * `bound_addr` - The address where the actual Minecraft server is running
    ///   The port from this address is what clients will use to connect
    ///
    /// # Panics
    /// Panics if the UDP socket cannot be bound or if broadcast permissions are denied
    pub async fn start(self, server: Arc<Server>, bound_addr: SocketAddr) {
        let Ok(socket) = UdpSocket::bind(format!("0.0.0.0:{}", self.port)).await else {
            error!("Unable to bind LAN broadcast UDP socket");
            return;
        };

        if let Err(err) = socket.set_broadcast(true) {
            error!("Unable to set LAN broadcast: {err}");
            return;
        }

        let mut interval = time::interval(Duration::from_millis(1500));

        if let Ok(local_addr) = socket.local_addr() {
            info!("LAN broadcast running on {local_addr}");
        }

        loop {
            let t1 = interval.tick();
            let t2 = server.stop_token.cancelled();

            let should_continue = select! {
                _ = t1 => true,
                () = t2 => false,
            };

            if !should_continue {
                break;
            }

            let motd = motd(&server.advanced_config.networking);
            let advertisement = format!("[MOTD]{motd}[/MOTD][AD]{}[/AD]", bound_addr.port());
            let _ = socket
                .send_to(advertisement.as_bytes(), BROADCAST_ADDRESS)
                .await;
        }
    }
}
