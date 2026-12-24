use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for proxy support.
///
/// Allows integration with proxy servers like Velocity and `BungeeCord`.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct ProxyConfig {
    /// Whether proxy support is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Whether Velocity, `BungeeCord` or Vine checks the accounts of the players. Commands like
    /// /whitelist, /ban and /op then ask Mojang who a player is that never joined. Turn it off if
    /// the proxy itself lets anybody in under any name.
    #[toml(default = Self::default().online_mode)]
    #[setting(live)]
    pub online_mode: bool,
    /// Configuration for `HAProxy` PROXY protocol integration.
    #[toml(default = Self::default().haproxy)]
    pub haproxy: HAProxyConfig,
    /// Configuration for Velocity proxy integration.
    #[toml(default = Self::default().velocity)]
    pub velocity: VelocityConfig,
    /// Configuration for `BungeeCord` proxy integration.
    #[toml(default = Self::default().bungeecord)]
    pub bungeecord: BungeeCordConfig,
    /// Configuration for Vine modern proxy integration with Ed25519 authentication.
    #[toml(default = Self::default().vine)]
    pub vine: VineConfig,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            online_mode: true,
            haproxy: HAProxyConfig::default(),
            velocity: VelocityConfig::default(),
            bungeecord: BungeeCordConfig::default(),
            vine: VineConfig::default(),
        }
    }
}

impl ProxyConfig {
    /// Whether a proxy says who the players are.
    #[must_use]
    pub const fn forwards_players(&self) -> bool {
        self.enabled && (self.velocity.enabled || self.bungeecord.enabled || self.vine.enabled)
    }
}

/// Configuration for `HAProxy` PROXY protocol integration.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct HAProxyConfig {
    /// Accepts players through `HAProxy`. Nobody can join without it then.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
}

/// Configuration for `BungeeCord` proxy integration.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct BungeeCordConfig {
    /// Accepts players through `BungeeCord`. Without the secret, only
    /// the proxy may reach the port of this server, or anybody can join under any name.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Shared secret for authenticating connections from the `BungeeCord`
    /// proxy, as provided by the `BungeeGuard` plugin. When set, the forwarded
    /// profile properties must contain a `bungeeguard-token` property holding
    /// this secret, otherwise the connection is rejected. This also blocks
    /// players connecting directly instead of through the proxy.
    #[toml(default = Self::default().secret)]
    #[setting(secret)]
    pub secret: String,
}

/// Configuration for Velocity proxy integration.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct VelocityConfig {
    /// Accepts players through Velocity. Set the secret too, or nobody can join.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Shared secret for authenticating connections from the Velocity proxy.
    #[toml(default = Self::default().secret)]
    #[setting(secret)]
    pub secret: String,
}

/// Configuration for Vine proxy integration with Ed25519 authentication and replay protection.
#[derive(Deserialize, Serialize, Default, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct VineConfig {
    /// Accepts players through Vine. Set `public_key` or the secret too, or nobody can join.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Ed25519 public key (64 hex characters) of the Vine proxy.
    /// Backend only needs this public key to verify forwarded player identities.
    #[toml(default = Self::default().public_key)]
    pub public_key: String,
    /// Optional shared secret string. If provided and `public_key` is empty,
    /// the public key is automatically derived from this secret.
    #[toml(default = Self::default().secret)]
    #[setting(secret)]
    pub secret: String,
}
