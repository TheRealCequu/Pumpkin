use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Splits every world into regions of nearby active chunks that tick independently of each other.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(restart)]
pub struct RegionThreadingConfig {
    /// Whether regions tick on their own threads. When off, all worlds share one tick, except for
    /// `whole_worlds`.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Number of threads the regions run on. 0 picks three quarters of the CPU cores.
    #[toml(default = Self::default().threads)]
    #[setting(range = 0..=256)]
    pub threads: usize,
    /// Worlds that are not split, like `["spawn"]`. Each one is a single region with a thread of
    /// its own, on top of `threads`. The whole world ticks on it, as plugins know it from Paper.
    /// `"*"` stands for every world.
    ///
    /// A world goes by the name of its folder or by its key, with or without `minecraft:`, in
    /// upper or lower case: `"world"` or `"overworld"`, `"the_nether"`, `"spawn"`. Worlds that a
    /// plugin creates later count too.
    ///
    /// This also works with `enabled = false`. The other worlds then share one tick, without
    /// these.
    #[toml(default = Self::default().whole_worlds)]
    pub whole_worlds: Vec<String>,
}

impl Default for RegionThreadingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threads: 0,
            whole_worlds: Vec::new(),
        }
    }
}
