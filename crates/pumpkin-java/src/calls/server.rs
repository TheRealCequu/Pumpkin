//! The server itself, its lists and its settings.

use std::{
    net::IpAddr,
    sync::{Arc, atomic::Ordering},
};

use pumpkin_config::{op::Op, whitelist::WhitelistEntry};
use pumpkin_core::{
    data::{
        self, SaveJSONConfiguration,
        banlist_serializer::{BannedIpEntry, BannedPlayerEntry},
    },
    world::{ThreadContext, ThreadOrigin},
};
use pumpkin_data::{dimension::Dimension, packet::CURRENT_MC_VERSION};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::{GameMode, PermissionLvl};
use time::OffsetDateTime;

use crate::{
    calls::{self, message, nbt, plugin_data},
    host::{
        access::{Access, claim_world},
        ffi::CallResult,
        lock, read, write,
    },
    proto::patchbukkit::{
        common,
        server::{self, UserListEntry, UserListKind, change_ticks_request::Change},
    },
};

/// `Bukkit.shutdown()`, `System.exit()` and `/restart` of a plugin. The server stops as with
/// `/stop`, after the job that asked for it.
pub fn shutdown_server(_: common::EmptyRequest) -> CallResult<()> {
    crate::server()?.stop();
    Ok(())
}

pub fn get_server_info(_: common::EmptyRequest) -> CallResult<server::ServerInfoResponse> {
    let server = crate::server()?;
    let basic = &server.basic_config;
    let config = &server.advanced_config;
    let java = &config.networking.java;
    let minecraft = CURRENT_MC_VERSION.to_string();
    Ok(server::ServerInfoResponse {
        server_name: "Phynix".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        bukkit_version: format!("{minecraft}-R0.1-SNAPSHOT"),
        minecraft_version: minecraft,
        motd: server.motd().to_json_for_version(&CURRENT_MC_VERSION),
        motd_legacy: String::clone(&server.management_hub.settings.motd.load()),
        ip: java.address.ip().to_string(),
        port: java.address.port().into(),
        max_players: server.max_players().cast_signed(),
        view_distance: java.view_distance.get().into(),
        simulation_distance: java.simulation_distance.get().into(),
        allow_flight: server
            .management_hub
            .settings
            .allow_flight
            .load(Ordering::Relaxed),
        allow_nether: basic.allow_nether,
        allow_end: basic.allow_end,
        online_mode: java.online_mode,
        has_account_ids: server.has_account_ids(),
        hardcore: basic.hardcore,
        pvp: config.pvp.enabled,
        has_whitelist: server.white_list.load(Ordering::Relaxed),
        is_whitelist_enforced: server.enforces_whitelist(),
        spawn_protection: basic.spawn_protection.cast_signed(),
        default_gamemode: format!("{:?}", lock(&server.defaultgamemode).gamemode).to_uppercase(),
        idle_timeout: server.player_idle_timeout.load(Ordering::Relaxed),
        generate_structures: true,
        max_world_size: 29_999_984,
        op_permission_level: basic.op_permission_level as i32,
        player_data_folder: std::path::absolute(server.player_data_storage.data_path())
            .map_err(|error| error.to_string())?
            .to_string_lossy()
            .into_owned(),
    })
}

pub fn change_settings(request: server::ServerSettings) -> CallResult<()> {
    let server = crate::server()?;
    if let Some(motd) = &request.motd {
        server.set_motd(request.motd_legacy.clone(), Some(message::text(motd)?));
    }
    if let Some(max_players) = request.max_players {
        let max_players = max_players
            .try_into()
            .map_err(|_| format!("{max_players} is no number of players"))?;
        server.set_max_players(max_players);
    }
    if let Some(gamemode) = &request.default_gamemode {
        lock(&server.defaultgamemode).gamemode = gamemode
            .parse::<GameMode>()
            .map_err(|_| format!("{gamemode} is no game mode"))?;
    }
    if let Some(minutes) = request.idle_timeout {
        server.player_idle_timeout.store(minutes, Ordering::Relaxed);
        server.keep_setting("player_idle_timeout", minutes.to_string());
    }
    if let Some(enabled) = request.whitelist {
        server.white_list.store(enabled, Ordering::Relaxed);
        server.keep_setting("white_list", enabled.to_string());
    }
    if let Some(enforced) = request.whitelist_enforced {
        let settings = &server.management_hub.settings;
        settings
            .enforce_allowlist
            .store(enforced, Ordering::Relaxed);
        server.keep_setting("enforce_whitelist", enforced.to_string());
    }
    Ok(())
}

pub fn get_ticks(_: common::EmptyRequest) -> CallResult<server::TicksResponse> {
    let server = crate::server()?;
    let ticks = &server.tick_rate_manager;
    Ok(server::TicksResponse {
        tps: server.get_tps().min(ticks.tickrate().into()),
        average_millis: server.get_mspt(),
        times_nanos: server.get_tick_times_nanos_copy().to_vec(),
        tick_rate: ticks.tickrate(),
        is_frozen: ticks.is_frozen(),
        is_sprinting: ticks.is_sprinting(),
        is_stepping: ticks.is_stepping_forward(),
        is_running_normally: ticks.runs_normally(),
        frozen_ticks_to_run: ticks.frozen_ticks_to_run(),
    })
}

pub fn change_ticks(
    request: server::ChangeTicksRequest,
) -> CallResult<server::ChangeTicksResponse> {
    let server = crate::server()?;
    let ticks = &server.tick_rate_manager;
    let result = match request.change.ok_or("nothing to change")? {
        Change::TickRate(rate) => {
            ticks.set_tick_rate(server, rate);
            true
        }
        Change::Frozen(frozen) => {
            if frozen {
                ticks.stop_sprinting(server);
                ticks.stop_stepping(server);
            }
            ticks.set_frozen(server, frozen);
            true
        }
        Change::Step(count) => ticks.step_game_if_paused(server, count),
        Change::StopStepping(()) => ticks.stop_stepping(server),
        Change::Sprint(count) => ticks.request_game_to_sprint(server, count.into()),
        Change::StopSprinting(()) => ticks.stop_sprinting(server),
    };
    Ok(server::ChangeTicksResponse { result })
}

pub fn save_players(_: common::EmptyRequest) -> CallResult<()> {
    let server = crate::server()?;
    // It takes its snapshot before it returns, only the files come later.
    let _enter = server.runtime.enter();
    drop(server.player_data_storage.save_in_background(server));
    Ok(())
}

pub fn get_user_list(request: server::GetUserListRequest) -> CallResult<server::UserList> {
    // 0 means that Java has none yet. Read before the list, so that no change is missed.
    let revision = data::changes() + 1;
    let changed = revision != request.revision;
    Ok(server::UserList {
        revision,
        changed,
        entries: if changed {
            user_list(request.kind())?
        } else {
            Vec::new()
        },
    })
}

fn user_list(kind: UserListKind) -> CallResult<Vec<UserListEntry>> {
    let data = &crate::server()?.data;
    let entries = match kind {
        UserListKind::Operators => read(&data.operator_config)
            .ops
            .iter()
            .map(|op| UserListEntry {
                id: Some(op.uuid.into()),
                name: op.name.clone(),
                level: op.level as i32,
                bypasses_player_limit: op.bypasses_player_limit,
                ..UserListEntry::default()
            })
            .collect(),
        UserListKind::Whitelist => read(&data.whitelist_config)
            .whitelist
            .iter()
            .map(|entry| UserListEntry {
                id: Some(entry.uuid.into()),
                name: entry.name.clone(),
                ..UserListEntry::default()
            })
            .collect(),
        UserListKind::PlayerBans => read(&data.banned_player_list)
            .banned_players
            .iter()
            .map(|ban| UserListEntry {
                id: Some(ban.uuid.into()),
                name: ban.name.clone(),
                created: millis(ban.created),
                expires: ban.expires.map(millis),
                source: ban.source.clone(),
                reason: Some(ban.reason.clone()),
                ..UserListEntry::default()
            })
            .collect(),
        UserListKind::IpBans => read(&data.banned_ip_list)
            .banned_ips
            .iter()
            .map(|ban| UserListEntry {
                name: ban.ip.to_string(),
                created: millis(ban.created),
                expires: ban.expires.map(millis),
                source: ban.source.clone(),
                reason: Some(ban.reason.clone()),
                ..UserListEntry::default()
            })
            .collect(),
    };
    Ok(entries)
}

pub fn change_user_list(request: server::ChangeUserListRequest) -> CallResult<()> {
    let kind = request.kind();
    let entry = request.entry.ok_or("the entry is missing")?;
    let data = &crate::server()?.data;
    match kind {
        UserListKind::Operators => change_operator(&entry, request.remove)?,
        UserListKind::Whitelist => {
            let id = calls::id(entry.id.as_ref())?;
            let mut list = write(&data.whitelist_config);
            list.whitelist.retain(|other| other.uuid != id);
            if !request.remove {
                list.whitelist.push(WhitelistEntry::new(id, entry.name));
            }
            list.save();
        }
        // Bukkit leaves it to the plugins to kick somebody they ban.
        UserListKind::PlayerBans => {
            let id = calls::id(entry.id.as_ref())?;
            let ban = BannedPlayerEntry {
                uuid: id,
                created: date(entry.created)?,
                expires: entry.expires.and_then(|millis| date(millis).ok()),
                source: entry.source,
                reason: entry.reason.unwrap_or_else(|| BAN_REASON.to_owned()),
                name: entry.name,
            };
            let mut list = write(&data.banned_player_list);
            list.banned_players.retain(|other| other.uuid != id);
            if !request.remove {
                list.banned_players.push(ban);
            }
            list.save();
        }
        UserListKind::IpBans => {
            let ip = entry
                .name
                .parse::<IpAddr>()
                .map_err(|_| format!("{} is no address", entry.name))?
                .to_canonical();
            let ban = BannedIpEntry {
                ip,
                created: date(entry.created)?,
                expires: entry.expires.and_then(|millis| date(millis).ok()),
                source: entry.source,
                reason: entry.reason.unwrap_or_else(|| BAN_REASON.to_owned()),
            };
            let mut list = write(&data.banned_ip_list);
            list.banned_ips.retain(|other| other.ip != ip);
            if !request.remove {
                list.banned_ips.push(ban);
            }
            list.save();
        }
    }
    Ok(())
}

/// What `/ban` takes if there is no reason.
const BAN_REASON: &str = "Banned by an operator.";

fn change_operator(entry: &UserListEntry, remove: bool) -> CallResult<()> {
    let server = crate::server()?;
    let id = calls::id(entry.id.as_ref())?;
    let level = if remove {
        PermissionLvl::Zero
    } else {
        level(entry.level)
    };
    let mut list = write(&server.data.operator_config);
    list.ops.retain(|other| other.uuid != id);
    if !remove {
        list.ops.push(Op::new(
            id,
            entry.name.clone(),
            level,
            entry.bypasses_player_limit,
        ));
    }
    list.save();
    // The new level fires events, and a listener may ask for the operators.
    drop(list);
    if let Some(player) = server.get_player_by_uuid(id) {
        player.set_permission_lvl(server, level, &server.command_dispatcher.load());
    }
    Ok(())
}

pub const fn level(level: i32) -> PermissionLvl {
    match level {
        ..=0 => PermissionLvl::Zero,
        1 => PermissionLvl::One,
        2 => PermissionLvl::Two,
        3 => PermissionLvl::Three,
        4.. => PermissionLvl::Four,
    }
}

fn millis(date: OffsetDateTime) -> i64 {
    date.unix_timestamp() * 1000 + i64::from(date.millisecond())
}

/// Fails after the year 9999. For the end of a ban that means forever.
fn date(millis: i64) -> CallResult<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .map_err(|_| format!("{millis} is no date").into())
}

pub fn find_profile(request: server::Profile) -> CallResult<server::Profile> {
    let server = crate::server()?;
    let mut cache = write(&server.data.user_cache);
    let found = if request.id.is_some() {
        cache.get_by_uuid(calls::id(request.id.as_ref())?)
    } else {
        cache.get_by_name(&request.name)
    };
    Ok(
        found.map_or_else(server::Profile::default, |entry| server::Profile {
            id: Some(entry.uuid.into()),
            name: entry.name,
        }),
    )
}

/// For `OfflinePlayer`. Also for one who is online, then as of the last save.
pub fn get_saved_player(id: common::Uuid) -> CallResult<server::SavedPlayer> {
    let server = crate::server()?;
    let id = calls::id(Some(&id))?;
    let Some(mut data) = server
        .player_data_storage
        .peek_data(&id)
        .map_err(|error| error.to_string())?
    else {
        return Ok(server::SavedPlayer::default());
    };
    // One that a Bukkit server saved has it there already.
    if let Some(custom) = data.child_tags.remove("data")
        && let NbtTag::Compound(custom) = custom
    {
        let mut values = data
            .get_compound("BukkitValues")
            .cloned()
            .unwrap_or_default();
        values
            .child_tags
            .extend(plugin_data::to_bukkit(&custom).child_tags);
        data.put_compound("BukkitValues", values);
    }
    if let Some(world) = server.world_in(&data) {
        let (most, least) = world.uuid.as_u64_pair();
        data.put_long("WorldUUIDMost", most.cast_signed());
        data.put_long("WorldUUIDLeast", least.cast_signed());
    }
    let mut played = data.get_compound("bukkit").cloned().unwrap_or_default();
    let known = write(&server.data.user_cache).get_by_uuid(id);
    if let Some(known) = known {
        played.put_string("lastKnownName", known.name);
    }
    if data.get_compound("Paper").is_none()
        && let Some(last) = played.get_long("lastPlayed")
    {
        let mut seen = NbtCompound::new();
        seen.put_long("LastSeen", last);
        data.put_compound("Paper", seen);
    }
    data.put_compound("bukkit", played);
    Ok(server::SavedPlayer {
        nbt: nbt::to_java(data),
    })
}

pub fn create_world(request: server::CreateWorldRequest) -> CallResult<common::Uuid> {
    let server = crate::server()?;
    let dimension = Dimension::from_name(&request.dimension)
        .ok_or_else(|| format!("there is no dimension {}", request.dimension))?;
    let world = crate::wait(async {
        server.try_create_world_with_seed(request.name, dimension.clone(), Some(request.seed))
    })??;
    Ok(world.uuid.into())
}

pub fn can_unload_world(id: common::Uuid) -> CallResult<server::CanUnloadWorldResponse> {
    let world = claim_world(calls::id(Some(&id))?, Access::Read)?;
    let is_primary = crate::server()?
        .worlds
        .load()
        .first()
        .is_some_and(|first| Arc::ptr_eq(first, &world));
    // A region of the world waits for this call, so it can't be gone before the answer.
    let context = ThreadContext::capture();
    let is_ticking = matches!(context.origin(), ThreadOrigin::Region { world: ticking, .. } if ticking == world.uuid);
    context.restore();
    Ok(server::CanUnloadWorldResponse {
        // While a world is loaded, a plugin can't take it off again in the event that tells so.
        can_unload: !is_primary && world.is_open() && world.visitors() == 0 && !is_ticking,
    })
}

pub fn unload_world(id: common::Uuid) -> CallResult<()> {
    let world = Arc::clone(&*claim_world(calls::id(Some(&id))?, Access::Write)?);
    crate::wait(crate::server()?.unload(world))??;
    Ok(())
}
