//! Events of the server and its commands. `ServerEvents.java` is the other half.

use pumpkin_core::plugin::{
    player::{
        player_command_preprocess::PlayerCommandPreprocessEvent,
        player_command_send::PlayerCommandSendEvent, player_configure::PlayerConfigureEvent,
        player_server_full_check::PlayerServerFullCheckEvent,
        player_tab_complete::PlayerTabCompleteEvent,
    },
    server::{list_ping::ServerListPingEvent, server_command::ServerCommandEvent},
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{Sample, Version};
use pumpkin_util::{Hand, text::TextComponent};
use uuid::Uuid;

use super::{Connection, JavaEvent, Lane, listen};
use crate::{
    calls::message,
    host::players,
    proto::patchbukkit::{
        common,
        events::{self, Event, event::Data},
    },
};

pub const EVENTS: &[Connection] = &[
    (
        "com.destroystokyo.paper.event.server.AsyncTabCompleteEvent",
        listen::<PlayerTabCompleteEvent>,
    ),
    (
        "com.destroystokyo.paper.event.server.PaperServerListPingEvent",
        listen::<ServerListPingEvent>,
    ),
    (
        "org.bukkit.event.server.ServerListPingEvent",
        listen::<ServerListPingEvent>,
    ),
    (
        "io.papermc.paper.event.connection.configuration.AsyncPlayerConnectionConfigureEvent",
        listen::<PlayerConfigureEvent>,
    ),
    (
        "io.papermc.paper.event.player.PlayerServerFullCheckEvent",
        listen::<PlayerServerFullCheckEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerCommandPreprocessEvent",
        listen::<PlayerCommandPreprocessEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerCommandSendEvent",
        listen::<PlayerCommandSendEvent>,
    ),
    (
        "org.bukkit.event.server.ServerCommandEvent",
        listen::<ServerCommandEvent>,
    ),
    (
        "com.destroystokyo.paper.event.brigadier.AsyncPlayerSendCommandsEvent",
        fired_by_paper,
    ),
    (
        "com.destroystokyo.paper.event.server.ServerTickStartEvent",
        fired_by_paper,
    ),
    (
        "com.destroystokyo.paper.event.server.ServerExceptionEvent",
        fired_by_paper,
    ),
    (
        "io.papermc.paper.threadedregions.RegionizedServerInitEvent",
        fired_by_paper,
    ),
    ("org.bukkit.event.server.PluginDisableEvent", fired_by_paper),
    ("org.bukkit.event.server.PluginEnableEvent", fired_by_paper),
    // Phynix has no RCON.
    (
        "org.bukkit.event.server.RemoteServerCommandEvent",
        fired_by_paper,
    ),
    ("org.bukkit.event.server.ServerLoadEvent", fired_by_paper),
    (
        "org.bukkit.event.server.ServiceRegisterEvent",
        fired_by_paper,
    ),
    (
        "org.bukkit.event.server.ServiceUnregisterEvent",
        fired_by_paper,
    ),
    ("org.bukkit.event.world.WorldInitEvent", fired_by_paper),
    ("org.bukkit.event.world.WorldLoadEvent", fired_by_paper),
];

/// Paper, the bridge or the plugins fire it themselves, so there is nothing to connect.
pub const fn fired_by_paper() {}

fn json(text: &TextComponent) -> String {
    text.to_json_for_version(&CURRENT_MC_VERSION)
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "every `to_java` returns an option"
)]
const fn event(cancelled: bool, data: Data) -> Option<Event> {
    Some(Event {
        cancelled,
        data: Some(data),
    })
}

impl JavaEvent for ServerCommandEvent {
    fn to_java(&self) -> Option<Event> {
        let command = self.command.clone();
        event(
            self.cancelled,
            Data::ServerCommand(events::ServerCommandEvent {
                command,
                block: self.block.as_ref().map(|(world, block)| common::Location {
                    world: Some(common::World {
                        uuid: Some(world.uuid.into()),
                    }),
                    position: Some(common::Vec3 {
                        x: block.0.x.into(),
                        y: block.0.y.into(),
                        z: block.0.z.into(),
                    }),
                    ..common::Location::default()
                }),
            }),
        )
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::ServerCommand(data) = data {
            self.command = data.command;
        }
    }
}

impl JavaEvent for PlayerCommandPreprocessEvent {
    fn to_java(&self) -> Option<Event> {
        if !players::has_joined(&self.player) {
            return None;
        }
        event(
            self.cancelled,
            Data::PlayerCommandPreprocess(events::PlayerCommandPreprocessEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                command: format!("/{}", self.command),
            }),
        )
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerCommandPreprocess(data) = data {
            let command = data.command.strip_prefix('/').unwrap_or(&data.command);
            command.clone_into(&mut self.command);
        }
    }
}

impl JavaEvent for PlayerCommandSendEvent {
    fn to_java(&self) -> Option<Event> {
        players::find(self.player.gameprofile.id)?;
        event(
            false,
            Data::PlayerCommandSend(events::PlayerCommandSendEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                commands: self.commands.clone(),
            }),
        )
    }

    fn apply(&mut self, _: bool, data: Data) {
        if let Data::PlayerCommandSend(data) = data {
            self.commands = data.commands;
        }
    }
}

impl JavaEvent for PlayerTabCompleteEvent {
    fn to_java(&self) -> Option<Event> {
        players::find(self.player.gameprofile.id)?;
        let completions = self
            .completions
            .iter()
            .map(|(text, tooltip)| events::Completion {
                text: text.clone(),
                tooltip: tooltip.as_ref().map(json).unwrap_or_default(),
            })
            .collect();
        event(
            self.cancelled,
            Data::AsyncTabComplete(events::AsyncTabCompleteEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                buffer: self.buffer.clone(),
                completions,
                handled: self.handled,
            }),
        )
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::AsyncTabComplete(data) = data {
            self.handled = data.handled;
            self.completions = data
                .completions
                .into_iter()
                .map(|completion| (completion.text, message::text(&completion.tooltip).ok()))
                .collect();
        }
    }

    fn lane(&self) -> Lane {
        Lane::Async(self.player.gameprofile.id)
    }
}

impl JavaEvent for PlayerServerFullCheckEvent {
    fn to_java(&self) -> Option<Event> {
        event(
            self.cancelled,
            Data::PlayerServerFullCheck(events::PlayerServerFullCheckEvent {
                player_uuid: Some(self.player_uuid.into()),
                player_name: self.player_name.clone(),
                kick_message: json(&self.kick_message),
            }),
        )
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerServerFullCheck(data) = data
            && let Ok(message) = message::text(&data.kick_message)
        {
            self.kick_message = message;
        }
    }
}

impl JavaEvent for PlayerConfigureEvent {
    fn to_java(&self) -> Option<Event> {
        let config = &self.config;
        let (host, port) = &self.server_address;
        event(
            false,
            Data::PlayerConfigure(events::PlayerConfigureEvent {
                player_uuid: Some(self.player_uuid.into()),
                player_name: self.player_name.clone(),
                client_address: self.address.ip().to_string(),
                client_port: self.address.port().into(),
                host: host.clone(),
                port: (*port).into(),
                locale: config.locale.clone(),
                view_distance: config.view_distance.get().into(),
                chat_visibility: config.chat_mode.clone() as i32,
                chat_colors: config.chat_colors,
                skin_parts: config.skin_parts.into(),
                is_right_handed: config.main_hand == Hand::Right,
                text_filtering: config.text_filtering,
                allows_listing: config.server_listing,
                kick_message: None,
            }),
        )
    }

    fn apply(&mut self, _: bool, data: Data) {
        if let Data::PlayerConfigure(data) = data
            && let Some(message) = data.kick_message
        {
            // Whatever the text says, the plugin wants them out.
            let message = message::text(&message);
            self.kick_message =
                Some(message.unwrap_or_else(|_| TextComponent::text("Disconnected")));
        }
    }

    /// Plugins load the data of the player from their databases here.
    fn lane(&self) -> Lane {
        Lane::Async(self.player_uuid)
    }
}

impl JavaEvent for ServerListPingEvent {
    fn to_java(&self) -> Option<Event> {
        let sample = self
            .sample
            .iter()
            .filter_map(|player| {
                Some(events::ListedPlayer {
                    id: Some(player.id.parse::<Uuid>().ok()?.into()),
                    name: player.name.clone(),
                })
            })
            .collect();
        let version = self.version.as_ref();
        event(
            self.cancelled,
            Data::ServerListPing(events::ServerListPingEvent {
                motd: json(&self.motd),
                max_players: self.max_players,
                num_players: self.num_players,
                favicon: self.favicon.clone(),
                host: self.hostname.clone(),
                port: self.port.into(),
                client_address: self.address.host().to_owned(),
                client_port: self.address.port().into(),
                client_protocol: self.client_protocol,
                version: version
                    .map(|version| version.name.clone())
                    .unwrap_or_default(),
                protocol: version.map(|version| version.protocol).unwrap_or_default(),
                sample,
                hides_players: self.hides_players,
            }),
        )
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::ServerListPing(data) = data else {
            return;
        };
        if let Ok(motd) = message::text(&data.motd) {
            self.motd = motd;
        }
        self.max_players = data.max_players;
        self.num_players = data.num_players;
        self.favicon = data.favicon;
        self.version = Some(Version {
            name: data.version,
            protocol: data.protocol,
        });
        self.sample = data
            .sample
            .into_iter()
            .filter_map(|player| {
                Some(Sample {
                    name: player.name,
                    id: player.id?.value,
                })
            })
            .collect();
        self.hides_players = data.hides_players;
    }

    /// Nobody waits for the main thread to see the server in the list.
    fn lane(&self) -> Lane {
        Lane::Async(Uuid::new_v4())
    }
}
