use serde::{Deserialize, Serialize};

/// Splits every world into regions of nearby active chunks that tick independently of each other.
#[derive(Deserialize, Serialize, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct RegionThreadingConfig {
    /// Whether regions tick on their own threads. When off, all worlds share one tick.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Number of region threads. 0 picks three quarters of the CPU cores.
    #[toml(default = Self::default().threads)]
    pub threads: usize,
}

impl Default for RegionThreadingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threads: 0,
        }
    }
}
