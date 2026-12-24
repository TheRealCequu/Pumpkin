use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for client packet rate limiting.
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct PacketLimiterConfig {
    /// Whether the packet rate limiter is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// How many messages a player's game may send per second. The server makes players over it wait
    /// and kicks them if it doesn't stop. 0 turns the limit off.
    #[serde(alias = "max-packet-rate")]
    #[toml(default = Self::default().max_packet_rate, alias = "max-packet-rate")]
    #[setting(range = 0..)]
    pub max_packet_rate: f64,
    /// How many messages a player's game may send at once before the limit counts, at least 50.
    #[serde(alias = "burst-capacity")]
    #[toml(default = Self::default().burst_capacity, alias = "burst-capacity")]
    #[setting(range = 50..)]
    pub burst_capacity: f64,
    /// Kick message when a client exceeds the packet rate limit.
    #[serde(alias = "kick-message")]
    #[toml(default = Self::default().kick_message, alias = "kick-message")]
    #[setting(multiline)]
    pub kick_message: String,
}

impl Default for PacketLimiterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_packet_rate: 500.0,
            burst_capacity: 500.0,
            kick_message: "Kicked for spamming packets".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_parsing_with_kebab_case() {
        let toml_str = r#"
            enabled = true
            max-packet-rate = 300.0
            burst-capacity = 100.0
            kick-message = "Stop spamming"
        "#;
        let config: PacketLimiterConfig = toml::from_str(toml_str).unwrap();
        assert!(config.enabled);
        assert!((config.max_packet_rate - 300.0).abs() < f64::EPSILON);
        assert!((config.burst_capacity - 100.0).abs() < f64::EPSILON);
        assert_eq!(config.kick_message, "Stop spamming");
    }

    #[test]
    fn toml_parsing_with_snake_case() {
        let toml_str = r#"
            enabled = true
            max_packet_rate = 500.0
            burst_capacity = 500.0
            kick_message = "Kicked for spamming packets"
        "#;
        let config: PacketLimiterConfig = toml::from_str(toml_str).unwrap();
        assert!(config.enabled);
        assert!((config.max_packet_rate - 500.0).abs() < f64::EPSILON);
        assert!((config.burst_capacity - 500.0).abs() < f64::EPSILON);
        assert_eq!(config.kick_message, "Kicked for spamming packets");
    }
}
