//! Events of worlds. `WorldEvents.java` is the other half.

use std::time::Duration;

use pumpkin_core::plugin::{
    Payload,
    world::{
        chunk_load::ChunkLoad,
        chunk_unload::ChunkUnloadEvent,
        lightning_strike::{LightningCause, LightningStrikeEvent},
        spawn_change::SpawnChangeEvent,
        time_skip::{TimeSkipEvent, TimeSkipReason},
        weather_change::{ThunderChangeEvent, WeatherCause, WeatherChangeEvent},
        world_init::WorldInitEvent,
        world_load::WorldUnloadEvent,
        world_save::WorldSaveEvent,
    },
};

use super::{Connection, JavaEvent, Lane, fire, listen};
use crate::Bridge;
use crate::proto::patchbukkit::events::{self, Event, event::Data};

pub const EVENTS: &[Connection] = &[
    ("org.bukkit.event.world.ChunkLoadEvent", listen::<ChunkLoad>),
    (
        "org.bukkit.event.world.ChunkUnloadEvent",
        listen::<ChunkUnloadEvent>,
    ),
    (
        "org.bukkit.event.world.WorldSaveEvent",
        listen::<WorldSaveEvent>,
    ),
    (
        "org.bukkit.event.weather.LightningStrikeEvent",
        listen::<LightningStrikeEvent>,
    ),
    (
        "org.bukkit.event.weather.ThunderChangeEvent",
        listen::<ThunderChangeEvent>,
    ),
    (
        "org.bukkit.event.weather.WeatherChangeEvent",
        listen::<WeatherChangeEvent>,
    ),
    (
        "org.bukkit.event.world.ClockTimeSkipEvent",
        listen::<TimeSkipEvent>,
    ),
    (
        "org.bukkit.event.world.TimeSkipEvent",
        listen::<TimeSkipEvent>,
    ),
    (
        "org.bukkit.event.world.SpawnChangeEvent",
        listen::<SpawnChangeEvent>,
    ),
    (
        "org.bukkit.event.world.WorldUnloadEvent",
        listen::<WorldUnloadEvent>,
    ),
];

/// Loading a world takes Java a moment. A plugin that hangs must not keep the world waiting.
const WORLD_PATIENCE: Duration = Duration::from_secs(60);

/// Java has to know every world, whether plugins ask or not.
pub fn always_listen() {
    listen::<WorldInitEvent>();
    listen::<WorldUnloadEvent>();
}

/// Tells Java the worlds that came while it started. It makes no difference for those that it
/// knows.
pub async fn tell_all(bridge: &Bridge) {
    for world in bridge.server.worlds.load().iter() {
        let event = WorldInitEvent::new(world.clone()).to_java();
        if let Some(event) = event {
            fire(
                bridge,
                WorldInitEvent::get_name_static(),
                &event,
                Lane::Main,
            )
            .await;
        }
    }
}

impl JavaEvent for WorldInitEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: false,
            data: Some(Data::WorldInit(events::WorldInitEvent {
                world_uuid: Some(self.world.uuid.into()),
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}

    fn patience(&self) -> Option<Duration> {
        Some(WORLD_PATIENCE)
    }

    fn unanswered(&mut self) {
        self.problem = Some("the Java plugins didn't take it, see the log".to_owned());
    }
}

impl JavaEvent for WorldUnloadEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: false,
            data: Some(Data::WorldUnload(events::WorldUnloadEvent {
                world_uuid: Some(self.world.uuid.into()),
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}

impl JavaEvent for ChunkLoad {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: false,
            data: Some(Data::ChunkLoad(events::ChunkLoad {
                world_uuid: Some(self.world.uuid.into()),
                chunk_x: self.chunk_pos.x,
                chunk_z: self.chunk_pos.y,
                new: self.is_new,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}

impl JavaEvent for ChunkUnloadEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: false,
            data: Some(Data::ChunkUnload(events::ChunkUnloadEvent {
                world_uuid: Some(self.world.uuid.into()),
                chunk_x: self.chunk_pos.x,
                chunk_z: self.chunk_pos.y,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}

impl JavaEvent for WorldSaveEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: false,
            data: Some(Data::WorldSave(events::WorldSaveEvent {
                world_uuid: Some(self.world.uuid.into()),
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}

/// The causes and reasons with their names in Java.
pub const WEATHER_CAUSES: [(WeatherCause, &str); 5] = [
    (WeatherCause::Natural, "NATURAL"),
    (WeatherCause::Command, "COMMAND"),
    (WeatherCause::Sleep, "SLEEP"),
    (WeatherCause::Plugin, "PLUGIN"),
    (WeatherCause::Unknown, "UNKNOWN"),
];

pub const LIGHTNING_CAUSES: [(LightningCause, &str); 8] = [
    (LightningCause::Command, "COMMAND"),
    (LightningCause::Custom, "CUSTOM"),
    (LightningCause::Spawner, "SPAWNER"),
    (LightningCause::Trident, "TRIDENT"),
    (LightningCause::Trap, "TRAP"),
    (LightningCause::Weather, "WEATHER"),
    (LightningCause::Enchantment, "ENCHANTMENT"),
    (LightningCause::Unknown, "UNKNOWN"),
];

const SKIP_REASONS: [(TimeSkipReason, &str); 3] = [
    (TimeSkipReason::Command, "COMMAND"),
    (TimeSkipReason::NightSkip, "NIGHT_SKIP"),
    (TimeSkipReason::Custom, "CUSTOM"),
];

fn name<T: PartialEq>(names: &[(T, &str)], value: &T) -> String {
    names
        .iter()
        .find(|(known, _)| known == value)
        .map_or_else(String::new, |(_, name)| (*name).to_owned())
}

/// The value with this name in Java.
pub fn named<T: Copy>(names: &[(T, &str)], name: &str) -> Option<T> {
    names
        .iter()
        .find(|(_, known)| *known == name)
        .map(|(value, _)| *value)
}

impl JavaEvent for WeatherChangeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::WeatherChange(events::WeatherChangeEvent {
                world_uuid: Some(self.world.uuid.into()),
                to_weather_state: self.to_weather_state,
                cause: name(&WEATHER_CAUSES, &self.cause),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for ThunderChangeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::ThunderChange(events::ThunderChangeEvent {
                world_uuid: Some(self.world.uuid.into()),
                to_thunder_state: self.to_thunder_state,
                cause: name(&WEATHER_CAUSES, &self.cause),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for LightningStrikeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::LightningStrike(events::LightningStrikeEvent {
                pos_x: self.position.x,
                pos_y: self.position.y,
                pos_z: self.position.z,
                is_effect: self.is_effect,
                world_uuid: Some(self.world.uuid.into()),
                cause: name(&LIGHTNING_CAUSES, &self.cause),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for TimeSkipEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::TimeSkip(events::TimeSkipEvent {
                skip_amount: self.skip_amount,
                world_uuid: Some(self.world.uuid.into()),
                reason: name(&SKIP_REASONS, &self.reason),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::TimeSkip(data) = data {
            self.skip_amount = data.skip_amount;
        }
    }
}

impl JavaEvent for SpawnChangeEvent {
    fn to_java(&self) -> Option<Event> {
        let (previous, new) = (self.previous_position.0, self.new_position.0);
        Some(Event {
            cancelled: false,
            data: Some(Data::SpawnChange(events::SpawnChangeEvent {
                world_uuid: Some(self.world.uuid.into()),
                previous_position_x: previous.x,
                previous_position_y: previous.y,
                previous_position_z: previous.z,
                previous_yaw: self.previous_yaw,
                previous_pitch: self.previous_pitch,
                new_position_x: new.x,
                new_position_y: new.y,
                new_position_z: new.z,
                new_yaw: self.new_yaw,
                new_pitch: self.new_pitch,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, _data: Data) {}
}
