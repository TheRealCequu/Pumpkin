use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for packet compression.
///
/// Controls whether network packet compression is enabled and the compression parameters.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct CompressionConfig {
    /// Whether compression is enabled. Behind Velocity, `BungeeCord` or Vine it has no effect for
    /// Java players: the server sends everything to the proxy uncompressed.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Detailed compression settings.
    #[serde(flatten)]
    #[toml(flatten, with = toml_spanner::helper::flatten_any)]
    pub info: CompressionInfo,
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            info: CompressionInfo::default(),
        }
    }
}

/// Detailed information for packet compression settings.
///
/// Can also be used independently of the config.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct CompressionInfo {
    /// Packets smaller than this many bytes are not compressed. For Bedrock players the server
    /// compresses all of them for now.
    #[toml(default = Self::default().threshold)]
    #[setting(range = 0..=65535)]
    pub threshold: u32,
    /// How hard to compress, from 0 (not at all) over 1 (fast) to 9 (small).
    #[toml(default = Self::default().level)]
    #[setting(range = 0..=9)]
    pub level: u32,
}

impl Default for CompressionInfo {
    fn default() -> Self {
        Self {
            threshold: 256,
            level: 4,
        }
    }
}
