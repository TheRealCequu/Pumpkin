//! Events of players. `PlayerEvents.java` is the other half.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use pumpkin_core::{
    entity::EntityBase,
    net::DisconnectReason,
    plugin::entity::{entity_death::PlayerDeathEvent, food_level_change::FoodLevelChangeEvent},
    plugin::player::{
        async_player_pre_login::AsyncPlayerPreLoginEvent,
        egg_throw::PlayerEggThrowEvent,
        exp_change::PlayerExpChangeEvent,
        fish::{PlayerFishEvent, PlayerFishState},
        item_held::PlayerItemHeldEvent,
        player_advancement_done::PlayerAdvancementDoneEvent,
        player_bed::PlayerBedEnterEvent,
        player_changed_world::PlayerChangedWorldEvent,
        player_chat::{ChatDelivery, PlayerChatEvent},
        player_command_preprocess::PlayerCommandPreprocessEvent,
        player_custom_payload::PlayerCustomPayloadEvent,
        player_gamemode_change::PlayerGamemodeChangeEvent,
        player_interact_entity_event::PlayerInteractEntityEvent,
        player_interact_event::{InteractAction, PlayerInteractEvent, UseDecision},
        player_item_consume::PlayerItemConsumeEvent,
        player_join::PlayerJoinEvent,
        player_kick::PlayerKickEvent,
        player_leave::PlayerLeaveEvent,
        player_level_change::PlayerLevelChangeEvent,
        player_login::PlayerLoginEvent,
        player_move::PlayerMoveEvent,
        player_resource_pack_status::PlayerResourcePackStatusEvent,
        player_respawn::{PlayerRespawnEvent, RespawnPlace},
        player_shear_entity::PlayerShearEntityEvent,
        player_teleport::{PlayerTeleportEvent, TeleportCause},
        player_toggle_flight_event::PlayerToggleFlightEvent,
        player_toggle_sneak_event::PlayerToggleSneakEvent,
        player_toggle_sprint_event::PlayerToggleSprintEvent,
        player_velocity::PlayerVelocityEvent,
    },
};
use pumpkin_data::{
    data_component_impl::IDSetContent, entity::EntityType, item_stack::ItemStack,
    packet::CURRENT_MC_VERSION, tag::Taggable,
};
use pumpkin_protocol::java::server::play::ActionType;
use pumpkin_util::{
    Hand,
    math::{position::BlockPos, vector3::Vector3, wrap_degrees},
    text::TextComponent,
};
use tracing::warn;
use uuid::Uuid;

use super::{JavaEvent, Lane, listen};
use crate::{
    calls::{self, itemstack, message, player},
    host::{
        access::{Access, claim_player, claim_world},
        ffi::CallResult,
        lock, players,
    },
    proto::patchbukkit::{
        common,
        events::{self, Event, event::Data},
        itemstack as proto,
    },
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
        "org.bukkit.event.player.PlayerMoveEvent" => listen::<PlayerMoveEvent>(),
        "org.bukkit.event.player.PlayerInteractEvent" => listen::<PlayerInteractEvent>(),
        "org.bukkit.event.player.PlayerInteractEntityEvent"
        | "org.bukkit.event.player.PlayerInteractAtEntityEvent" => {
            listen::<PlayerInteractEntityEvent>();
        }
        "org.bukkit.event.player.PlayerItemConsumeEvent" => listen::<PlayerItemConsumeEvent>(),
        "org.bukkit.event.entity.FoodLevelChangeEvent" => listen::<FoodLevelChangeEvent>(),
        "org.bukkit.event.entity.PlayerDeathEvent" => listen::<PlayerDeathEvent>(),
        "org.bukkit.event.player.PlayerAdvancementDoneEvent" => {
            listen::<PlayerAdvancementDoneEvent>();
        }
        "org.bukkit.event.player.PlayerBedEnterEvent" => listen::<PlayerBedEnterEvent>(),
        "org.bukkit.event.player.PlayerEggThrowEvent" => listen::<PlayerEggThrowEvent>(),
        "org.bukkit.event.player.PlayerFishEvent" => listen::<PlayerFishEvent>(),
        "org.bukkit.event.player.PlayerShearEntityEvent" => listen::<PlayerShearEntityEvent>(),
        _ => return false,
    }
    true
}

/// Java has a player of its own for everybody who is online, even if no plugin wants the events.
pub fn always_listen() {
    listen::<PlayerLoginEvent>();
    listen::<PlayerJoinEvent>();
    listen::<PlayerLeaveEvent>();
    listen::<PlayerCustomPayloadEvent>();
    listen::<PlayerResourcePackStatusEvent>();
}

fn json(text: &TextComponent) -> String {
    text.to_json_for_version(&CURRENT_MC_VERSION)
}

/// Takes over a text only if a plugin changed it, because Java reads some of them differently.
fn take_text(text: &mut TextComponent, changed: &str) {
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
                server_full: self.server_full,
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
        // If the player is gone already, nobody heard of the join, and nobody will of the quit.
        let online = crate::server()
            .ok()?
            .get_player_by_uuid(self.player.gameprofile.id);
        if online.is_none_or(|online| !Arc::ptr_eq(&online, &self.player)) {
            players::leave(&self.player);
            return None;
        }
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
        lock(&HEARD_AT).remove(&self.player.gameprofile.id);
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

/// Where plugins last heard of a player, because they only hear of moves that are worth it.
static HEARD_AT: LazyLock<Mutex<HashMap<Uuid, Place>>> = LazyLock::new(Mutex::default);

#[derive(Clone, Copy)]
struct Place {
    position: Vector3<f64>,
    look: (f32, f32),
}

impl Place {
    /// A sixteenth of a block or ten degrees.
    fn is_near(self, other: Self) -> bool {
        const DISTANCE_SQUARED: f64 = 1.0 / 256.0;
        const DEGREES: f32 = 10.0;
        self.position.squared_distance_to_vec(&other.position) <= DISTANCE_SQUARED
            && wrap_degrees(self.look.0 - other.look.0).abs() + (self.look.1 - other.look.1).abs()
                <= DEGREES
    }

    fn to_java(self, world: Uuid) -> common::Location {
        common::Location {
            world: Some(common::World {
                uuid: Some(world.into()),
            }),
            position: Some(vec3(self.position)),
            yaw: self.look.0,
            pitch: self.look.1,
        }
    }
}

const fn vec3(vector: Vector3<f64>) -> common::Vec3 {
    common::Vec3 {
        x: vector.x,
        y: vector.y,
        z: vector.z,
    }
}

impl JavaEvent for PlayerMoveEvent {
    fn to_java(&self) -> Option<Event> {
        if !players::has_joined(&self.player) {
            return None;
        }
        let to = Place {
            position: self.to,
            look: self.to_look,
        };
        let start = Place {
            position: self.from,
            look: self.from_look,
        };
        let from = {
            let mut heard_at = lock(&HEARD_AT);
            let heard = heard_at.entry(self.player.gameprofile.id).or_insert(start);
            // The player got here in another way, with a teleport for example.
            if !heard.is_near(start) {
                *heard = start;
            }
            if heard.is_near(to) {
                return None;
            }
            std::mem::replace(heard, to)
        };
        let world = self.player.world().uuid;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerMove(events::PlayerMoveEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                from: Some(from.to_java(world)),
                to: Some(to.to_java(self.to_world.uuid)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if cancelled {
            lock(&HEARD_AT).remove(&self.player.gameprofile.id);
        }
        let Data::PlayerMove(events::PlayerMoveEvent { to: Some(to), .. }) = data else {
            return;
        };
        if let Some(position) = to.position {
            self.to = Vector3::new(position.x, position.y, position.z);
        }
        self.to_look = (to.yaw, to.pitch);
        if let Ok(world) = calls::id(to.world.and_then(|world| world.uuid).as_ref())
            .and_then(|world| claim_world(world, Access::Read))
        {
            self.to_world = Arc::clone(&world);
        }
    }
}

const fn action_name(action: &InteractAction) -> &'static str {
    match action {
        InteractAction::LeftClickBlock => "LEFT_CLICK_BLOCK",
        InteractAction::LeftClickAir => "LEFT_CLICK_AIR",
        InteractAction::RightClickAir => "RIGHT_CLICK_AIR",
        InteractAction::RightClickBlock => "RIGHT_CLICK_BLOCK",
    }
}

const fn decision_name(decision: UseDecision) -> &'static str {
    match decision {
        UseDecision::Default => "DEFAULT",
        UseDecision::Allow => "ALLOW",
        UseDecision::Deny => "DENY",
    }
}

fn decision(name: &str) -> UseDecision {
    match name {
        "ALLOW" => UseDecision::Allow,
        "DENY" => UseDecision::Deny,
        _ => UseDecision::Default,
    }
}

impl JavaEvent for PlayerInteractEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerInteract(events::PlayerInteractEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                action: action_name(&self.action).to_owned(),
                world_uuid: Some(self.player.world().uuid.into()),
                block: self.clicked_pos.map(|position| vec3(position.to_f64())),
                face: self.clicked_face.map_or(0, |face| face as i32),
                cursor: self.cursor.map(|cursor| common::Vec3 {
                    x: cursor.x.into(),
                    y: cursor.y.into(),
                    z: cursor.z.into(),
                }),
                off_hand: self.hand == Hand::Left,
                item: Some(itemstack::to_java(
                    &self.player.inventory().get_stack_in_hand(self.hand),
                )),
                use_block: decision_name(self.use_block).to_owned(),
                use_item: decision_name(self.use_item).to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerInteract(data) = data {
            self.use_block = decision(&data.use_block);
            self.use_item = decision(&data.use_item);
        }
    }
}

impl JavaEvent for PlayerInteractEntityEvent {
    /// Attacks are damage for plugins, not an interaction.
    fn to_java(&self) -> Option<Event> {
        if self.action == ActionType::Attack || !players::has_joined(&self.player) {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerInteractEntity(
                events::PlayerInteractEntityEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    target_uuid: Some(self.target.get_entity().entity_uuid.into()),
                    position: self.target_position.map(vec3),
                    off_hand: self.hand == Hand::Left,
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

/// An item that a plugin put into an event. One that can't be read changes nothing.
fn take_item(item: &proto::ItemStack) -> Option<ItemStack> {
    itemstack::from_java(item)
        .inspect_err(|error| warn!("An item of a Java plugin was not taken over: {error}"))
        .ok()
}

fn take_items(items: &[proto::ItemStack]) -> Vec<ItemStack> {
    items.iter().filter_map(take_item).collect()
}

impl JavaEvent for PlayerItemConsumeEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerItemConsume(events::PlayerItemConsumeEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                item: Some(itemstack::to_java(&self.item)),
                off_hand: self.hand == Hand::Left,
                replacement: self.replacement.as_ref().map(itemstack::to_java),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::PlayerItemConsume(data) = data else {
            return;
        };
        // Java only sends what a plugin exchanged.
        if let Some(item) = data.item.as_ref().and_then(take_item) {
            self.item = item;
        }
        self.replacement = data.replacement.as_ref().and_then(take_item);
    }
}

impl JavaEvent for FoodLevelChangeEvent {
    fn to_java(&self) -> Option<Event> {
        let player = self.player.as_ref()?;
        players::has_joined(player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::FoodLevelChange(events::FoodLevelChangeEvent {
                player_uuid: Some(player.gameprofile.id.into()),
                food_level: self.food_level.into(),
                item: self.item.as_ref().map(itemstack::to_java),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::FoodLevelChange(data) = data {
            self.food_level = u8::try_from(data.food_level).unwrap_or(u8::MAX);
        }
    }
}

impl JavaEvent for PlayerDeathEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerDeath(events::PlayerDeathEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                death_message: json(&self.death_message),
                dropped_exp: self.dropped_exp,
                keep_inventory: self.keep_inventory,
                clear_death_message: false,
                drops: self.drops.iter().map(itemstack::to_java).collect(),
                kept_items: self.kept_items.iter().map(itemstack::to_java).collect(),
                keep_level: self.keep_level,
                new_level: self.new_level,
                new_exp: self.new_exp,
                show_message: self.show_message,
                play_sound: self.play_sound,
                damage_type: IDSetContent::to_string(&self.damage_type),
                direct_entity: self.direct_entity.map(Into::into),
                causing_entity: self.causing_entity.map(Into::into),
                revive_health: self.revive_health.into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::PlayerDeath(data) = data else {
            return;
        };
        if data.clear_death_message {
            self.death_message = TextComponent::empty();
        } else {
            take_text(&mut self.death_message, &data.death_message);
        }
        self.dropped_exp = data.dropped_exp;
        self.keep_inventory = data.keep_inventory;
        self.drops = take_items(&data.drops);
        self.kept_items = take_items(&data.kept_items);
        self.keep_level = data.keep_level;
        self.new_level = data.new_level;
        self.new_exp = data.new_exp;
        self.show_message = data.show_message;
        self.play_sound = data.play_sound;
        self.revive_health = data.revive_health as f32;
    }
}

/// The player of Java gets the packet, and with it come the events and the listeners of the channel.
impl JavaEvent for PlayerCustomPayloadEvent {
    fn to_java(&self) -> Option<Event> {
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerCustomPayload(
                events::PlayerCustomPayloadEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    channel: self.channel.clone(),
                    data: self.data.to_vec(),
                },
            )),
        })
    }

    fn apply(&mut self, _: bool, _: Data) {}
}

impl JavaEvent for PlayerResourcePackStatusEvent {
    fn to_java(&self) -> Option<Event> {
        let status = match self.status.as_str() {
            "DownloadSuccess" => "SUCCESSFULLY_LOADED",
            "Declined" => "DECLINED",
            "DownloadFail" => "FAILED_DOWNLOAD",
            "Accepted" => "ACCEPTED",
            "Downloaded" => "DOWNLOADED",
            "InvalidUrl" => "INVALID_URL",
            "ReloadFailed" => "FAILED_RELOAD",
            "Discarded" => "DISCARDED",
            _ => return None,
        };
        players::has_joined(&self.player).then(|| Event {
            cancelled: false,
            data: Some(Data::PlayerResourcePackStatus(
                events::PlayerResourcePackStatusEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    pack_id: self.pack_id.clone(),
                    status: status.to_owned(),
                },
            )),
        })
    }

    fn apply(&mut self, _: bool, _: Data) {}
}

impl JavaEvent for PlayerAdvancementDoneEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerAdvancementDone(
                events::PlayerAdvancementDoneEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    advancement_id: self.advancement_id.clone(),
                    message: self.message.as_ref().map(json),
                },
            )),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        let Data::PlayerAdvancementDone(data) = data else {
            return;
        };
        match data.message {
            Some(changed) => take_text(
                self.message.get_or_insert_with(TextComponent::empty),
                &changed,
            ),
            None => self.message = None,
        }
    }
}

impl JavaEvent for PlayerBedEnterEvent {
    fn to_java(&self) -> Option<Event> {
        let BlockPos(position) = self.bed_pos;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerBedEnter(events::PlayerBedEnterEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                bed_pos_x: position.x,
                bed_pos_y: position.y,
                bed_pos_z: position.z,
                world_uuid: Some(self.player.world().uuid.into()),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerEggThrowEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerEggThrow(events::PlayerEggThrowEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                egg_uuid: Some(self.egg_uuid.into()),
                hatching: self.hatching,
                num_hatches: self.num_hatches.into(),
                hatching_type: self.hatching_type.registry_key().to_owned(),
            })),
        })
    }

    fn apply(&mut self, _: bool, data: Data) {
        let Data::PlayerEggThrow(data) = data else {
            return;
        };
        self.hatching = data.hatching;
        self.num_hatches = u8::try_from(data.num_hatches).unwrap_or(u8::MAX);
        if let Some(hatching) = EntityType::from_name(&data.hatching_type) {
            self.hatching_type = hatching;
        }
    }
}

impl JavaEvent for PlayerFishEvent {
    fn to_java(&self) -> Option<Event> {
        let state = match self.state {
            PlayerFishState::Fishing => "FISHING",
            PlayerFishState::CaughtFish => "CAUGHT_FISH",
            PlayerFishState::CaughtEntity => "CAUGHT_ENTITY",
            PlayerFishState::InGround => "IN_GROUND",
            PlayerFishState::FailedAttempt => "FAILED_ATTEMPT",
            PlayerFishState::ReelIn => "REEL_IN",
            PlayerFishState::Bite => "BITE",
        };
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerFish(events::PlayerFishEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                caught_uuid: self.caught_uuid.map(Into::into),
                hook_uuid: Some(self.hook_uuid.into()),
                state: state.to_owned(),
                off_hand: self.hand == Hand::Left,
                exp_to_drop: self.exp_to_drop,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerFish(data) = data {
            self.exp_to_drop = data.exp_to_drop;
        }
    }
}

impl JavaEvent for PlayerShearEntityEvent {
    fn to_java(&self) -> Option<Event> {
        let off_hand = self.hand == Hand::Left.packet_id();
        let hand = if off_hand { Hand::Left } else { Hand::Right };
        let entity = self.player.world().get_entity_by_id(self.entity_id)?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerShearEntity(events::PlayerShearEntityEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                entity_uuid: Some(entity.get_entity().entity_uuid.into()),
                item: Some(itemstack::to_java(
                    &self.player.inventory().get_stack_in_hand(hand),
                )),
                off_hand,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}
