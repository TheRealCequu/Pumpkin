use std::{
    net::IpAddr,
    str::FromStr,
    sync::{Arc, LazyLock, atomic::Ordering},
};

use pumpkin_config::{
    op::Op,
    settings::{Actor, Change, To},
    whitelist::WhitelistEntry,
};
use pumpkin_data::{
    game_rules::{GameRule, GameRuleValue},
    packet::CURRENT_MC_VERSION,
    translation,
};
use pumpkin_util::{Difficulty, GameMode, permission::PermissionLvl};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use crate::{
    command::{
        argument_types::game_profile::{known_profile, profile_by_name},
        commands::kick_non_whitelisted_players,
    },
    data::{
        SaveJSONConfiguration,
        banlist_serializer::{BannedIpEntry, BannedPlayerEntry},
    },
    entity::player::Player,
    net::{DisconnectReason, GameProfile},
    server::Server,
};

use super::{
    dto::{
        IncomingIpBanDto, IpBanDto, KickPlayerDto, OperatorDto, PlayerDto, ServerState,
        SystemMessageDto, TypedGameRule, UntypedGameRule, UserBanDto, VersionDto,
    },
    rpc::{RpcError, RpcRequest, RpcResponse, is_valid_request_id},
};

#[expect(
    clippy::expect_used,
    reason = "assets/json-rpc-api-schema.json is validated at compile/init time"
)]
static OPENRPC_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../assets/json-rpc-api-schema.json"
    ))
    .expect("assets/json-rpc-api-schema.json must be valid JSON")
});

/// Tells online players about their new level. The command tree they get depends on ops.json, so
/// this must not run while that is locked.
fn set_permission_levels(server: &Arc<Server>, levels: &[(Uuid, PermissionLvl)]) {
    let dispatcher = server.command_dispatcher.load();
    for (uuid, level) in levels {
        if let Some(player) = server.get_player_by_uuid(*uuid) {
            player.set_permission_lvl(server, *level, &dispatcher);
        }
    }
}

fn extract_param<'a>(params: Option<&'a Value>, param_name: &str) -> Result<&'a Value, RpcError> {
    match params {
        Some(Value::Object(map)) => map.get(param_name).ok_or_else(|| {
            RpcError::invalid_params(Some(format!(
                "Params passed by-name, but expected param [{param_name}] does not exist"
            )))
        }),
        Some(Value::Array(arr)) => {
            if arr.len() == 1 {
                Ok(&arr[0])
            } else {
                Err(RpcError::invalid_params(Some(
                    "Expected exactly one element in the params array".to_string(),
                )))
            }
        }
        _ => Err(RpcError::invalid_params(Some(
            "Expected params as array or named".to_string(),
        ))),
    }
}

fn check_no_params(params: Option<&Value>) -> Result<(), RpcError> {
    match params {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Array(arr)) if arr.is_empty() => Ok(()),
        _ => Err(RpcError::invalid_params(Some(
            "Expected no params, or an empty array".to_string(),
        ))),
    }
}

fn parse_param<T: for<'de> Deserialize<'de>>(
    params: Option<&Value>,
    param_name: &str,
) -> Result<T, RpcError> {
    let val = extract_param(params, param_name)?;
    serde_json::from_value(val.clone())
        .map_err(|e| RpcError::invalid_params(Some(format!("Failed to parse parameter: {e}"))))
}

/// Fills in who is meant if only one of id and name was given, so that nobody else gets on a list.
/// The lists must not be locked.
async fn complete_players(
    server: &Server,
    players: impl Iterator<Item = &mut PlayerDto>,
) -> Result<(), RpcError> {
    for player in players {
        let name = player.name.take().filter(|name| !name.is_empty());
        if let Some(id) = player.id {
            let name = name.or_else(|| known_profile(server, id).map(|profile| profile.name));
            player.name = Some(name.unwrap_or_default());
            continue;
        }
        let Some(name) = name else {
            let text = "A player needs an id or a name".to_owned();
            return Err(RpcError::invalid_params(Some(text)));
        };
        let profile = profile_by_name(server, &name)
            .await
            .map_err(|text| RpcError::invalid_params(Some(text)))?;
        player.id = Some(profile.id);
        player.name = Some(profile.name);
    }
    Ok(())
}

/// When a ban ends. A text that can't be read must not become a ban without an end.
fn parse_end(text: Option<&str>) -> Result<Option<OffsetDateTime>, RpcError> {
    text.map(|text| {
        OffsetDateTime::parse(text, &Rfc3339).map_err(|error| {
            RpcError::invalid_params(Some(format!("Can't read the time {text}: {error}")))
        })
    })
    .transpose()
}

fn parse_address(text: &str) -> Result<IpAddr, RpcError> {
    text.parse::<IpAddr>()
        .map(|ip| ip.to_canonical())
        .map_err(|_| RpcError::invalid_params(Some(format!("{text} is no IP address"))))
}

/// The address of a player who is online.
fn address_of(server: &Server, player: Option<&PlayerDto>) -> Result<IpAddr, RpcError> {
    let player = player.and_then(|wanted| {
        server.get_all_players().into_iter().find(|player| {
            let profile = &player.gameprofile;
            wanted.id == Some(profile.id) || wanted.name.as_ref() == Some(&profile.name)
        })
    });
    player
        .map(|player| player.client.address().ip())
        .ok_or_else(|| {
            let text = "A ban needs an address or a player who is online".to_owned();
            RpcError::invalid_params(Some(text))
        })
}

/// Whether `player` means this entry of a list. Without an id that can be several, because a name
/// can have a new owner.
fn is_player(player: &PlayerDto, id: Uuid, name: &str) -> bool {
    player.id.map_or_else(
        || {
            let wanted = player.name.as_ref();
            wanted.is_some_and(|wanted| wanted.eq_ignore_ascii_case(name))
        },
        |wanted| wanted == id,
    )
}

const fn u8_to_permission_lvl(lvl: u8) -> PermissionLvl {
    match lvl {
        0 => PermissionLvl::Zero,
        1 => PermissionLvl::One,
        2 => PermissionLvl::Two,
        3 => PermissionLvl::Three,
        _ => PermissionLvl::Four,
    }
}

pub async fn dispatch(request: RpcRequest, server: &Arc<Server>) -> Option<RpcResponse> {
    let id = request.id.clone();
    if let Some(ref req_id) = id
        && !is_valid_request_id(req_id)
    {
        return Some(RpcResponse::error(
            Value::Null,
            RpcError::invalid_request(Some(
                "Invalid request id - only String, Number and NULL supported".to_string(),
            )),
        ));
    }

    let Some(raw_method) = request.method else {
        return id.map(|req_id| {
            RpcResponse::error(
                req_id,
                RpcError::invalid_request(Some("Missing method name".to_string())),
            )
        });
    };

    let method = normalize_method(&raw_method);
    let result = execute_method(&method, request.params.as_ref(), server).await;

    id.map(|req_id| match result {
        Ok(val) => RpcResponse::success(req_id, val),
        Err(err) => RpcResponse::error(req_id, err),
    })
}

fn normalize_method(method: &str) -> String {
    if method == "rpc.discover" || method.contains(':') {
        method.to_string()
    } else {
        format!("minecraft:{method}")
    }
}

#[expect(clippy::too_many_lines)]
async fn execute_method(
    method: &str,
    params: Option<&Value>,
    server: &Arc<Server>,
) -> Result<Value, RpcError> {
    match method {
        "rpc.discover" => {
            check_no_params(params)?;
            Ok(OPENRPC_SCHEMA.clone())
        }

        // ==========================================
        // Allowlist
        // ==========================================
        "minecraft:allowlist" => {
            check_no_params(params)?;
            let list = get_allowlist(server);
            Ok(serde_json::to_value(list).unwrap_or(Value::Null))
        }
        "minecraft:allowlist/add" => {
            let mut to_add: Vec<PlayerDto> = parse_param(params, "add")?;
            complete_players(server, to_add.iter_mut()).await?;
            {
                let mut whitelist_guard = server
                    .data
                    .whitelist_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for p in &to_add {
                    let Some(uuid) = p.id else { continue };
                    let name = p.name.clone().unwrap_or_default();
                    if !whitelist_guard.whitelist.iter().any(|e| e.uuid == uuid) {
                        whitelist_guard
                            .whitelist
                            .push(WhitelistEntry::new(uuid, name));
                        server.management_hub.broadcast_player_added_to_allowlist(p);
                    }
                }
                whitelist_guard.save();
            };
            Ok(serde_json::to_value(get_allowlist(server)).unwrap_or(Value::Null))
        }
        "minecraft:allowlist/remove" => {
            let to_remove: Vec<PlayerDto> = parse_param(params, "remove")?;
            {
                let mut whitelist_guard = server
                    .data
                    .whitelist_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for p in &to_remove {
                    let is_meant = |e: &mut WhitelistEntry| is_player(p, e.uuid, &e.name);
                    for entry in whitelist_guard.whitelist.extract_if(.., is_meant) {
                        let dto = PlayerDto::new(Some(entry.uuid), Some(entry.name));
                        server
                            .management_hub
                            .broadcast_player_removed_from_allowlist(&dto);
                    }
                }
                whitelist_guard.save();
            };
            kick_non_whitelisted_players(server);
            Ok(serde_json::to_value(get_allowlist(server)).unwrap_or(Value::Null))
        }
        "minecraft:allowlist/clear" => {
            check_no_params(params)?;
            {
                let mut whitelist_guard = server
                    .data
                    .whitelist_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for entry in whitelist_guard.whitelist.drain(..) {
                    let dto = PlayerDto::new(Some(entry.uuid), Some(entry.name));
                    server
                        .management_hub
                        .broadcast_player_removed_from_allowlist(&dto);
                }
                whitelist_guard.save();
            };
            kick_non_whitelisted_players(server);
            Ok(json!([]))
        }
        "minecraft:allowlist/set" => {
            let mut new_list: Vec<PlayerDto> = parse_param(params, "players")?;
            complete_players(server, new_list.iter_mut()).await?;
            {
                let mut whitelist_guard = server
                    .data
                    .whitelist_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);

                for old in &whitelist_guard.whitelist {
                    if !new_list
                        .iter()
                        .any(|n| n.id.is_some_and(|id| id == old.uuid))
                    {
                        let dto = PlayerDto::new(Some(old.uuid), Some(old.name.clone()));
                        server
                            .management_hub
                            .broadcast_player_removed_from_allowlist(&dto);
                    }
                }

                let mut final_entries: Vec<WhitelistEntry> = Vec::new();
                for p in &new_list {
                    let Some(uuid) = p.id else { continue };
                    let name = p.name.clone().unwrap_or_default();
                    if !whitelist_guard.whitelist.iter().any(|e| e.uuid == uuid) {
                        server.management_hub.broadcast_player_added_to_allowlist(p);
                    }
                    final_entries.retain(|e| e.uuid != uuid);
                    final_entries.push(WhitelistEntry::new(uuid, name));
                }

                whitelist_guard.whitelist = final_entries;
                whitelist_guard.save();
            };
            kick_non_whitelisted_players(server);
            Ok(serde_json::to_value(get_allowlist(server)).unwrap_or(Value::Null))
        }

        // ==========================================
        // Bans
        // ==========================================
        "minecraft:bans" => {
            check_no_params(params)?;
            Ok(serde_json::to_value(get_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:bans/add" => {
            let mut add_bans: Vec<UserBanDto> = parse_param(params, "add")?;
            let ends = add_bans
                .iter()
                .map(|ban| parse_end(ban.expires.as_deref()))
                .collect::<Result<Vec<_>, _>>()?;
            complete_players(server, add_bans.iter_mut().map(|ban| &mut ban.player)).await?;
            let mut kicked = Vec::new();
            {
                let mut ban_guard = server
                    .data
                    .banned_player_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for (ban, expires) in add_bans.iter().zip(&ends) {
                    let Some(uuid) = ban.player.id else { continue };
                    let name = ban.player.name.clone().unwrap_or_default();
                    let profile = GameProfile {
                        id: uuid,
                        name,
                        properties: arc_swap::ArcSwap::from_pointee(Vec::new()),
                        profile_actions: None,
                    };
                    let entry = BannedPlayerEntry::new(
                        &profile,
                        ban.source
                            .clone()
                            .unwrap_or_else(|| "Management server".to_string()),
                        *expires,
                        ban.reason.clone().unwrap_or_default(),
                    );
                    ban_guard.banned_players.retain(|b| b.uuid != uuid);
                    ban_guard.banned_players.push(entry);
                    server.management_hub.broadcast_player_banned(ban);

                    kicked.extend(
                        server
                            .get_all_players()
                            .into_iter()
                            .filter(|player| player.gameprofile.id == uuid),
                    );
                }
                ban_guard.save();
            };
            kick_banned(
                &kicked,
                &pumpkin_macros::translate_cross!(
                    translation::java::MULTIPLAYER_DISCONNECT_BANNED,
                    translation::bedrock::DISCONNECT_KICKED
                ),
            );
            Ok(serde_json::to_value(get_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:bans/remove" => {
            let to_remove: Vec<PlayerDto> = parse_param(params, "remove")?;
            {
                let mut ban_guard = server
                    .data
                    .banned_player_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for p in &to_remove {
                    let is_meant = |b: &mut BannedPlayerEntry| is_player(p, b.uuid, &b.name);
                    for entry in ban_guard.banned_players.extract_if(.., is_meant) {
                        let dto = PlayerDto::new(Some(entry.uuid), Some(entry.name));
                        server.management_hub.broadcast_player_unbanned(&dto);
                    }
                }
                ban_guard.save();
            };
            Ok(serde_json::to_value(get_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:bans/clear" => {
            check_no_params(params)?;
            {
                let mut ban_guard = server
                    .data
                    .banned_player_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for b in ban_guard.banned_players.drain(..) {
                    let dto = PlayerDto::new(Some(b.uuid), Some(b.name));
                    server.management_hub.broadcast_player_unbanned(&dto);
                }
                ban_guard.save();
            };
            Ok(json!([]))
        }
        "minecraft:bans/set" => {
            let mut new_bans: Vec<UserBanDto> = parse_param(params, "bans")?;
            let ends = new_bans
                .iter()
                .map(|ban| parse_end(ban.expires.as_deref()))
                .collect::<Result<Vec<_>, _>>()?;
            complete_players(server, new_bans.iter_mut().map(|ban| &mut ban.player)).await?;
            let mut kicked = Vec::new();
            {
                let mut ban_guard = server
                    .data
                    .banned_player_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);

                for old in &ban_guard.banned_players {
                    if !new_bans
                        .iter()
                        .any(|n| n.player.id.is_some_and(|id| id == old.uuid))
                    {
                        let dto = PlayerDto::new(Some(old.uuid), Some(old.name.clone()));
                        server.management_hub.broadcast_player_unbanned(&dto);
                    }
                }

                let mut final_bans: Vec<BannedPlayerEntry> = Vec::new();
                for (ban, expires) in new_bans.iter().zip(&ends) {
                    let Some(uuid) = ban.player.id else { continue };
                    let name = ban.player.name.clone().unwrap_or_default();
                    let profile = GameProfile {
                        id: uuid,
                        name,
                        properties: arc_swap::ArcSwap::from_pointee(Vec::new()),
                        profile_actions: None,
                    };
                    final_bans.retain(|b| b.uuid != uuid);
                    final_bans.push(BannedPlayerEntry::new(
                        &profile,
                        ban.source
                            .clone()
                            .unwrap_or_else(|| "Management server".to_string()),
                        *expires,
                        ban.reason.clone().unwrap_or_default(),
                    ));
                    if !ban_guard.banned_players.iter().any(|b| b.uuid == uuid) {
                        server.management_hub.broadcast_player_banned(ban);
                        kicked.extend(
                            server
                                .get_all_players()
                                .into_iter()
                                .filter(|player| player.gameprofile.id == uuid),
                        );
                    }
                }

                ban_guard.banned_players = final_bans;
                ban_guard.save();
            };
            kick_banned(
                &kicked,
                &pumpkin_macros::translate_cross!(
                    translation::java::MULTIPLAYER_DISCONNECT_BANNED,
                    translation::bedrock::DISCONNECT_KICKED
                ),
            );
            Ok(serde_json::to_value(get_bans(server)).unwrap_or(Value::Null))
        }

        // ==========================================
        // IP Bans
        // ==========================================
        "minecraft:ip_bans" => {
            check_no_params(params)?;
            Ok(serde_json::to_value(get_ip_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:ip_bans/add" => {
            let add_bans: Vec<IncomingIpBanDto> = parse_param(params, "add")?;
            // Before anything changes.
            let parsed = add_bans
                .iter()
                .map(|ban| {
                    let ip = match (&ban.ip, &ban.player) {
                        (Some(ip), _) => parse_address(ip)?,
                        (None, player) => address_of(server, player.as_ref())?,
                    };
                    Ok((ip, parse_end(ban.expires.as_deref())?))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut kicked = Vec::new();
            {
                let mut ip_ban_guard = server
                    .data
                    .banned_ip_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for (ban, (ip, expires)) in add_bans.iter().zip(&parsed) {
                    let ip = *ip;
                    let entry = BannedIpEntry::new(
                        ip,
                        ban.source
                            .clone()
                            .unwrap_or_else(|| "Management server".to_string()),
                        *expires,
                        ban.reason.clone().unwrap_or_default(),
                    );
                    ip_ban_guard.banned_ips.retain(|b| b.ip != ip);
                    ip_ban_guard.banned_ips.push(entry);

                    let dto = IpBanDto {
                        ip: Some(ip.to_string()),
                        reason: ban.reason.clone(),
                        source: ban.source.clone(),
                        expires: ban.expires.clone(),
                    };
                    server.management_hub.broadcast_ip_banned(&dto);

                    kicked.extend(
                        server
                            .get_all_players()
                            .into_iter()
                            .filter(|player| player.client.address().ip() == ip),
                    );
                }
                ip_ban_guard.save();
            };
            kick_banned(
                &kicked,
                &pumpkin_macros::translate_cross!(
                    translation::java::MULTIPLAYER_DISCONNECT_BANNED_IP_REASON,
                    translation::bedrock::DISCONNECT_KICKED
                ),
            );
            Ok(serde_json::to_value(get_ip_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:ip_bans/remove" => {
            let ips: Vec<String> = parse_param(params, "ip")?;
            {
                let mut ip_ban_guard = server
                    .data
                    .banned_ip_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for ip_str in &ips {
                    if let Ok(ip) = ip_str.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
                        ip_ban_guard.banned_ips.retain(|b| b.ip != ip);
                        server.management_hub.broadcast_ip_unbanned(ip_str);
                    }
                }
                ip_ban_guard.save();
            };
            Ok(serde_json::to_value(get_ip_bans(server)).unwrap_or(Value::Null))
        }
        "minecraft:ip_bans/clear" => {
            check_no_params(params)?;
            {
                let mut ip_ban_guard = server
                    .data
                    .banned_ip_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for b in ip_ban_guard.banned_ips.drain(..) {
                    server
                        .management_hub
                        .broadcast_ip_unbanned(&b.ip.to_string());
                }
                ip_ban_guard.save();
            };
            Ok(json!([]))
        }
        "minecraft:ip_bans/set" => {
            let new_bans: Vec<IpBanDto> = parse_param(params, "banlist")?;
            // Before anything changes.
            let parsed = new_bans
                .iter()
                .map(|ban| {
                    let ip = parse_address(ban.ip.as_deref().unwrap_or_default())?;
                    Ok((ip, parse_end(ban.expires.as_deref())?))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut kicked = Vec::new();
            {
                let mut ip_ban_guard = server
                    .data
                    .banned_ip_list
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);

                for old in &ip_ban_guard.banned_ips {
                    if !parsed.iter().any(|(ip, _)| *ip == old.ip) {
                        server
                            .management_hub
                            .broadcast_ip_unbanned(&old.ip.to_string());
                    }
                }

                let mut final_bans: Vec<BannedIpEntry> = Vec::new();
                for (ban, (ip, expires)) in new_bans.iter().zip(&parsed) {
                    let ip = *ip;
                    final_bans.retain(|b| b.ip != ip);
                    final_bans.push(BannedIpEntry::new(
                        ip,
                        ban.source
                            .clone()
                            .unwrap_or_else(|| "Management server".to_string()),
                        *expires,
                        ban.reason.clone().unwrap_or_default(),
                    ));
                    if !ip_ban_guard.banned_ips.iter().any(|b| b.ip == ip) {
                        server.management_hub.broadcast_ip_banned(ban);
                        kicked.extend(
                            server
                                .get_all_players()
                                .into_iter()
                                .filter(|player| player.client.address().ip() == ip),
                        );
                    }
                }

                ip_ban_guard.banned_ips = final_bans;
                ip_ban_guard.save();
            };
            kick_banned(
                &kicked,
                &pumpkin_macros::translate_cross!(
                    translation::java::MULTIPLAYER_DISCONNECT_BANNED_IP_REASON,
                    translation::bedrock::DISCONNECT_KICKED
                ),
            );
            Ok(serde_json::to_value(get_ip_bans(server)).unwrap_or(Value::Null))
        }

        // ==========================================
        // Players
        // ==========================================
        "minecraft:players" => {
            check_no_params(params)?;
            let players: Vec<PlayerDto> = server
                .get_all_players()
                .into_iter()
                .map(|p| PlayerDto::new(Some(p.gameprofile.id), Some(p.gameprofile.name.clone())))
                .collect();
            Ok(serde_json::to_value(players).unwrap_or(Value::Null))
        }
        "minecraft:players/kick" => {
            let kick_requests: Vec<KickPlayerDto> = parse_param(params, "kick")?;
            let mut kicked = Vec::new();
            for req in kick_requests {
                let target = server.get_all_players().into_iter().find(|p| {
                    req.player.id.is_some_and(|id| id == p.gameprofile.id)
                        || req
                            .player
                            .name
                            .as_ref()
                            .is_some_and(|name| name == &p.gameprofile.name)
                });
                if let Some(player) = target {
                    let message = req.message.as_ref().map_or_else(
                        || {
                            pumpkin_macros::translate_cross!(
                                translation::java::MULTIPLAYER_DISCONNECT_KICKED,
                                translation::bedrock::DISCONNECT_KICKED
                            )
                        },
                        super::dto::MessageDto::to_text_component,
                    );
                    player.kick(DisconnectReason::Kicked, &message);
                    kicked.push(req.player);
                }
            }
            Ok(serde_json::to_value(kicked).unwrap_or(Value::Null))
        }

        // ==========================================
        // Operators
        // ==========================================
        "minecraft:operators" => {
            check_no_params(params)?;
            Ok(serde_json::to_value(get_operators(server)).unwrap_or(Value::Null))
        }
        "minecraft:operators/add" => {
            let mut add_ops: Vec<OperatorDto> = parse_param(params, "add")?;
            complete_players(server, add_ops.iter_mut().map(|op| &mut op.player)).await?;
            let mut levels = Vec::new();
            {
                let mut op_guard = server
                    .data
                    .operator_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for op in &add_ops {
                    let Some(uuid) = op.player.id else { continue };
                    let name = op.player.name.clone().unwrap_or_default();
                    let level = op
                        .permission_level
                        .map_or(PermissionLvl::Four, u8_to_permission_lvl);
                    let bypass = op.bypasses_player_limit.unwrap_or(false);
                    op_guard.ops.retain(|o| o.uuid != uuid);
                    op_guard.ops.push(Op::new(uuid, name, level, bypass));
                    server.management_hub.broadcast_player_oped(op);

                    levels.push((uuid, level));
                }
                op_guard.save();
            };
            set_permission_levels(server, &levels);
            Ok(serde_json::to_value(get_operators(server)).unwrap_or(Value::Null))
        }
        "minecraft:operators/remove" => {
            let to_remove: Vec<PlayerDto> = parse_param(params, "remove")?;
            let mut levels = Vec::new();
            {
                let mut op_guard = server
                    .data
                    .operator_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for p in &to_remove {
                    let is_meant = |o: &mut Op| is_player(p, o.uuid, &o.name);
                    for removed in op_guard.ops.extract_if(.., is_meant) {
                        let dto = OperatorDto {
                            player: PlayerDto::new(Some(removed.uuid), Some(removed.name)),
                            permission_level: Some(removed.level as u8),
                            bypasses_player_limit: Some(removed.bypasses_player_limit),
                        };
                        server.management_hub.broadcast_player_deoped(&dto);

                        levels.push((removed.uuid, PermissionLvl::Zero));
                    }
                }
                op_guard.save();
            };
            set_permission_levels(server, &levels);
            Ok(serde_json::to_value(get_operators(server)).unwrap_or(Value::Null))
        }
        "minecraft:operators/clear" => {
            check_no_params(params)?;
            let mut levels = Vec::new();
            {
                let mut op_guard = server
                    .data
                    .operator_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for removed in op_guard.ops.drain(..) {
                    let dto = OperatorDto {
                        player: PlayerDto::new(Some(removed.uuid), Some(removed.name)),
                        permission_level: Some(removed.level as u8),
                        bypasses_player_limit: Some(removed.bypasses_player_limit),
                    };
                    server.management_hub.broadcast_player_deoped(&dto);

                    levels.push((removed.uuid, PermissionLvl::Zero));
                }
                op_guard.save();
            };
            set_permission_levels(server, &levels);
            Ok(json!([]))
        }
        "minecraft:operators/set" => {
            let mut new_ops: Vec<OperatorDto> = parse_param(params, "operators")?;
            complete_players(server, new_ops.iter_mut().map(|op| &mut op.player)).await?;
            let mut levels = Vec::new();
            {
                let mut op_guard = server
                    .data
                    .operator_config
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);

                for old in &op_guard.ops {
                    if !new_ops
                        .iter()
                        .any(|n| n.player.id.is_some_and(|id| id == old.uuid))
                    {
                        let dto = OperatorDto {
                            player: PlayerDto::new(Some(old.uuid), Some(old.name.clone())),
                            permission_level: Some(old.level as u8),
                            bypasses_player_limit: Some(old.bypasses_player_limit),
                        };
                        server.management_hub.broadcast_player_deoped(&dto);
                        levels.push((old.uuid, PermissionLvl::Zero));
                    }
                }

                let mut final_ops: Vec<Op> = Vec::new();
                for op in &new_ops {
                    let Some(uuid) = op.player.id else { continue };
                    let name = op.player.name.clone().unwrap_or_default();
                    let level = op
                        .permission_level
                        .map_or(PermissionLvl::Four, u8_to_permission_lvl);
                    let bypass = op.bypasses_player_limit.unwrap_or(false);
                    final_ops.retain(|o| o.uuid != uuid);
                    final_ops.push(Op::new(uuid, name, level, bypass));

                    if !op_guard.ops.iter().any(|o| o.uuid == uuid) {
                        server.management_hub.broadcast_player_oped(op);
                    }
                    levels.push((uuid, level));
                }

                op_guard.ops = final_ops;
                op_guard.save();
            };
            set_permission_levels(server, &levels);
            Ok(serde_json::to_value(get_operators(server)).unwrap_or(Value::Null))
        }

        // ==========================================
        // Server State
        // ==========================================
        "minecraft:server/status" => {
            check_no_params(params)?;
            let state = ServerState {
                started: true,
                players: server
                    .get_all_players()
                    .into_iter()
                    .map(|p| {
                        PlayerDto::new(Some(p.gameprofile.id), Some(p.gameprofile.name.clone()))
                    })
                    .collect(),
                version: VersionDto {
                    name: CURRENT_MC_VERSION.to_string(),
                    protocol: CURRENT_MC_VERSION.protocol_version(),
                },
            };
            Ok(serde_json::to_value(state).unwrap_or(Value::Null))
        }
        "minecraft:server/save" => {
            let _flush: bool = parse_param(params, "flush")?;
            server
                .save_all()
                .await
                .map_err(|err| RpcError::internal_error(Some(err)))?;
            Ok(json!(true))
        }
        "minecraft:server/stop" => {
            check_no_params(params)?;
            server.management_hub.broadcast_server_stopping();
            server.stop();
            Ok(json!(true))
        }
        "minecraft:server/system_message" => {
            let sys_msg: SystemMessageDto = parse_param(params, "message")?;
            let component = sys_msg.message.to_text_component();
            let overlay = sys_msg.overlay;
            if let Some(ref receivers) = sys_msg.receiving_players {
                if receivers.is_empty() {
                    return Ok(json!(false));
                }
                for player_dto in receivers {
                    let target = server.get_all_players().into_iter().find(|p| {
                        player_dto.id.is_some_and(|id| id == p.gameprofile.id)
                            || player_dto
                                .name
                                .as_ref()
                                .is_some_and(|name| name == &p.gameprofile.name)
                    });
                    if let Some(player) = target {
                        player.send_text(&component, overlay);
                    }
                }
            } else {
                for player in server.get_all_players() {
                    player.send_text(&component, overlay);
                }
            }
            Ok(json!(true))
        }

        // ==========================================
        // Server Settings
        // ==========================================
        "minecraft:serversettings/autosave" => {
            check_no_params(params)?;
            let worlds = server.worlds.load();
            Ok(json!(worlds.iter().all(|world| world.level.has_autosave())))
        }
        "minecraft:serversettings/autosave/set" => {
            let enable: bool = parse_param(params, "enable")?;
            for world in server.worlds.load().iter() {
                world.level.set_autosave(enable);
            }
            Ok(json!(enable))
        }

        "minecraft:serversettings/difficulty" => {
            check_no_params(params)?;
            Ok(json!(server.level_info.load().difficulty.name()))
        }
        "minecraft:serversettings/difficulty/set" => {
            let name: String = parse_param(params, "difficulty")?;
            let difficulty = Difficulty::from_str(&name.to_lowercase()).map_err(|_| {
                RpcError::invalid_params(Some(format!("Invalid difficulty: {name}")))
            })?;
            server.set_difficulty(difficulty, true);
            Ok(json!(server.level_info.load().difficulty.name()))
        }

        "minecraft:serversettings/enforce_allowlist" => {
            check_no_params(params)?;
            Ok(json!(
                server
                    .management_hub
                    .settings
                    .enforce_allowlist
                    .load(Ordering::Relaxed)
            ))
        }
        "minecraft:serversettings/enforce_allowlist/set" => {
            let value: bool = parse_param(params, "enforce")?;
            change_setting(server, "enforce_whitelist", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/use_allowlist" => {
            check_no_params(params)?;
            Ok(json!(server.white_list.load(Ordering::Relaxed)))
        }
        "minecraft:serversettings/use_allowlist/set" => {
            let value: bool = parse_param(params, "use")?;
            change_setting(server, "white_list", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/max_players" => {
            check_no_params(params)?;
            Ok(json!(
                server
                    .management_hub
                    .settings
                    .max_players
                    .load(Ordering::Relaxed)
            ))
        }
        "minecraft:serversettings/max_players/set" => {
            let value: u32 = parse_param(params, "max")?;
            change_setting(server, "networking.java.max_players", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/player_idle_timeout" => {
            check_no_params(params)?;
            Ok(json!(server.player_idle_timeout.load(Ordering::Relaxed)))
        }
        "minecraft:serversettings/player_idle_timeout/set" => {
            let value: i32 = parse_param(params, "seconds")?;
            change_setting(server, "player_idle_timeout", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/allow_flight" => {
            check_no_params(params)?;
            Ok(json!(
                server
                    .management_hub
                    .settings
                    .allow_flight
                    .load(Ordering::Relaxed)
            ))
        }
        "minecraft:serversettings/allow_flight/set" => {
            let value: bool = parse_param(params, "allow")?;
            change_setting(server, "allow_flight", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/motd" => {
            check_no_params(params)?;
            Ok(json!(server.management_hub.settings.motd.load().as_str()))
        }
        "minecraft:serversettings/motd/set" => {
            let value: String = parse_param(params, "message")?;
            change_setting(server, "networking.java.motd", value.clone()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/spawn_protection_radius" => {
            check_no_params(params)?;
            Ok(json!(server.basic_config.spawn_protection))
        }
        "minecraft:serversettings/spawn_protection_radius/set" => {
            let value: u32 = parse_param(params, "radius")?;
            change_setting(server, "spawn_protection", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/force_game_mode" => {
            check_no_params(params)?;
            Ok(json!(server.basic_config.force_gamemode))
        }
        "minecraft:serversettings/force_game_mode/set" => {
            let value: bool = parse_param(params, "force")?;
            change_setting(server, "force_gamemode", value.to_string()).await?;
            force_game_mode(server);
            Ok(json!(value))
        }

        "minecraft:serversettings/game_mode" => {
            check_no_params(params)?;
            Ok(json!(default_game_mode(server).name()))
        }
        "minecraft:serversettings/game_mode/set" => {
            let name: String = parse_param(params, "mode")?;
            let mode = GameMode::from_str(&name.to_lowercase()).map_err(|_| {
                RpcError::invalid_params(Some(format!("Invalid game mode: {name}")))
            })?;
            change_setting(server, "default_gamemode", format!("{mode:?}")).await?;
            force_game_mode(server);
            Ok(json!(mode.name()))
        }

        "minecraft:serversettings/view_distance" => {
            check_no_params(params)?;
            Ok(json!(server.advanced_config.networking.java.view_distance))
        }
        "minecraft:serversettings/view_distance/set" => {
            let value: u32 = parse_param(params, "distance")?;
            change_setting(server, "networking.java.view_distance", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/simulation_distance" => {
            check_no_params(params)?;
            Ok(json!(
                server.advanced_config.networking.java.simulation_distance
            ))
        }
        "minecraft:serversettings/simulation_distance/set" => {
            let value: u32 = parse_param(params, "distance")?;
            change_setting(
                server,
                "networking.java.simulation_distance",
                value.to_string(),
            )
            .await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/accept_transfers" => {
            check_no_params(params)?;
            Ok(json!(server.basic_config.accepts_transfers))
        }
        "minecraft:serversettings/accept_transfers/set" => {
            let value: bool = parse_param(params, "accept")?;
            change_setting(server, "accepts_transfers", value.to_string()).await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/status_heartbeat_interval" => {
            check_no_params(params)?;
            Ok(json!(
                server
                    .management_hub
                    .settings
                    .status_heartbeat_interval
                    .load(Ordering::Relaxed)
            ))
        }
        "minecraft:serversettings/status_heartbeat_interval/set" => {
            let value: u32 = parse_param(params, "seconds")?;
            change_setting(
                server,
                "networking.management.status_heartbeat_interval",
                value.to_string(),
            )
            .await?;
            Ok(json!(value))
        }

        "minecraft:serversettings/operator_user_permission_level" => {
            check_no_params(params)?;
            Ok(json!(server.basic_config.op_permission_level))
        }
        "minecraft:serversettings/operator_user_permission_level/set" => {
            let value: u8 = parse_param(params, "level")?;
            change_setting(server, "op_permission_level", value.to_string()).await?;
            Ok(json!(value))
        }

        // The schema of vanilla has these, but nothing here would follow them.
        "minecraft:serversettings/pause_when_empty_seconds"
        | "minecraft:serversettings/pause_when_empty_seconds/set"
        | "minecraft:serversettings/hide_online_players"
        | "minecraft:serversettings/hide_online_players/set"
        | "minecraft:serversettings/status_replies"
        | "minecraft:serversettings/status_replies/set"
        | "minecraft:serversettings/entity_broadcast_range"
        | "minecraft:serversettings/entity_broadcast_range/set" => Err(RpcError::method_not_found(
            Some("This server has no such setting".to_owned()),
        )),

        // ==========================================
        // Gamerules
        // ==========================================
        "minecraft:gamerules" => {
            check_no_params(params)?;
            let rules = get_gamerules(server);
            Ok(serde_json::to_value(rules).unwrap_or(Value::Null))
        }
        "minecraft:gamerules/update" => {
            let update: UntypedGameRule = parse_param(params, "gamerule")?;
            let level_data = server.level_info.load();
            let Some(rule) = GameRule::all()
                .iter()
                .find(|r| r.to_string() == update.key && level_data.is_game_rule_enabled(r))
            else {
                return Err(RpcError::invalid_params(Some(format!(
                    "Unknown gamerule: {}",
                    update.key
                ))));
            };

            let typed = update_gamerule(server, rule, &update.value)?;
            server.management_hub.broadcast_gamerule_changed(&typed);
            Ok(serde_json::to_value(typed).unwrap_or(Value::Null))
        }

        unknown => Err(RpcError::method_not_found(Some(format!(
            "Method not found: {unknown}"
        )))),
    }
}

/// Changes a setting in the running server and in its file, like the console would.
async fn change_setting(
    server: &Arc<Server>,
    path: &'static str,
    value: String,
) -> Result<(), RpcError> {
    let server = server.clone();
    let change = Change::new(path, To::Value(value));
    let who = Actor {
        name: "Management server".to_owned(),
        console: true,
    };
    tokio::task::spawn_blocking(move || server.change_settings(&who, &[change]))
        .await
        .map_err(|error| RpcError::internal_error(Some(error.to_string())))?
        .map_err(|error| RpcError::internal_error(Some(error.to_string())))?;
    Ok(())
}

fn default_game_mode(server: &Server) -> GameMode {
    let default = server.defaultgamemode.lock();
    default
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .gamemode
}

/// `MinecraftServer.enforceGameTypeForPlayers`
fn force_game_mode(server: &Server) {
    if !server.basic_config.force_gamemode {
        return;
    }
    let mode = default_game_mode(server);
    for player in server.get_all_players() {
        let this = player.clone();
        player.run_in_tick(move |_| {
            this.set_gamemode(mode);
        });
    }
}

fn kick_banned(players: &[Arc<Player>], reason: &pumpkin_util::text::TextComponent) {
    for player in players {
        player.kick(DisconnectReason::Kicked, reason);
    }
}

fn get_allowlist(server: &Server) -> Vec<PlayerDto> {
    let guard = server
        .data
        .whitelist_config
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .whitelist
        .iter()
        .map(|e| PlayerDto::new(Some(e.uuid), Some(e.name.clone())))
        .collect()
}

fn get_bans(server: &Server) -> Vec<UserBanDto> {
    let guard = server
        .data
        .banned_player_list
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .banned_players
        .iter()
        .map(|b| UserBanDto {
            player: PlayerDto::new(Some(b.uuid), Some(b.name.clone())),
            reason: if b.reason.is_empty() {
                None
            } else {
                Some(b.reason.clone())
            },
            source: if b.source.is_empty() {
                None
            } else {
                Some(b.source.clone())
            },
            expires: b.expires.and_then(|exp| {
                exp.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            }),
        })
        .collect()
}

fn get_ip_bans(server: &Server) -> Vec<IpBanDto> {
    let guard = server
        .data
        .banned_ip_list
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .banned_ips
        .iter()
        .map(|b| IpBanDto {
            ip: Some(b.ip.to_string()),
            reason: if b.reason.is_empty() {
                None
            } else {
                Some(b.reason.clone())
            },
            source: if b.source.is_empty() {
                None
            } else {
                Some(b.source.clone())
            },
            expires: b.expires.and_then(|exp| {
                exp.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            }),
        })
        .collect()
}

fn get_operators(server: &Server) -> Vec<OperatorDto> {
    let guard = server
        .data
        .operator_config
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .ops
        .iter()
        .map(|o| OperatorDto {
            player: PlayerDto::new(Some(o.uuid), Some(o.name.clone())),
            permission_level: Some(o.level as u8),
            bypasses_player_limit: Some(o.bypasses_player_limit),
        })
        .collect()
}

fn get_gamerules(server: &Server) -> Vec<TypedGameRule> {
    let level_data = server.level_info.load();
    let mut rules = Vec::new();
    for rule in GameRule::all() {
        if !level_data.is_game_rule_enabled(rule) {
            continue;
        }
        match level_data.game_rules.get(rule) {
            GameRuleValue::Int(v) => {
                rules.push(TypedGameRule {
                    key: rule.to_string(),
                    type_name: "integer".to_string(),
                    value: json!(v),
                });
            }
            GameRuleValue::Bool(v) => {
                rules.push(TypedGameRule {
                    key: rule.to_string(),
                    type_name: "boolean".to_string(),
                    value: json!(v),
                });
            }
        }
    }
    rules
}

fn update_gamerule(
    server: &Server,
    rule: &GameRule,
    value: &Value,
) -> Result<TypedGameRule, RpcError> {
    let level_data = server.level_info.load();
    match level_data.game_rules.get(rule) {
        GameRuleValue::Int(_) => {
            let int_val = value
                .as_i64()
                .or_else(|| value.as_str().and_then(|s| s.parse::<i64>().ok()))
                .ok_or_else(|| {
                    RpcError::invalid_params(Some(format!(
                        "Stated type mismatches with actual type of gamerule \"{rule}\""
                    )))
                })?;
            let applied = server
                .worlds
                .load()
                .iter()
                .all(|world| world.set_game_rule(rule, GameRuleValue::Int(int_val)));
            if !applied {
                return Err(RpcError::invalid_params(Some(format!(
                    "Value {int_val} is out of range for gamerule \"{rule}\""
                ))));
            }
            Ok(TypedGameRule {
                key: rule.to_string(),
                type_name: "integer".to_string(),
                value: json!(int_val),
            })
        }
        GameRuleValue::Bool(_) => {
            let bool_val = value
                .as_bool()
                .or_else(|| value.as_str().and_then(|s| bool::from_str(s).ok()))
                .ok_or_else(|| {
                    RpcError::invalid_params(Some(format!(
                        "Stated type mismatches with actual type of gamerule \"{rule}\""
                    )))
                })?;
            for world in server.worlds.load().iter() {
                world.set_game_rule(rule, GameRuleValue::Bool(bool_val));
            }
            Ok(TypedGameRule {
                key: rule.to_string(),
                type_name: "boolean".to_string(),
                value: json!(bool_val),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn call(server: &Arc<Server>, method: &str, param: Value) -> Result<Value, String> {
        let method = format!("minecraft:{method}");
        execute_method(&method, Some(&json!([param])), server)
            .await
            .map_err(|error| format!("{method}: {error:?}"))
    }

    #[tokio::test]
    async fn a_name_means_the_player_the_commands_mean() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server_with(&folder, |config| {
            config.networking.java.online_mode = false;
        })
        .await?;
        let notch = crate::net::offline_uuid("Notch");
        let player = json!([{"name": "Notch"}]);

        call(&server, "allowlist/add", player).await?;
        // A second entry would stay when somebody is taken off the list.
        let twice = json!([{"name": "Notch"}, {"id": notch, "name": "Notch"}]);
        let listed = call(&server, "allowlist/set", twice).await?;
        assert_eq!(listed, json!([{"id": notch, "name": "Notch"}]));
        let ban = json!([{"player": {"name": "Notch"}}]);
        let banned = call(&server, "bans/add", ban).await?;
        assert_eq!(banned[0]["player"]["id"], json!(notch));

        // A ban must not become one without an end, or none at all, because of a mistake.
        let mistake = json!([{"player": {"name": "Alex"}, "expires": "2026-12-31"}]);
        assert!(call(&server, "bans/add", mistake.clone()).await.is_err());
        assert!(call(&server, "bans/set", mistake).await.is_err());
        let addresses = json!([{"ip": "203.0.113.7", "expires": "2999-12-31T00:00:00Z"}]);
        let banned = call(&server, "ip_bans/set", addresses).await?;
        for mistake in [
            json!([{"ip": "203.0.113.8"}, {"ip": "203.0.113"}]),
            json!([{"ip": "203.0.113.8", "expires": "2026-12-31"}]),
            json!([{"player": {"name": "Nobody"}}]),
        ] {
            for method in ["ip_bans/add", "ip_bans/set"] {
                assert!(call(&server, method, mistake.clone()).await.is_err());
            }
        }
        let list = execute_method("minecraft:ip_bans", None, &server).await;
        assert_eq!(list.ok(), Some(banned));
        let list = execute_method("minecraft:bans", None, &server).await;
        assert_eq!(
            list.ok().and_then(|list| list.as_array().map(Vec::len)),
            Some(1)
        );

        // Nobody can have this name, so nothing happens, not even for the others.
        let players = json!([{"name": "Steve"}, {"name": "not a name"}]);
        assert!(call(&server, "allowlist/add", players).await.is_err());
        let left = call(&server, "allowlist/remove", json!([{"name": "notch"}])).await?;
        assert_eq!(left, json!([]));

        // The name got a new owner.
        let players = json!([{"id": Uuid::from_u128(1), "name": "Bob"}, {"id": Uuid::from_u128(2), "name": "Bob"}]);
        call(&server, "allowlist/set", players).await?;
        let left = call(&server, "allowlist/remove", json!([{"name": "Bob"}])).await?;
        assert_eq!(left, json!([]));
        Ok(())
    }

    #[tokio::test]
    async fn the_autosave_is_the_one_of_the_commands() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let level = server.worlds.load()[0].level.clone();
        // What /save-off does.
        level.set_autosave(false);
        let is_on = |server: Arc<Server>| async move {
            execute_method("minecraft:serversettings/autosave", None, &server)
                .await
                .map_err(|error| format!("{error:?}"))
        };
        assert_eq!(is_on(server.clone()).await?, json!(false));
        call(&server, "serversettings/autosave/set", json!(true)).await?;
        assert_eq!(is_on(server.clone()).await?, json!(true));
        assert!(!level.writes_held.load(Ordering::Relaxed));
        server.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn settings_are_used_and_kept() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file.clone(), Vec::new());

        for (setting, value) in [
            ("use_allowlist", json!(true)),
            ("enforce_allowlist", json!(true)),
            ("difficulty", json!("peaceful")),
            ("game_mode", json!("adventure")),
            ("force_game_mode", json!(true)),
            ("view_distance", json!(5)),
            ("simulation_distance", json!(4)),
            ("max_players", json!(3)),
            ("player_idle_timeout", json!(6)),
            ("motd", json!("Hi \"there\"")),
            ("operator_user_permission_level", json!(2)),
            ("accept_transfers", json!(true)),
            ("spawn_protection_radius", json!(9)),
            ("allow_flight", json!(true)),
            ("status_heartbeat_interval", json!(7)),
            ("autosave", json!(false)),
        ] {
            let method = format!("serversettings/{setting}");
            let answer = call(&server, &format!("{method}/set"), value.clone()).await?;
            assert_eq!(answer, value, "{setting}");
            let method = format!("minecraft:{method}");
            assert_eq!(
                execute_method(&method, None, &server).await.ok(),
                Some(value)
            );
        }
        assert!(server.white_list.load(Ordering::Relaxed));
        assert_eq!(server.level_info.load().difficulty, Difficulty::Peaceful);

        let kept = std::fs::read_to_string(&file)?;
        for line in [
            "white_list = true",
            "op_permission_level = 2",
            "default_gamemode = \"Adventure\"",
            "view_distance = 5",
            "status_heartbeat_interval = 7",
        ] {
            assert!(kept.contains(line), "{line} is missing in {kept}");
        }

        let too_far = call(&server, "serversettings/view_distance/set", json!(900)).await;
        assert!(too_far.is_err());
        let unknown = call(
            &server,
            "serversettings/hide_online_players/set",
            json!(true),
        )
        .await;
        assert!(unknown.is_err());
        Ok(())
    }
}
