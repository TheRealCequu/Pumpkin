//! Everything that only a player has.

use super::id;
use crate::{
    host::{
        access::{Access, claim_player},
        ffi::CallResult,
    },
    proto::patchbukkit::{common, player},
};

/// What Java needs to create the player.
pub fn get_player_profile(player: common::Uuid) -> CallResult<player::PlayerProfile> {
    let player = claim_player(id(Some(&player))?, Access::Read)?;
    Ok(player::PlayerProfile {
        name: player.gameprofile.name.clone(),
        entity_id: player.living_entity.entity.entity_id,
    })
}

not_connected! {
    get_gamemode(common::Uuid) -> player::GetGamemodeResponse;
    set_gamemode(player::SetGamemodeRequest) -> ();
    get_player_locale(common::Uuid) -> player::GetPlayerLocaleResponse;
    is_op(common::Uuid) -> player::IsOpResponse;
    set_op(player::SetOpRequest) -> ();
    get_food_level(common::Uuid) -> player::GetFoodLevelResponse;
    set_food_level(player::SetFoodLevelRequest) -> ();
    set_saturation(player::SetSaturationRequest) -> ();
    set_exhaustion(player::SetExhaustionRequest) -> ();
    get_experience(common::Uuid) -> player::GetExperienceResponse;
    set_experience(player::SetExperienceRequest) -> ();
    kick_player(player::KickPlayerRequest) -> ();
    send_title(player::SendTitleRequest) -> ();
    send_action_bar(player::SendActionBarRequest) -> ();
    reset_title(common::Uuid) -> ();
    set_display_name(player::SetDisplayNameRequest) -> ();
    set_player_list_name(player::SetPlayerListNameRequest) -> ();
    set_player_list_header_footer(player::SetPlayerListHeaderFooterRequest) -> ();
    get_player_pose_state(common::Uuid) -> player::GetPlayerPoseStateResponse;
    set_sneaking(player::SetSneakingRequest) -> ();
    set_sprinting(player::SetSprintingRequest) -> ();
    set_player_time(player::SetPlayerTimeRequest) -> ();
    reset_player_time(common::Uuid) -> ();
    set_player_weather(player::SetPlayerWeatherRequest) -> ();
    reset_player_weather(common::Uuid) -> ();
    set_compass_target(player::SetCompassTargetRequest) -> ();
    get_compass_target(common::Uuid) -> common::Vec3;
    set_respawn_point(player::SetRespawnPointRequest) -> ();
    get_respawn_point(common::Uuid) -> common::Location;
    send_block_change(player::SendBlockChangeRequest) -> ();
    send_resource_pack(player::SendResourcePackRequest) -> ();
    get_player_connection_info(common::Uuid) -> player::PlayerConnectionInfoResponse;
    send_game_event(player::SendGameEventRequest) -> ();
    send_raw_packet(player::SendRawPacketRequest) -> ();
    set_cooldown(player::SetCooldownRequest) -> ();
    get_cooldown(player::GetCooldownRequest) -> player::GetCooldownResponse;
    get_player_time_weather(common::Uuid) -> player::GetPlayerTimeWeatherResponse;
    send_health_update(common::Uuid) -> ();
    send_plugin_message(player::SendPluginMessageRequest) -> ();
    update_boss_bar(player::UpdateBossBarRequest) -> ();
    set_spectator_target(player::SetSpectatorTargetRequest) -> ();
    player_sleep(player::PlayerSleepRequest) -> ();
}
