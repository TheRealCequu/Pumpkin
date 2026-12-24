pub mod auth;
pub mod dto;
pub mod handlers;
pub mod hub;
pub mod rpc;

use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use futures::{SinkExt, StreamExt};
use pumpkin_config::{
    networking::management::ManagementServerConfig,
    settings::{Actor, Change, To},
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use serde_json::Value;
use tokio::net::TcpListener;
use tracing::{debug, error, info, warn};

use crate::server::Server;
use crate::{containment::contain_future, net::contained_request};

use self::{
    auth::SecurityCheckResult,
    dto::{PlayerDto, ServerState, VersionDto},
    rpc::{RpcError, RpcRequest, RpcResponse},
};

const SECRET_SETTING: &str = "networking.management.secret";

pub struct ManagementServer;

#[derive(Clone)]
struct AppState {
    server: Arc<Server>,
    secret: String,
    allowed_origins: Arc<HashSet<String>>,
}

impl ManagementServer {
    pub async fn run(config: &ManagementServerConfig, server: Arc<Server>) {
        if !config.enabled {
            return;
        }

        let secret = if config.secret.is_empty() {
            match keep_new_secret(server.clone()).await {
                Ok(secret) => secret,
                Err(error) => {
                    error!("The management server stays off, as it has no secret: {error}");
                    return;
                }
            }
        } else {
            config.secret.clone()
        };

        let address = config.address;
        let listener = match TcpListener::bind(address).await {
            Ok(listener) => listener,
            Err(e) => {
                error!("Failed to bind management server on {address}: {e}");
                return;
            }
        };

        info!("Management server is listening on {address}");

        let allowed_origins: HashSet<String> = config
            .allowed_origins
            .iter()
            .flat_map(|s| s.split(',').map(|p| p.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();

        let state = AppState {
            server: server.clone(),
            secret,
            allowed_origins: Arc::new(allowed_origins),
        };

        // Spawn status heartbeat task
        let heartbeat_server = server.clone();
        server.spawn_expendable(
            "the management heartbeat",
            run_heartbeat_loop(heartbeat_server),
        );

        let app = Router::new()
            .route("/", get(ws_handler))
            .layer(axum::middleware::from_fn(contained_request))
            .with_state(state);

        if let Err(e) = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(server.stop_token.clone().cancelled_owned())
        .await
        {
            error!("Management server error: {e}");
        }
    }
}

/// Makes a secret and writes it into the settings file, where the owner can find it.
async fn keep_new_secret(server: Arc<Server>) -> Result<String, String> {
    let secret = ManagementServerConfig::generate_secret();
    let change = Change::new(SECRET_SETTING, To::Value(secret.clone()));
    let who = Actor {
        name: "Server".to_owned(),
        console: true,
    };
    tokio::task::spawn_blocking(move || server.change_settings(&who, &[change]))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    info!("There is a new secret for the management server in {SECRET_SETTING}");
    Ok(secret)
}

async fn run_heartbeat_loop(server: Arc<Server>) {
    let mut waited = 0;
    loop {
        tokio::select! {
            () = server.stop_token.cancelled() => break,
            () = tokio::time::sleep(Duration::from_secs(1)) => waited += 1,
        }
        // It can change at any time.
        let interval = server
            .management_hub
            .settings
            .status_heartbeat_interval
            .load(Ordering::Relaxed);
        if interval == 0 || waited < interval {
            continue;
        }
        waited = 0;

        let status = ServerState {
            started: true,
            players: server
                .get_all_players()
                .into_iter()
                .map(|p| PlayerDto::new(Some(p.gameprofile.id), Some(p.gameprofile.name.clone())))
                .collect(),
            version: VersionDto {
                name: CURRENT_MC_VERSION.to_string(),
                protocol: CURRENT_MC_VERSION.protocol_version(),
            },
        };
        server.management_hub.broadcast_status_heartbeat(&status);
    }
}

async fn ws_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    match auth::check_auth(&headers, &state.secret, &state.allowed_origins) {
        SecurityCheckResult::Denied(reason) => {
            let body = format!(r#"{{"error":"Unauthorized","message":"{reason}"}}"#);
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::CONNECTION, "close")
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::UNAUTHORIZED.into_response())
        }
        SecurityCheckResult::Allowed { token_in_sec_ws } => {
            let server = state.server.clone();
            let mut response = ws.on_upgrade(async move |socket| {
                let _ = contain_future("a management client", handle_socket(socket, server)).await;
            });
            if token_in_sec_ws {
                response.headers_mut().insert(
                    HeaderName::from_static("sec-websocket-protocol"),
                    HeaderValue::from_static("minecraft-v1"),
                );
            }
            response
        }
    }
}

async fn handle_socket(socket: WebSocket, server: Arc<Server>) {
    debug!("Management WebSocket connection opened");
    let (mut sender, mut receiver) = socket.split();
    let mut notif_rx = server.management_hub.subscribe();

    loop {
        tokio::select! {
            incoming = receiver.next() => {
                let Some(msg_res) = incoming else { break };
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(e) => {
                        debug!("Management WebSocket error: {e}");
                        break;
                    }
                };

                match msg {
                    Message::Text(text) => {
                        let text_str = text.as_str();
                        if let Some(resp_str) = handle_json_text(text_str, &server).await
                            && sender.send(Message::from(resp_str)).await.is_err() {
                                break;
                            }
                    }
                    Message::Close(_) => break,
                    Message::Ping(p) => {
                        if sender.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            notif = notif_rx.recv() => {
                match notif {
                    Ok(notif_str) => {
                        if sender.send(Message::from(notif_str)).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!("Management client lagged behind by {skipped} messages");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    debug!("Management WebSocket connection closed");
}

async fn handle_json_text(text: &str, server: &Arc<Server>) -> Option<String> {
    let parsed: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            let err = RpcResponse::error(Value::Null, RpcError::parse_error(Some(e.to_string())));
            return serde_json::to_string(&err).ok();
        }
    };

    match parsed {
        Value::Array(items) => {
            let mut responses = Vec::new();
            for item in items {
                if let Ok(req) = serde_json::from_value::<RpcRequest>(item) {
                    if let Some(resp) = handlers::dispatch(req, server).await {
                        responses.push(resp);
                    }
                } else {
                    responses.push(RpcResponse::error(
                        Value::Null,
                        RpcError::invalid_request(None),
                    ));
                }
            }
            if responses.is_empty() {
                None
            } else {
                serde_json::to_string(&responses).ok()
            }
        }
        Value::Object(_) => {
            let req: RpcRequest = match serde_json::from_value(parsed) {
                Ok(r) => r,
                Err(e) => {
                    let err = RpcResponse::error(
                        Value::Null,
                        RpcError::invalid_request(Some(e.to_string())),
                    );
                    return serde_json::to_string(&err).ok();
                }
            };
            let resp = handlers::dispatch(req, server).await?;
            serde_json::to_string(&resp).ok()
        }
        _ => {
            let err = RpcResponse::error(Value::Null, RpcError::invalid_request(None));
            serde_json::to_string(&err).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_new_secret_is_in_the_file_or_there_is_none() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = tempfile::tempdir()?;
        let server = crate::entity::ai::test_support::server(&folder).await?;
        assert!(keep_new_secret(server.clone()).await.is_err());

        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file.clone(), Vec::new());
        let secret = keep_new_secret(server).await?;
        assert!(ManagementServerConfig::is_valid_secret(&secret));
        assert!(std::fs::read_to_string(file)?.contains(&secret));
        Ok(())
    }
}
