use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for player data persistence.
///
/// Controls whether player data is saved and the save interval.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct PlayerDataConfig {
    /// Whether saving player data is enabled.
    #[toml(default = Self::default().save_player_data)]
    #[setting(restart)]
    pub save_player_data: bool,
    /// Saves the players every this many seconds.
    #[toml(default = Self::default().save_player_cron_interval)]
    #[setting(live, range = 10..)]
    pub save_player_cron_interval: u64,
}

impl Default for PlayerDataConfig {
    fn default() -> Self {
        Self {
            save_player_data: true,
            save_player_cron_interval: 300,
        }
    }
}
