//! What plugins read from a player and change on it.
//!
//! Java keeps a player of its own for everybody who is online. It sends most packets itself
//! (messages, titles, sounds, boss bars), these calls are for what the server has to know.

#![expect(
    clippy::needless_pass_by_value,
    reason = "every call gets its message by value"
)]

use std::sync::{Arc, PoisonError, atomic::Ordering::Relaxed};

use pumpkin_config::op::Op;
use pumpkin_core::{
    data::SaveJSONConfiguration,
    entity::{
        EntityBase,
        player::{ChatMode, Player},
    },
    net::{ClientPlatform, DisconnectReason, chat::PlayerChatMessage},
    plugin::player::{player_chat::ChatDelivery, player_teleport::TeleportCause},
};
use pumpkin_data::{statistic::StatisticCategory, world};
use pumpkin_protocol::Property;
use pumpkin_util::{
    Hand, PermissionLvl,
    gamemode::GameMode,
    math::{experience, position::BlockPos, vector3::Vector3},
};

use super::{message, plugin_data};
use crate::{
    calls,
    host::{
        access::{self, Access, claim_entity, claim_player, claim_world},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::{
        common,
        player::{
            ChangePlayerRequest, ChangePlayerResponse, ClientOptions, Experience, Food,
            KickPlayerRequest, OnlinePlayer, OnlinePlayers, PlayerAbilities, PlayerProfile,
            PlayerState, ProfileProperty, RespawnPoint, SendChatRequest, Statistic,
            TeleportPlayerRequest, TeleportPlayerResponse, change_player_request::Change,
        },
    },
};

pub fn get_player_profile(id: common::Uuid) -> CallResult<PlayerProfile> {
    let player = claim_player(calls::id(Some(&id))?, Access::Read)?;
    let address = player.client.address();
    let (hostname, protocol_version) = match player.client.as_ref() {
        ClientPlatform::Java(client) => (
            client.server_address.clone(),
            client.version.load().protocol_version(),
        ),
        ClientPlatform::Bedrock(_) | ClientPlatform::SimulatedPlayer(_) => (String::new(), 0),
    };
    Ok(PlayerProfile {
        name: player.gameprofile.name.clone(),
        entity_id: player.entity_id(),
        properties: player
            .gameprofile
            .properties
            .load()
            .iter()
            .map(|property| ProfileProperty {
                name: property.name.to_string(),
                value: property.value.to_string(),
                signature: property.signature.as_ref().map(ToString::to_string),
            })
            .collect(),
        address: address.ip().to_string(),
        port: address.port().into(),
        hostname,
        protocol_version,
        java: matches!(player.client.as_ref(), ClientPlatform::Java(_)),
        played_before: player.has_played_before.load(Relaxed),
        first_played: player.first_played.load(Relaxed),
        last_played: player.last_played.load(Relaxed),
        persistent_data: plugin_data::write(&lock(&player.get_entity().custom_data)),
    })
}

pub fn get_player_state(id: common::Uuid) -> CallResult<PlayerState> {
    let Ok(player) = claim_player(calls::id(Some(&id))?, Access::Read) else {
        return Ok(PlayerState::default());
    };
    // Before anything is read, or it could change in between.
    let held = access::is_held(&player);
    let entity = player.get_entity();
    let level = player.experience_level.load(Relaxed);
    let abilities = {
        let abilities = lock(&player.abilities);
        PlayerAbilities {
            invulnerable: abilities.invulnerable,
            flying: abilities.flying,
            may_fly: abilities.allow_flying,
            instant_build: abilities.creative,
            may_build: abilities.allow_modify_world,
            fly_speed: abilities.fly_speed,
            walk_speed: abilities.walk_speed,
        }
    };
    let options = player.config.load();
    Ok(PlayerState {
        online: true,
        held,
        location: Some(common::Location {
            world: Some(common::World {
                uuid: Some(entity.world.load().uuid.into()),
            }),
            position: Some(vector(entity.pos.load())),
            yaw: entity.yaw.load(),
            pitch: entity.pitch.load(),
        }),
        velocity: Some(vector(entity.velocity.load())),
        head_yaw: entity.head_yaw.load(),
        on_ground: entity.on_ground.load(Relaxed),
        game_mode: player.gamemode.load() as i32,
        health: player.living_entity.health.load(),
        food: Some(Food {
            level: player.hunger_manager.level.load().into(),
            saturation: player.hunger_manager.saturation.load(),
            exhaustion: player.hunger_manager.exhaustion.load(),
        }),
        experience: Some(Experience {
            level,
            progress: player.experience_progress.load(),
            total: player.total_experience.load(Relaxed),
        }),
        abilities: Some(abilities),
        sneaking: entity.is_sneaking(),
        sprinting: entity.is_sprinting(),
        swimming: entity.is_swimming(),
        gliding: entity.is_fall_flying(),
        bed: player
            .sleeping_bed_pos
            .load()
            .filter(|_| player.is_sleeping())
            .map(|bed| vector(bed.0.to_f64())),
        op: is_operator(&player),
        ping: player.ping.load(Relaxed).cast_signed(),
        brand: match player.client.as_ref() {
            ClientPlatform::Java(client) => client.brand.load().as_ref().clone(),
            ClientPlatform::Bedrock(_) | ClientPlatform::SimulatedPlayer(_) => None,
        },
        options: Some(ClientOptions {
            locale: options.locale.clone(),
            view_distance: options.view_distance.get().into(),
            chat_mode: match options.chat_mode {
                ChatMode::Enabled => 0,
                ChatMode::CommandsOnly => 1,
                ChatMode::Hidden => 2,
            },
            chat_colors: options.chat_colors,
            skin_parts: options.skin_parts.into(),
            left_handed: options.main_hand == Hand::Left,
            text_filtering: options.text_filtering,
            server_listing: options.server_listing,
        }),
        respawn_point: respawn_point(&player),
        sleeping_ignored: player.sleeping_ignored.load(Relaxed),
    })
}

pub fn hold_player(id: common::Uuid) -> CallResult<()> {
    claim_player(calls::id(Some(&id))?, Access::Write).map(drop)
}

pub fn get_online_players(_: common::EmptyRequest) -> CallResult<OnlinePlayers> {
    let players = crate::server()?.get_all_players();
    Ok(OnlinePlayers {
        players: players
            .iter()
            .map(|player| {
                let entity = player.get_entity();
                OnlinePlayer {
                    uuid: Some(player.gameprofile.id.into()),
                    world: Some(entity.world.load().uuid.into()),
                    position: Some(vector(entity.pos.load())),
                    op: is_operator(player),
                    game_mode: player.gamemode.load() as i32,
                }
            })
            .collect(),
    })
}

/// Everyone can have a level through `commands.default_op_level`. That makes nobody an operator.
fn is_operator(player: &Player) -> bool {
    crate::server().is_ok_and(|server| {
        let operators = server.data.operator_config.read();
        operators
            .unwrap_or_else(PoisonError::into_inner)
            .get_entry(&player.gameprofile.id)
            .is_some_and(|entry| entry.level > PermissionLvl::Zero)
    })
}

fn respawn_point(player: &Player) -> Option<RespawnPoint> {
    let point = lock(&player.respawn_point).clone()?;
    let server = crate::server().ok()?;
    let world = server.world_of_respawn_point(&point)?.uuid;
    Some(RespawnPoint {
        location: Some(common::Location {
            world: Some(common::World {
                uuid: Some(world.into()),
            }),
            position: Some(vector(point.position.0.to_f64())),
            yaw: point.yaw,
            pitch: point.pitch,
        }),
        forced: point.force,
    })
}

pub const fn vector(vector: Vector3<f64>) -> common::Vec3 {
    common::Vec3 {
        x: vector.x,
        y: vector.y,
        z: vector.z,
    }
}

#[expect(clippy::too_many_lines, reason = "one arm for each change")]
pub fn change_player(request: ChangePlayerRequest) -> CallResult<ChangePlayerResponse> {
    let player = claim_player(calls::id(request.uuid.as_ref())?, Access::Write)?;
    let changed = match request.change.ok_or("nothing to change")? {
        Change::GameMode(mode) => {
            let mode =
                GameMode::try_from(mode).map_err(|()| format!("there is no game mode {mode}"))?;
            player.set_gamemode(mode)
        }
        Change::Food(food) => {
            let level = u8::try_from(food.level.clamp(0, u8::MAX.into())).unwrap_or(u8::MAX);
            player.hunger_manager.set_level(level);
            player.hunger_manager.set_saturation(food.saturation);
            player.hunger_manager.set_exhaustion(food.exhaustion);
            player.send_health();
            true
        }
        Change::Experience(change) => {
            let points = experience::points_in_level(change.level) as f32 * change.progress;
            player.set_experience(change.level, change.progress, points.round() as i32);
            player.total_experience.store(change.total, Relaxed);
            true
        }
        Change::Abilities(change) => {
            let mut abilities = lock(&player.abilities);
            abilities.invulnerable = change.invulnerable;
            abilities.flying = change.flying;
            abilities.allow_flying = change.may_fly;
            abilities.creative = change.instant_build;
            abilities.allow_modify_world = change.may_build;
            abilities.fly_speed = change.fly_speed;
            abilities.walk_speed = change.walk_speed;
            drop(abilities);
            if change.flying {
                player.get_entity().fall_distance.store(0.0);
            }
            player.send_abilities_update();
            true
        }
        Change::Op(op) => {
            set_op(&player, op)?;
            true
        }
        Change::Sneaking(sneaking) => {
            player.get_entity().set_sneaking(sneaking);
            true
        }
        Change::Sprinting(sprinting) => {
            player.set_sprinting(sprinting);
            true
        }
        Change::Health(health) => {
            player.set_health(health);
            true
        }
        Change::HideEntity(id) => {
            // It may be gone in the meantime.
            claim_entity(calls::id(Some(&id))?, Access::Read)
                .map(|entity| player.hide_entity(&entity))
                .is_ok()
        }
        Change::ShowEntity(id) => {
            // It may be gone in the meantime.
            claim_entity(calls::id(Some(&id))?, Access::Read)
                .map(|entity| player.show_entity(&entity))
                .is_ok()
        }
        Change::ListName(change) => {
            let name = change.name.as_deref().map(message::text).transpose()?;
            player.set_tab_list_name(name);
            true
        }
        Change::ListOrder(order) => {
            player.set_tab_list_order(order);
            true
        }
        Change::RespawnPoint(point) => set_respawn_point(&player, &point)?,
        Change::SleepingIgnored(ignored) => {
            player.sleeping_ignored.store(ignored, Relaxed);
            player.world().update_sleeping_player_list();
            true
        }
        Change::Time(change) => {
            match change.time {
                Some(time) => player.set_player_time(time.cast_unsigned(), change.relative),
                None => player.reset_player_time(),
            }
            true
        }
        Change::PersistentData(data) => {
            let set = plugin_data::read(&data.set)?;
            plugin_data::change(
                &mut lock(&player.get_entity().custom_data),
                set,
                &data.removed,
            );
            true
        }
        Change::Skin(skin) => {
            let properties = skin.properties.into_iter().map(|property| Property {
                name: property.name.into(),
                value: property.value.into(),
                signature: property.signature.map(Into::into),
            });
            player
                .gameprofile
                .properties
                .store(Arc::new(properties.collect()));
            player.refresh_profile();
            true
        }
        Change::Save(_) => {
            crate::server()?
                .player_data_storage
                .extract_data_and_save_player(&player)
                .map_err(|error| error.to_string())?;
            true
        }
        Change::Respawn(_) => {
            player.respawn_requested.store(true, Relaxed);
            true
        }
        Change::ReloadClient(_) => {
            player.reload_client();
            true
        }
    };
    Ok(ChangePlayerResponse { changed })
}

fn set_respawn_point(player: &Player, point: &RespawnPoint) -> CallResult<bool> {
    let Some(place) = &point.location else {
        *lock(&player.respawn_point) = None;
        return Ok(true);
    };
    let position = place.position.ok_or("the place has no position")?;
    let world = place
        .world
        .as_ref()
        .ok_or("the place has no world")?
        .uuid
        .as_ref();
    let world = claim_world(calls::id(world)?, Access::Read)?;
    Ok(player.set_respawn_point(
        &world,
        BlockPos::floored(position.x, position.y, position.z),
        place.yaw,
        place.pitch,
        point.forced,
    ))
}

fn set_op(player: &Arc<Player>, op: bool) -> CallResult<()> {
    let server = crate::server()?;
    let level = if op {
        server.basic_config.op_permission_level
    } else {
        PermissionLvl::Zero
    };
    let mut config = server
        .data
        .operator_config
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id = player.gameprofile.id;
    config.ops.retain(|op| op.uuid != id);
    if op {
        config
            .ops
            .push(Op::new(id, player.gameprofile.name.clone(), level, false));
    }
    config.save();
    drop(config);
    player.set_permission_lvl(server, level, &server.command_dispatcher.load());
    Ok(())
}

pub fn kick_player(request: KickPlayerRequest) -> CallResult<()> {
    let reason = message::text(&request.message)?;
    claim_player(calls::id(request.uuid.as_ref())?, Access::Write)?
        .kick(DisconnectReason::Kicked, &reason);
    Ok(())
}

/// Waits until the player is in the other world, because plugins go on as if it was.
pub fn teleport_player(request: TeleportPlayerRequest) -> CallResult<TeleportPlayerResponse> {
    let player = claim_player(calls::id(request.uuid.as_ref())?, Access::Write)?;
    let location = request.location.ok_or("the location is missing")?;
    let position = location.position.ok_or("the position is missing")?;
    let position = Vector3::new(position.x, position.y, position.z);
    let world = location.world.and_then(|world| world.uuid);
    let world = claim_world(calls::id(world.as_ref())?, Access::Write)?;
    let cause = teleport_cause(&request.cause);
    let (yaw, pitch) = (Some(location.yaw), Some(location.pitch));
    if player.living_entity.health.load() <= 0.0 {
        let teleported =
            player.teleport_after_respawn(position, yaw, pitch, Arc::clone(&world), cause);
        return Ok(TeleportPlayerResponse { teleported });
    }

    if player.is_leaving() {
        let teleported = player.teleport_leaving(&world, position, yaw, pitch, cause);
        return Ok(TeleportPlayerResponse { teleported });
    }
    let current = player.world();
    // Not joined yet or gone.
    if current
        .get_online_player_by_uuid(player.gameprofile.id)
        .is_none()
    {
        return Ok(TeleportPlayerResponse { teleported: false });
    }
    let teleported = if Arc::ptr_eq(&current, &world) {
        player
            .teleport_with_cause(position, yaw, pitch, current, cause)
            .is_some()
    } else {
        crate::wait(player.teleport_world_with_cause(
            Arc::clone(&world),
            position,
            yaw,
            pitch,
            cause,
        ))?
    };
    Ok(TeleportPlayerResponse { teleported })
}

const CAUSES: [(TeleportCause, &str); 11] = [
    (TeleportCause::EnderPearl, "ENDER_PEARL"),
    (TeleportCause::Command, "COMMAND"),
    (TeleportCause::Plugin, "PLUGIN"),
    (TeleportCause::NetherPortal, "NETHER_PORTAL"),
    (TeleportCause::EndPortal, "END_PORTAL"),
    (TeleportCause::EndGateway, "END_GATEWAY"),
    (TeleportCause::Spectate, "SPECTATE"),
    (TeleportCause::ConsumableEffect, "CONSUMABLE_EFFECT"),
    (TeleportCause::Dismount, "DISMOUNT"),
    (TeleportCause::ExitBed, "EXIT_BED"),
    (TeleportCause::Unknown, "UNKNOWN"),
];

fn teleport_cause(name: &str) -> TeleportCause {
    CAUSES
        .iter()
        .find(|(_, known)| *known == name)
        .map_or(TeleportCause::Unknown, |(cause, _)| *cause)
}

pub fn teleport_cause_name(cause: TeleportCause) -> &'static str {
    CAUSES
        .iter()
        .find(|(known, _)| *known == cause)
        .map_or("UNKNOWN", |(_, name)| name)
}

/// The server and Java number the chat types differently.
pub fn chat_type(name: &str) -> CallResult<u8> {
    Ok(match name {
        "chat" => world::CHAT,
        "emote_command" => world::EMOTE_COMMAND,
        "msg_command_incoming" => world::MSG_COMMAND_INCOMING,
        "msg_command_outgoing" => world::MSG_COMMAND_OUTGOING,
        "say_command" => world::SAY_COMMAND,
        "team_msg_command_incoming" => world::TEAM_MSG_COMMAND_INCOMING,
        "team_msg_command_outgoing" => world::TEAM_MSG_COMMAND_OUTGOING,
        "raw" => world::RAW,
        _ => return Err(format!("there is no chat type {name}").into()),
    })
}

/// A chat message without a signature.
pub fn send_chat(request: SendChatRequest) -> CallResult<()> {
    let recipient = claim_player(calls::id(request.uuid.as_ref())?, Access::Read)?;
    let delivery = ChatDelivery {
        recipient: Arc::clone(&recipient),
        content: Some(message::text(&request.message)?),
        chat_type: chat_type(&request.chat_type)?,
        sender_name: message::text(&request.sender_name)?,
        target_name: request
            .target_name
            .as_deref()
            .map(message::text)
            .transpose()?,
    };
    PlayerChatMessage::system(String::new()).deliver(&recipient, &[delivery]);
    Ok(())
}

pub fn get_statistic(request: Statistic) -> CallResult<Statistic> {
    let (player, category) = statistic(&request, Access::Read)?;
    Ok(Statistic {
        value: player.get_stat(category, request.id),
        ..request
    })
}

pub fn set_statistic(request: Statistic) -> CallResult<()> {
    let (player, category) = statistic(&request, Access::Write)?;
    player.set_stat(category, request.id, request.value);
    Ok(())
}

fn statistic(request: &Statistic, access: Access) -> CallResult<(Arc<Player>, StatisticCategory)> {
    let category = StatisticCategory::from_i32(request.category)
        .ok_or_else(|| format!("There are no statistics number {}", request.category))?;
    let player = claim_player(calls::id(request.player.as_ref())?, access)?;
    Ok((Arc::clone(&player), category))
}
