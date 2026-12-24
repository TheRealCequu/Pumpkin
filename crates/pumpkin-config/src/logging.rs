use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for server logging behavior.
///
/// Controls log output, formatting, and file settings.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(restart)]
pub struct LoggingConfig {
    /// Whether logging is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// The least important messages that go to the console and the log file. Keep `info` on a
    /// hosting panel, as the panel waits for a message that `warn`, `error` and `off` leave out.
    #[toml(default = Self::default().level)]
    #[setting(choices = ["off", "error", "warn", "info", "debug", "trace"])]
    pub level: String,
    /// Whether to include thread names in log output.
    #[toml(default = Self::default().threads)]
    pub threads: bool,
    /// Whether to include thread IDs in log output.
    #[toml(default = Self::default().thread_ids)]
    pub thread_ids: bool,
    /// Whether to include target (module/component path) in log output.
    #[toml(default = Self::default().target)]
    pub target: bool,
    /// Whether to enable coloured log output.
    #[toml(default = Self::default().color)]
    pub color: bool,
    /// Whether to include timestamps in log entries.
    #[toml(default = Self::default().timestamp)]
    pub timestamp: bool,
    /// Format description for timestamps (using `time` format description syntax).
    #[toml(default = Self::default().timestamp_format)]
    pub timestamp_format: String,
    /// The name of the log file in the folder `logs`. Leave it empty for no log file.
    #[toml(default = Self::default().file)]
    #[setting(console)]
    pub file: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: "info".to_string(),
            threads: false,
            thread_ids: false,
            target: false,
            color: true,
            timestamp: true,
            timestamp_format: "[hour]:[minute]:[second]".to_string(),
            file: "latest.log".to_string(),
        }
    }
}
