use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for player-versus-player mechanics.
///
/// Controls whether PVP is enabled, combat effects, and player protections.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct PVPConfig {
    /// Whether players can hurt each other, also with arrows and wolves. The game rule `pvp` has to
    /// allow it too.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Whether to show the red hurt animation and FOV bobbing when hit.
    #[toml(default = Self::default().hurt_animation)]
    pub hurt_animation: bool,
    /// Whether players in creative mode are protected from PVP.
    #[toml(default = Self::default().protect_creative)]
    pub protect_creative: bool,
    /// Whether knockback from attacks is applied.
    #[toml(default = Self::default().knockback)]
    pub knockback: bool,
    /// Whether players see the arms of others swing.
    #[toml(default = Self::default().swing)]
    pub swing: bool,
    /// Ender pearls thrown by hand fly exactly where the player looks, without vanilla's
    /// random spread.
    #[toml(default = Self::default().disable_ender_pearl_spread)]
    pub disable_ender_pearl_spread: bool,
    /// Players keep moving after an ender pearl teleport instead of stopping.
    #[toml(default = Self::default().keep_ender_pearl_momentum)]
    pub keep_ender_pearl_momentum: bool,
    /// Lets ender pearls hit wind charges and fireballs that cross their path, even when both
    /// are too fast for vanilla's check.
    #[toml(default = Self::default().precise_pearl_catches)]
    pub precise_pearl_catches: bool,
    /// Sends the position of moving projectiles every tick instead of every 10 to 20 ticks. Counts
    /// for projectiles shot from now on.
    #[toml(default = Self::default().track_moving_projectiles_every_tick)]
    pub track_moving_projectiles_every_tick: bool,
    /// Sends a hit between players at once instead of at the end of the tick.
    #[toml(default = Self::default().flush_location_while_knockback)]
    pub flush_location_while_knockback: bool,
}

impl Default for PVPConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hurt_animation: true,
            protect_creative: true,
            knockback: true,
            swing: true,
            disable_ender_pearl_spread: true,
            keep_ender_pearl_momentum: true,
            precise_pearl_catches: true,
            track_moving_projectiles_every_tick: true,
            flush_location_while_knockback: true,
        }
    }
}
