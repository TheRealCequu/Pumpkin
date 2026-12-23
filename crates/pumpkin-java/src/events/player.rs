//! Events of players. `PlayerEvents.java` is the other half.

use pumpkin_core::plugin::player::async_player_pre_login::AsyncPlayerPreLoginEvent;
use pumpkin_data::packet::CURRENT_MC_VERSION;

use super::{JavaEvent, Lane, listen};
use crate::{
    calls::message,
    proto::patchbukkit::events::{self, Event, event::Data},
};

pub fn connect(class: &str) -> bool {
    match class {
        "org.bukkit.event.player.AsyncPlayerPreLoginEvent" => listen::<AsyncPlayerPreLoginEvent>(),
        _ => return false,
    }
    true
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
                    kick_message: self.kick_message.to_json_for_version(&CURRENT_MC_VERSION),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::AsyncPlayerPreLogin(data) = data
            && let Ok(message) = message::text(&data.kick_message)
        {
            self.kick_message = message;
        }
    }

    /// Plugins load the data of the player from their databases here.
    fn lane(&self) -> Lane {
        Lane::Async(self.player_uuid)
    }
}
