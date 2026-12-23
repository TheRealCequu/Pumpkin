//! Events of players. `PlayerEvents.java` is the other half.

use std::sync::Arc;

use pumpkin_core::{
    entity::EntityBase,
    net::DisconnectReason,
    plugin::player::{
        async_player_pre_login::AsyncPlayerPreLoginEvent,
        exp_change::PlayerExpChangeEvent,
        item_held::PlayerItemHeldEvent,
        player_changed_world::PlayerChangedWorldEvent,
        player_chat::{ChatDelivery, PlayerChatEvent},
        player_command_preprocess::PlayerCommandPreprocessEvent,
        player_gamemode_change::PlayerGamemodeChangeEvent,
        player_join::PlayerJoinEvent,
        player_kick::PlayerKickEvent,
        player_leave::PlayerLeaveEvent,
        player_level_change::PlayerLevelChangeEvent,
        player_login::PlayerLoginEvent,
        player_respawn::{PlayerRespawnEvent, RespawnPlace},
        player_teleport::{PlayerTeleportEvent, TeleportCause},
        player_toggle_flight_event::PlayerToggleFlightEvent,
        player_toggle_sneak_event::PlayerToggleSneakEvent,
        player_toggle_sprint_event::PlayerToggleSprintEvent,
        player_velocity::PlayerVelocityEvent,
    },
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_util::{math::vector3::Vector3, text::TextComponent};
use tracing::warn;

use super::{JavaEvent, Lane, listen};
use crate::{
    calls::{self, message, player},
    host::{
        access::{Access, claim_player, claim_world},
        ffi::CallResult,
        players,
    },
    proto::patchbukkit::events::{self, Event, event::Data},
};

pub fn connect(class: &str) -> bool {
    match class {
        "org.bukkit.event.player.AsyncPlayerPreLoginEvent" => listen::<AsyncPlayerPreLoginEvent>(),
        "org.bukkit.event.player.PlayerLoginEvent"
        | "org.bukkit.event.player.PlayerJoinEvent"
        | "org.bukkit.event.player.PlayerQuitEvent" => {}
        "org.bukkit.event.player.PlayerKickEvent" => listen::<PlayerKickEvent>(),
        "org.bukkit.event.player.AsyncPlayerChatEvent"
        | "org.bukkit.event.player.PlayerChatEvent"
        | "io.papermc.paper.event.player.AsyncChatEvent"
        | "io.papermc.paper.event.player.ChatEvent"
        | "io.papermc.paper.event.player.AsyncChatDecorateEvent" => listen::<PlayerChatEvent>(),
        "org.bukkit.event.player.PlayerTeleportEvent" => listen::<PlayerTeleportEvent>(),
        "org.bukkit.event.player.PlayerChangedWorldEvent" => listen::<PlayerChangedWorldEvent>(),
        "org.bukkit.event.player.PlayerRespawnEvent" => listen::<PlayerRespawnEvent>(),
        "org.bukkit.event.player.PlayerCommandPreprocessEvent" => {
            listen::<PlayerCommandPreprocessEvent>();
        }
        "org.bukkit.event.player.PlayerToggleSneakEvent" => listen::<PlayerToggleSneakEvent>(),
        "org.bukkit.event.player.PlayerToggleSprintEvent" => listen::<PlayerToggleSprintEvent>(),
        "org.bukkit.event.player.PlayerToggleFlightEvent" => listen::<PlayerToggleFlightEvent>(),
        "org.bukkit.event.player.PlayerGameModeChangeEvent" => {
            listen::<PlayerGamemodeChangeEvent>();
        }
        "org.bukkit.event.player.PlayerItemHeldEvent" => listen::<PlayerItemHeldEvent>(),
        "org.bukkit.event.player.PlayerLevelChangeEvent" => listen::<PlayerLevelChangeEvent>(),
        "org.bukkit.event.player.PlayerExpChangeEvent" => listen::<PlayerExpChangeEvent>(),
        "org.bukkit.event.player.PlayerVelocityEvent" => listen::<PlayerVelocityEvent>(),
        _ => return false,
    }
    true
}

/// Java has a player of its own for everybody who is online, even if no plugin wants the events.
pub fn always_listen() {
    listen::<PlayerLoginEvent>();
    listen::<PlayerJoinEvent>();
    listen::<PlayerLeaveEvent>();
}

fn json(text: &TextComponent) -> String {
    text.to_json_for_version(&CURRENT_MC_VERSION)
}

/// Takes over a text only if a plugin changed it, because Java reads some of them differently.
pub(super) fn take_text(text: &mut TextComponent, changed: &str) {
    if json(text) == changed {
        return;
    }
    match message::text(changed) {
        Ok(changed) => *text = changed,
        Err(error) => warn!("A text of a Java plugin was not taken over: {error}"),
    }
}

impl JavaEvent for AsyncPlayerPreLoginEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::AsyncPlayerPreLogin(
                events::AsyncPlayerPreLoginEvent {
                    player_name: self.player_name.clone(),
                    player_uuid: Some(self.player_uuid.into()),
                    ip_address: self.ip_address.ip().to_string(),
                    kick_message: json(&self.kick_message),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::AsyncPlayerPreLogin(data) = data {
            take_text(&mut self.kick_message, &data.kick_message);
        }
    }

    /// Plugins load the data of the player from their databases here.
    fn lane(&self) -> Lane {
        Lane::Async(self.player_uuid)
    }
}

impl JavaEvent for PlayerLoginEvent {
    fn to_java(&self) -> Option<Event> {
        players::log_in(&self.player);
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerLogin(events::PlayerLoginEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                kick_message: json(&self.kick_message),
                ..Default::default()
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerLogin(data) = data {
            take_text(&mut self.kick_message, &data.kick_message);
        }
    }
}

impl JavaEvent for PlayerJoinEvent {
    fn to_java(&self) -> Option<Event> {
        players::join(&self.player);
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerJoin(events::PlayerJoinEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                join_message: json(&self.join_message),
                entity_id: self.player.entity_id(),
                clear_join_message: false,
            })),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        if let Data::PlayerJoin(data) = data {
            if data.clear_join_message {
                self.join_message = TextComponent::empty();
            } else {
                take_text(&mut self.join_message, &data.join_message);
            }
        }
    }
}

impl JavaEvent for PlayerLeaveEvent {
    /// Plugins don't hear of a player who leaves without having joined.
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerLeave(events::PlayerLeaveEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                leave_message: json(&self.leave_message),
                clear_leave_message: false,
                kicked: self.kicked,
            })),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        if let Data::PlayerLeave(data) = data {
            if data.clear_leave_message {
                self.leave_message = TextComponent::empty();
            } else {
                take_text(&mut self.leave_message, &data.leave_message);
            }
        }
    }

    fn done(&self) {
        players::leave(&self.player);
    }
}

impl JavaEvent for PlayerKickEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerKick(events::PlayerKickEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                reason: json(&self.message),
                leave_message: json(&self.leave_message),
                timeout: matches!(self.cause, DisconnectReason::Timeout),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerKick(data) = data {
            take_text(&mut self.message, &data.reason);
            take_text(&mut self.leave_message, &data.leave_message);
        }
    }
}

impl JavaEvent for PlayerChatEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerChat(events::PlayerChatEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                message: self.message.clone(),
                recipients_uuids: self
                    .recipients
                    .iter()
                    .map(|recipient| recipient.gameprofile.id.into())
                    .collect(),
                ..Default::default()
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerChat(data) = data
            && data.handled
        {
            self.deliveries = Some(data.deliveries.iter().filter_map(delivery).collect());
        }
    }

    fn lane(&self) -> Lane {
        Lane::Async(self.player.gameprofile.id)
    }
}

/// `None` if the recipient has left in the meantime.
fn delivery(delivery: &events::ChatDelivery) -> Option<ChatDelivery> {
    let id = calls::id(delivery.recipient.as_ref()).ok()?;
    let recipient = Arc::clone(&*claim_player(id, Access::Read).ok()?);
    let read = || -> CallResult<_> {
        Ok(ChatDelivery {
            recipient,
            content: optional_text(delivery.message.as_deref())?,
            chat_type: player::chat_type(&delivery.chat_type)?,
            sender_name: message::text(&delivery.sender_name)?,
            target_name: optional_text(delivery.target_name.as_deref())?,
        })
    };
    read()
        .inspect_err(|error| warn!("A chat message of a Java plugin was not sent: {error}"))
        .ok()
}

fn optional_text(json: Option<&str>) -> CallResult<Option<TextComponent>> {
    json.map(message::text).transpose()
}

impl JavaEvent for PlayerTeleportEvent {
    /// Joining and respawning are no teleports for plugins, they have events of their own.
    fn to_java(&self) -> Option<Event> {
        if self.cause == TeleportCause::Spawn || !players::has_joined(&self.player) {
            return None;
        }
        let entity = self.player.get_entity();
        let (yaw, pitch) = (entity.yaw.load(), entity.pitch.load());
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerTeleport(events::PlayerTeleportEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                from_x: self.from.x,
                from_y: self.from.y,
                from_z: self.from.z,
                to_x: self.to.x,
                to_y: self.to.y,
                to_z: self.to.z,
                from_yaw: yaw,
                from_pitch: pitch,
                to_yaw: self.yaw.unwrap_or(yaw),
                to_pitch: self.pitch.unwrap_or(pitch),
                from_world_uuid: Some(entity.world.load().uuid.into()),
                to_world_uuid: Some(self.to_world.uuid.into()),
                cause: player::teleport_cause_name(self.cause).to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::PlayerTeleport(data) = data else {
            return;
        };
        self.to = Vector3::new(data.to_x, data.to_y, data.to_z);
        // What nobody changed stays relative to the view of the player.
        if data.to_yaw.to_bits() != data.from_yaw.to_bits() {
            self.yaw = Some(data.to_yaw);
        }
        if data.to_pitch.to_bits() != data.from_pitch.to_bits() {
            self.pitch = Some(data.to_pitch);
        }
        if let Ok(world) = calls::id(data.to_world_uuid.as_ref())
            .and_then(|world| claim_world(world, Access::Read))
        {
            self.to_world = Arc::clone(&world);
        }
    }
}

impl JavaEvent for PlayerChangedWorldEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerChangedWorld(events::PlayerChangedWorldEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                from_world_uuid: Some(self.from_world.uuid.into()),
                to_world_uuid: Some(self.to_world.uuid.into()),
            })),
        })
    }

    fn apply(&mut self, _: bool, _: Data) {}
}

impl JavaEvent for PlayerRespawnEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerRespawn(events::PlayerRespawnEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                previous_world_uuid: Some(self.previous_world.uuid.into()),
                respawned_world_uuid: Some(self.respawned_world.uuid.into()),
                pos_x: self.position.x,
                pos_y: self.position.y,
                pos_z: self.position.z,
                yaw: self.yaw,
                pitch: self.pitch,
                alive: self.alive,
                bed: self.place == RespawnPlace::Bed,
                anchor: self.place == RespawnPlace::Anchor,
                missing_block: self.place == RespawnPlace::MissingBlock,
            })),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        let Data::PlayerRespawn(data) = data else {
            return;
        };
        let position = Vector3::new(data.pos_x, data.pos_y, data.pos_z);
        if position.is_finite() && data.yaw.is_finite() && data.pitch.is_finite() {
            self.position = position;
            self.yaw = data.yaw;
            self.pitch = data.pitch;
        }
        if let Ok(world) = calls::id(data.respawned_world_uuid.as_ref())
            .and_then(|world| claim_world(world, Access::Read))
        {
            self.respawned_world = Arc::clone(&world);
        }
    }
}

impl JavaEvent for PlayerCommandPreprocessEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerCommandPreprocess(
                events::PlayerCommandPreprocessEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    command: self.command.clone(),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerCommandPreprocess(data) = data {
            self.command = data.command;
        }
    }
}

impl JavaEvent for PlayerToggleSneakEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerToggleSneak(events::PlayerToggleSneakEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                is_sneaking: self.is_sneaking,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerToggleSprintEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerToggleSprint(events::PlayerToggleSprintEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                is_sprinting: self.is_sprinting,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerToggleFlightEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerToggleFlight(events::PlayerToggleFlightEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                is_flying: self.is_flying,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerGamemodeChangeEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerGamemodeChange(
                events::PlayerGamemodeChangeEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    new_gamemode: self.new_gamemode as i32,
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerItemHeldEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerItemHeld(events::PlayerItemHeldEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                previous_slot: self.previous_slot.into(),
                new_slot: self.new_slot.into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerLevelChangeEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerLevelChange(events::PlayerLevelChangeEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                old_level: self.old_level,
                new_level: self.new_level,
            })),
        })
    }

    fn apply(&mut self, _: bool, _: Data) {}
}

impl JavaEvent for PlayerExpChangeEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerExpChange(events::PlayerExpChangeEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                amount: self.amount,
            })),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        if let Data::PlayerExpChange(data) = data {
            self.amount = data.amount;
        }
    }
}

impl JavaEvent for PlayerVelocityEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerVelocity(events::PlayerVelocityEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                velocity_x: self.velocity.x,
                velocity_y: self.velocity.y,
                velocity_z: self.velocity.z,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerVelocity(data) = data {
            self.velocity = Vector3::new(data.velocity_x, data.velocity_y, data.velocity_z);
        }
    }
}
