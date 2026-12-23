use serde::{Deserialize, Serialize};

/// Fixes for bugs of the vanilla server. `mc<number>` is the bug's number in Mojang's issue
/// tracker.
#[derive(Deserialize, Serialize, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct VanillaFixesConfig {
    /// A piercing arrow hits entities in the order it reaches them, not in the order of their
    /// feet positions.
    #[toml(default = Self::default().use_hit_location_for_piercing_arrows)]
    pub use_hit_location_for_piercing_arrows: bool,
}

impl Default for VanillaFixesConfig {
    fn default() -> Self {
        Self {
            use_hit_location_for_piercing_arrows: true,
        }
    }
}
