use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Fixes for bugs of the vanilla server. `mc<number>` is the bug's number in Mojang's issue
/// tracker.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct VanillaFixesConfig {
    /// A piercing arrow hits entities in the order it reaches them, not in the order of their
    /// feet positions.
    #[toml(default = Self::default().use_hit_location_for_piercing_arrows)]
    pub use_hit_location_for_piercing_arrows: bool,
    /// A firework rocket keeps boosting a glider in the void.
    #[toml(default = Self::default().mc261810)]
    pub mc261810: bool,
    /// Steps and falls on a block of raw copper sound like copper, not like stone.
    #[toml(default = Self::default().mc223153)]
    pub mc223153: bool,
    /// Spiders narrower than a block stop at their goal instead of spinning around it.
    #[toml(default = Self::default().mc94054)]
    pub mc94054: bool,
    /// The raid horn follows the hostile creatures volume, not the friendly creatures one.
    #[toml(default = Self::default().mc245394)]
    pub mc245394: bool,
    /// Shulker bullets show their explosion when they hit an entity too, not only on blocks.
    #[toml(default = Self::default().mc227337)]
    pub mc227337: bool,
    /// Shulker bullets leave bubbles in water.
    #[toml(default = Self::default().mc221257)]
    pub mc221257: bool,
    /// Lightning doesn't destroy the drops of the mobs it kills.
    #[toml(default = Self::default().mc206922)]
    pub mc206922: bool,
    /// Dying pufferfish don't sting players.
    #[toml(default = Self::default().mc155509)]
    pub mc155509: bool,
    /// Armor stands show break particles when an explosion destroys them.
    #[toml(default = Self::default().mc132878)]
    pub mc132878: bool,
    /// Skeletons and illusioners look up and down at their target while they strafe.
    #[toml(default = Self::default().mc121706)]
    pub mc121706: bool,
    /// Firework rockets stop boosting a glider who switches to spectator mode.
    #[toml(default = Self::default().mc119754)]
    pub mc119754: bool,
    /// Death messages credit the player whose fishing rod pulled the victim to its death.
    #[toml(default = Self::default().mc100991)]
    pub mc100991: bool,
    /// Depth strider doesn't slow down a riptide trident.
    #[toml(default = Self::default().mc136249)]
    pub mc136249: bool,
}

impl Default for VanillaFixesConfig {
    fn default() -> Self {
        Self {
            use_hit_location_for_piercing_arrows: true,
            mc261810: true,
            mc223153: true,
            mc94054: true,
            mc245394: true,
            mc227337: true,
            mc221257: true,
            mc206922: true,
            mc155509: true,
            mc132878: true,
            mc121706: true,
            mc119754: true,
            mc100991: true,
            mc136249: true,
        }
    }
}
