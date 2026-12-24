use crate::world::World;
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::java::client::play::{CGameEvent, GameEvent};
use pumpkin_world::level::LevelFolder;
use pumpkin_world::world_info::data_files::{read_weather, take_saved_data};
use rand::RngExt;

pub const SAVE_FILE: &str = "weather.dat";

// Weather timing constants
const RAIN_DELAY_MIN: i32 = 12_000;
const RAIN_DELAY_MAX: i32 = 180_000;
const RAIN_DURATION_MIN: i32 = 12_000;
const RAIN_DURATION_MAX: i32 = 24_000;
const THUNDER_DELAY_MIN: i32 = 12_000;
const THUNDER_DELAY_MAX: i32 = 180_000;
const THUNDER_DURATION_MIN: i32 = 3_600;
const THUNDER_DURATION_MAX: i32 = 15_600;

const WEATHER_TRANSITION_SPEED: f32 = 0.01;

pub struct Weather {
    pub clear_weather_time: i32,
    pub raining: bool,
    pub rain_time: i32,
    pub thundering: bool,
    pub thunder_time: i32,

    pub rain_level: f32,
    pub old_rain_level: f32,
    pub thunder_level: f32,
    pub old_thunder_level: f32,

    pub weather_cycle_enabled: bool,
}

impl Default for Weather {
    fn default() -> Self {
        Self::new()
    }
}

impl Weather {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            clear_weather_time: 0,
            raining: false,
            rain_time: 0,
            thundering: false,
            thunder_time: 0,
            rain_level: 0.0,
            old_rain_level: 0.0,
            thunder_level: 0.0,
            old_thunder_level: 0.0,
            weather_cycle_enabled: true,
        }
    }

    /// The saved weather of a dimension. Older worlds have the one of the Overworld in their
    /// main folder.
    #[must_use]
    pub fn load(folder: &LevelFolder, is_overworld: bool) -> Self {
        take_saved_data(&folder.dim_folder, SAVE_FILE, Self::from_nbt).unwrap_or_else(|| {
            if !is_overworld {
                return Self::new();
            }
            let saved = read_weather(&folder.root_folder);
            Self::saved(
                saved.clear_weather_time,
                (saved.raining, saved.rain_time),
                (saved.thundering, saved.thunder_time),
            )
        })
    }

    fn from_nbt(data: &NbtCompound) -> Option<Self> {
        Some(Self::saved(
            data.get_int("clear_weather_time")?,
            (data.get_bool("raining")?, data.get_int("rain_time")?),
            (data.get_bool("thundering")?, data.get_int("thunder_time")?),
        ))
    }

    /// Vanilla `prepareWeather`: the sky doesn't darken again after a start.
    fn saved(clear_weather_time: i32, rain: (bool, i32), thunder: (bool, i32)) -> Self {
        let level = |on: bool| if on { 1.0 } else { 0.0 };
        let (rain_level, thunder_level) = (level(rain.0), level(rain.0 && thunder.0));
        Self {
            clear_weather_time,
            raining: rain.0,
            rain_time: rain.1,
            thundering: thunder.0,
            thunder_time: thunder.1,
            rain_level,
            old_rain_level: rain_level,
            thunder_level,
            old_thunder_level: thunder_level,
            ..Self::new()
        }
    }

    #[must_use]
    pub fn to_nbt(&self) -> NbtCompound {
        let mut data = NbtCompound::new();
        data.put_int("clear_weather_time", self.clear_weather_time);
        data.put_int("rain_time", self.rain_time);
        data.put_int("thunder_time", self.thunder_time);
        data.put_bool("raining", self.raining);
        data.put_bool("thundering", self.thundering);
        data
    }

    pub fn set_weather_parameters(
        &mut self,
        world: &World,
        clear_time: i32,
        rain_time: i32,
        raining: bool,
        thundering: bool,
    ) {
        self.clear_weather_time = clear_time;
        self.rain_time = rain_time;
        self.thunder_time = rain_time;
        self.thundering = thundering;
        self.set_raining(world, raining);
    }

    pub(in crate::world) fn set_raining(&mut self, world: &World, raining: bool) {
        let was_raining = self.raining;
        self.raining = raining;
        if was_raining != raining {
            if was_raining {
                world.broadcast_packet_all(&CGameEvent::new(GameEvent::EndRaining, 0.0));
            } else {
                world.broadcast_packet_all(&CGameEvent::new(GameEvent::BeginRaining, 0.0));
            }
        }
    }

    /// Moves the rain and thunder levels towards the weather.
    pub fn tick_levels(&mut self, world: &World) {
        if !world.can_have_weather() {
            return;
        }
        // Update visual transitions
        self.old_rain_level = self.rain_level;
        self.old_thunder_level = self.thunder_level;

        if self.raining {
            self.rain_level = (self.rain_level + WEATHER_TRANSITION_SPEED).min(1.0);
        } else {
            self.rain_level = (self.rain_level - WEATHER_TRANSITION_SPEED).max(0.0);
        }

        if self.thundering {
            self.thunder_level = (self.thunder_level + WEATHER_TRANSITION_SPEED).min(1.0);
        } else {
            self.thunder_level = (self.thunder_level - WEATHER_TRANSITION_SPEED).max(0.0);
        }

        // Broadcast level changes if needed
        if (self.old_rain_level - self.rain_level).abs() > f32::EPSILON {
            world.broadcast_packet_all(&CGameEvent::new(
                GameEvent::RainLevelChange,
                self.rain_level,
            ));
        }

        if (self.old_thunder_level - self.thunder_level).abs() > f32::EPSILON {
            world.broadcast_packet_all(&CGameEvent::new(
                GameEvent::ThunderLevelChange,
                self.thunder_level,
            ));
        }
    }

    pub(in crate::world) fn should_advance_cycle(&self, world: &World) -> bool {
        self.weather_cycle_enabled && world.level_info.load().game_rules.advance_weather
    }

    /// Counts the weather down and returns whether it shall rain and thunder now. The plugins
    /// are asked before that happens.
    #[must_use]
    pub fn advance_cycle(&mut self) -> (bool, bool) {
        let (mut raining, mut thundering) = (self.raining, self.thundering);
        if self.clear_weather_time > 0 {
            self.clear_weather_time -= 1;
            self.thunder_time = i32::from(!self.thundering);
            self.rain_time = i32::from(!self.raining);
            thundering = false;
            raining = false;
        } else {
            // Handle thunder timing
            if self.thunder_time > 0 {
                self.thunder_time -= 1;
                if self.thunder_time == 0 {
                    thundering = !thundering;
                }
            } else if self.thundering {
                self.thunder_time =
                    rand::rng().random_range(THUNDER_DURATION_MIN..=THUNDER_DURATION_MAX);
            } else {
                self.thunder_time = rand::rng().random_range(THUNDER_DELAY_MIN..=THUNDER_DELAY_MAX);
            }

            // Handle rain timing
            if self.rain_time > 0 {
                self.rain_time -= 1;
                if self.rain_time == 0 {
                    raining = !raining;
                }
            } else if self.raining {
                self.rain_time = rand::rng().random_range(RAIN_DURATION_MIN..=RAIN_DURATION_MAX);
            } else {
                self.rain_time = rand::rng().random_range(RAIN_DELAY_MIN..=RAIN_DELAY_MAX);
            }
        }
        (raining, thundering)
    }
}

impl Clone for Weather {
    fn clone(&self) -> Self {
        Self {
            clear_weather_time: self.clear_weather_time,
            raining: self.raining,
            rain_time: self.rain_time,
            thundering: self.thundering,
            thunder_time: self.thunder_time,
            rain_level: self.rain_level,
            old_rain_level: self.old_rain_level,
            thunder_level: self.thunder_level,
            old_thunder_level: self.old_thunder_level,
            weather_cycle_enabled: self.weather_cycle_enabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use pumpkin_data::game_rules::{GameRule, GameRuleValue};

    use super::Weather;
    use crate::entity::ai::test_support::world;

    #[tokio::test]
    async fn countdowns_follow_advance_weather_rule() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let mut weather = Weather::new();
        weather.set_weather_parameters(&world, 0, 2, true, true);

        world.set_game_rule(&GameRule::AdvanceWeather, GameRuleValue::Bool(false));
        assert!(!weather.should_advance_cycle(&world));

        world.set_game_rule(&GameRule::AdvanceWeather, GameRuleValue::Bool(true));
        assert!(weather.should_advance_cycle(&world));
        assert_eq!(weather.advance_cycle(), (true, true));
        assert_eq!((weather.rain_time, weather.thunder_time), (1, 1));
        assert_eq!(weather.advance_cycle(), (false, false));

        world.level.shutdown().await;
        Ok(())
    }
}
