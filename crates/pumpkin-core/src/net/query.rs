use std::{
    collections::HashMap,
    ffi::{CString, NulError},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use arc_swap::ArcSwap;
use pumpkin_protocol::query::{
    CBasicStatus, CFullStatus, CHandshake, PacketType, RawQueryPacket, SHandshake, SStatusRequest,
};
use pumpkin_util::text::{TextComponent, color::NamedColor};
use pumpkin_world::CURRENT_MC_VERSION;
use rand::RngExt;
use tokio::{net::UdpSocket, sync::RwLock, time};
use tracing::{debug, error, info};

use crate::containment::contain_future;
use crate::server::Server;

pub async fn start_query_handler(server: Arc<Server>, query_addr: SocketAddr) {
    let Ok(socket) = UdpSocket::bind(query_addr).await else {
        error!("Unable to bind query UDP socket");
        return;
    };
    let socket = Arc::new(socket);

    // Challenge tokens are bound to the IP address and port
    let valid_challenge_tokens = Arc::new(RwLock::new(HashMap::new()));
    let valid_challenge_tokens_clone = valid_challenge_tokens.clone();
    // All challenge tokens ever created are expired every 30 seconds
    let expiry_stop = server.stop_token.clone();
    server.spawn_expendable("the end of the query challenges", async move {
        let mut interval = time::interval(Duration::from_secs(30));

        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = expiry_stop.cancelled() => break,
            }
            valid_challenge_tokens_clone.write().await.clear();
        }
    });

    // An answer must not wait for the plugins, so it takes their list from here.
    let plugins = Arc::new(ArcSwap::from_pointee(Vec::new()));
    let shown_plugins = plugins.clone();
    let plugin_server = server.clone();
    server.spawn_expendable("the plugins for the query", async move {
        let mut interval = time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = plugin_server.stop_token.cancelled() => break,
            }
            let server = plugin_server.clone();
            // A plugin that hangs must not keep the server from stopping.
            let active = tokio::select! {
                active = tokio::task::spawn_blocking(move || server.active_plugins()) => active,
                () = plugin_server.stop_token.cancelled() => break,
            };
            if let Ok(active) = active {
                let names = active.into_iter().map(|plugin| plugin.name).collect();
                shown_plugins.store(Arc::new(names));
            }
        }
    });

    if let Ok(local_addr) = socket.local_addr() {
        info!(
            "Server query running on port {}",
            TextComponent::text(format!("{}", local_addr.port()))
                .color_named(NamedColor::DarkBlue)
                .to_pretty_console()
        );
    }

    loop {
        let socket = socket.clone();
        let valid_challenge_tokens = valid_challenge_tokens.clone();
        let server = server.clone();
        let plugins = plugins.clone();
        let mut buf = vec![0; 1024];

        let recv_result = tokio::select! {
            result = socket.recv_from(&mut buf) => Some(result),
            () = server.stop_token.cancelled() => None,
        };

        let (length, addr) = match recv_result {
            Some(Ok(received)) => received,
            // On Windows, a client that closed its socket too early is an error here.
            Some(Err(err)) => {
                debug!("Failed to receive a query: {err}");
                time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            None => break,
        };

        buf.truncate(length);

        tokio::spawn(async move {
            let plugins = plugins.load();
            let answer = handle_packet(
                buf,
                valid_challenge_tokens,
                server,
                socket,
                addr,
                query_addr,
                &plugins,
            );
            if let Ok(Err(err)) = contain_future("a query", answer).await {
                error!("Interior 0 bytes found! Cannot encode query response! {err}");
            }
        });
    }
}

/// Until the next clean-up. Anybody can ask for one, with any sender address.
const MAX_CHALLENGES: usize = 10_000;
/// There is no documented limit for the names in an answer.
const SHOWN_PLAYERS: usize = 4;

fn some_players(server: &Server) -> Vec<CString> {
    let mut names = Vec::new();
    for world in server.worlds.load().iter() {
        let left = SHOWN_PLAYERS - names.len();
        names.extend(
            world
                .players
                .load()
                .iter()
                .take(left)
                .filter_map(|player| CString::new(player.gameprofile.name.as_str()).ok()),
        );
    }
    names
}

// Errors of packets that don't meet the format aren't returned since we won't handle them anyway
// The only errors that are thrown are because of a null terminator in a CString
// since those errors need to be corrected by server owner
#[inline]
async fn handle_packet(
    buf: Vec<u8>,
    clients: Arc<RwLock<HashMap<i32, SocketAddr>>>,
    server: Arc<Server>,
    socket: Arc<UdpSocket>,
    addr: SocketAddr,
    bound_addr: SocketAddr,
    plugins: &[String],
) -> Result<(), NulError> {
    if let Ok(mut raw_packet) = RawQueryPacket::decode(buf).await {
        match raw_packet.packet_type {
            PacketType::Handshake => {
                if let Ok(packet) = SHandshake::decode(&mut raw_packet).await {
                    let challenge_token = rand::rng().random_range(1..=i32::MAX);
                    let response = CHandshake {
                        session_id: packet.session_id,
                        challenge_token,
                    };

                    // Ignore all errors since we don't want the query handler to crash
                    // Protocol also ignores all errors and just doesn't respond
                    if let Some(encoded) = response.encode() {
                        let _ = socket.send_to(encoded.as_slice(), addr).await;
                    }

                    let mut clients = clients.write().await;
                    if clients.len() < MAX_CHALLENGES {
                        clients.insert(challenge_token, addr);
                    }
                }
            }
            PacketType::Status => {
                if let Ok(packet) = SStatusRequest::decode(&mut raw_packet).await
                    && clients
                        .read()
                        .await
                        .get(&packet.challenge_token)
                        .is_some_and(|token_bound_ip: &SocketAddr| token_bound_ip == &addr)
                {
                    if packet.is_full_request {
                        let response = CFullStatus {
                            session_id: packet.session_id,
                            hostname: CString::new(
                                server.management_hub.settings.motd.load().as_str(),
                            )?,
                            version: CString::new(CURRENT_MC_VERSION)?,
                            plugins: CString::new(plugins.join(", "))?,
                            map: CString::new(
                                server
                                    .worlds
                                    .load()
                                    .first()
                                    .map_or("world", |w| w.get_world_name()),
                            )?,
                            num_players: server.get_player_count(),
                            max_players: server.max_players() as usize,
                            host_port: bound_addr.port(),
                            host_ip: CString::new(bound_addr.ip().to_string())?,
                            players: some_players(&server),
                        };

                        if let Some(encoded) = response.encode() {
                            let _ = socket.send_to(encoded.as_slice(), addr).await;
                        }
                    } else {
                        let response = CBasicStatus {
                            session_id: packet.session_id,
                            motd: CString::new(
                                server.management_hub.settings.motd.load().as_str(),
                            )?,
                            map: CString::new(
                                server
                                    .worlds
                                    .load()
                                    .first()
                                    .map_or("world", |w| w.get_world_name()),
                            )?,
                            num_players: server.get_player_count(),
                            max_players: server.max_players() as usize,
                            host_port: bound_addr.port(),
                            host_ip: CString::new(bound_addr.ip().to_string())?,
                        };

                        if let Some(encoded) = response.encode() {
                            let _ = socket.send_to(encoded.as_slice(), addr).await;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;

    #[tokio::test(flavor = "multi_thread")]
    async fn forged_senders_cannot_fill_the_memory() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
        let address = socket.local_addr()?;
        let challenges = Arc::new(RwLock::new(HashMap::new()));
        for _ in 0..MAX_CHALLENGES + 100 {
            // Magic, handshake, session.
            let handshake = vec![0xFE, 0xFD, 9, 0, 0, 0, 1];
            handle_packet(
                handshake,
                challenges.clone(),
                server.clone(),
                socket.clone(),
                address,
                address,
                &[],
            )
            .await?;
        }
        assert_eq!(challenges.read().await.len(), MAX_CHALLENGES);
        server.stop();
        Ok(())
    }
}
