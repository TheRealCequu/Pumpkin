use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for in-game chat behaviour.
///
/// Controls chat formatting, display, and anti-spam protection.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct ChatConfig {
    /// How a chat message looks. `{DISPLAYNAME}` is the name, `{MESSAGE}` the message, and `&`
    /// starts a colour code. With `allow_chat_reports`, players who let the game show only secure
    /// chat see the bare message, without the format and the name.
    #[toml(default = Self::default().format)]
    #[setting(live)]
    pub format: String,
    /// Anti-spam protection settings for player chat and commands.
    #[toml(default = Self::default().anti_spam)]
    pub anti_spam: AntiSpamConfig,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            format: "<{DISPLAYNAME}> {MESSAGE}".to_string(),
            anti_spam: AntiSpamConfig::default(),
        }
    }
}

/// Configuration for chat and command anti-spam protection.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct AntiSpamConfig {
    /// Whether anti-spam protection is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// A player is kicked when their spam points go above this. Each message adds `message_cost`
    /// points, and `decay_per_tick` points go away every tick.
    #[toml(default = Self::default().spam_threshold)]
    #[setting(range = 20..)]
    pub spam_threshold: u32,
    /// The same as `spam_threshold`, in seconds and only for chat messages. It is used instead if it
    /// is set.
    #[serde(
        alias = "chat-spam-threshold-seconds",
        alias = "chat_spam_threshold_seconds"
    )]
    #[toml(default = Self::default().chat_spam_threshold_seconds, alias = "chat-spam-threshold-seconds")]
    #[setting(range = 1..)]
    pub chat_spam_threshold_seconds: Option<u32>,
    /// The same as `spam_threshold`, in seconds and only for commands. It is used instead if it is
    /// set.
    #[serde(
        alias = "command-spam-threshold-seconds",
        alias = "command_spam_threshold_seconds"
    )]
    #[toml(default = Self::default().command_spam_threshold_seconds, alias = "command-spam-threshold-seconds")]
    #[setting(range = 1..)]
    pub command_spam_threshold_seconds: Option<u32>,
    /// Spam points for each chat message or command. Vanilla uses 20.
    #[toml(default = Self::default().message_cost)]
    #[setting(range = 0..=1000)]
    pub message_cost: u32,
    /// Spam points that go away every tick. Vanilla uses 1.
    #[toml(default = Self::default().decay_per_tick)]
    pub decay_per_tick: u32,
    /// Whether operators/admins bypass the anti-spam check.
    #[toml(default = Self::default().ops_bypass)]
    pub ops_bypass: bool,
}

impl AntiSpamConfig {
    /// Resolves the effective chat threshold in ticks.
    #[must_use]
    pub fn chat_threshold_ticks(&self) -> u32 {
        self.chat_spam_threshold_seconds
            .map_or(self.spam_threshold, |seconds| seconds.saturating_mul(20))
    }

    /// Resolves the effective command threshold in ticks.
    #[must_use]
    pub fn command_threshold_ticks(&self) -> u32 {
        self.command_spam_threshold_seconds
            .map_or(self.spam_threshold, |seconds| seconds.saturating_mul(20))
    }
}

impl Default for AntiSpamConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            spam_threshold: 200,
            chat_spam_threshold_seconds: None,
            command_spam_threshold_seconds: None,
            message_cost: 20,
            decay_per_tick: 1,
            ops_bypass: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_chat_config() {
        let config = ChatConfig::default();
        assert_eq!(config.format, "<{DISPLAYNAME}> {MESSAGE}");
        assert!(config.anti_spam.enabled);
        assert_eq!(config.anti_spam.spam_threshold, 200);
        assert_eq!(config.anti_spam.chat_spam_threshold_seconds, None);
        assert_eq!(config.anti_spam.command_spam_threshold_seconds, None);
        assert_eq!(config.anti_spam.message_cost, 20);
        assert_eq!(config.anti_spam.decay_per_tick, 1);
        assert!(config.anti_spam.ops_bypass);
    }

    #[test]
    fn deserialize_custom_anti_spam() {
        let toml_str = r#"
            format = "<{NAME}> {MESSAGE}"
            [anti_spam]
            enabled = false
            spam_threshold = 100
            chat-spam-threshold-seconds = 5
            command-spam-threshold-seconds = 7
            message_cost = 10
            decay_per_tick = 2
            ops_bypass = false
        "#;
        let config: ChatConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.format, "<{NAME}> {MESSAGE}");
        assert!(!config.anti_spam.enabled);
        assert_eq!(config.anti_spam.spam_threshold, 100);
        assert_eq!(config.anti_spam.chat_spam_threshold_seconds, Some(5));
        assert_eq!(config.anti_spam.command_spam_threshold_seconds, Some(7));
        assert_eq!(config.anti_spam.message_cost, 10);
        assert_eq!(config.anti_spam.decay_per_tick, 2);
        assert!(!config.anti_spam.ops_bypass);
        assert_eq!(config.anti_spam.chat_threshold_ticks(), 100);
        assert_eq!(config.anti_spam.command_threshold_ticks(), 140);
    }
}
