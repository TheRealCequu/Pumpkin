//! The server itself, its lists and its settings.

use std::sync::atomic::Ordering;

use pumpkin_data::packet::CURRENT_MC_VERSION;

use crate::{
    host::{ffi::CallResult, lock},
    proto::patchbukkit::{common, server},
};

not_connected! {
    set_server_motd(server::SetServerMotdRequest) -> ();
    set_server_max_players(server::SetServerMaxPlayersRequest) -> ();
    set_server_whitelist(server::SetServerWhitelistRequest) -> ();
    set_server_whitelist_enforced(server::SetServerWhitelistEnforcedRequest) -> ();
    set_server_idle_timeout(server::SetServerIdleTimeoutRequest) -> ();
    set_server_default_gamemode(server::SetServerDefaultGamemodeRequest) -> ();
    get_server_tick_info(common::EmptyRequest) -> server::ServerTickInfoResponse;
    set_server_tick_rate(server::SetServerTickRateRequest) -> ();
    broadcast_message(server::BroadcastMessageRequest) -> ();
    get_whitelist(common::EmptyRequest) -> server::GetWhitelistResponse;
    set_whitelist_player(server::SetWhitelistPlayerRequest) -> ();
    get_operators(common::EmptyRequest) -> server::GetOperatorsResponse;
    set_operator(server::SetOperatorRequest) -> ();
    get_ban_list(server::GetBanListRequest) -> server::GetBanListResponse;
    set_ban_entry(server::SetBanEntryRequest) -> ();
    create_world(server::CreateWorldRequest) -> server::CreateWorldResponse;
    unload_world(server::UnloadWorldRequest) -> server::UnloadWorldResponse;
    save_all_worlds(common::EmptyRequest) -> ();
}

/// `Bukkit.shutdown()`, `System.exit()` and `/restart` of a plugin. The server stops as with
/// `/stop`, after the job that asked for it.
pub fn shutdown_server(_: server::ShutdownServerRequest) -> CallResult<()> {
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
        motd: java.motd.clone(),
        ip: java.address.ip().to_string(),
        port: java.address.port().into(),
        max_players: java.max_players.cast_signed(),
        view_distance: java.view_distance.get().into(),
        simulation_distance: java.simulation_distance.get().into(),
        // Phynix kicks nobody for flying.
        allow_flight: true,
        allow_nether: basic.allow_nether,
        allow_end: basic.allow_end,
        online_mode: java.online_mode,
        hardcore: basic.hardcore,
        pvp: config.pvp.enabled,
        has_whitelist: server.white_list.load(Ordering::Relaxed),
        is_whitelist_enforced: basic.enforce_whitelist,
        spawn_protection: basic.spawn_protection.cast_signed(),
        default_gamemode: format!("{:?}", lock(&server.defaultgamemode).gamemode).to_uppercase(),
        idle_timeout: server.player_idle_timeout.load(Ordering::Relaxed),
        generate_structures: true,
        max_world_size: 29_999_984,
    })
}
