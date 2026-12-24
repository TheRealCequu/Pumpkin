use crate::{AuthenticationConfig, BookSizeConfig, CompressionConfig, PacketLimiterConfig};
use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::num::NonZero;
use toml_spanner::{Context, Failed, FromToml, Item};

/// Configuration for Java Edition client connections.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "players who join from now on")]
pub struct JavaConfig {
    /// Whether players with Minecraft Java Edition can join.
    #[toml(default = Self::default().enabled)]
    #[setting(restart)]
    pub enabled: bool,
    /// The address and port for Java Edition. 0.0.0.0 means every address of the machine.
    #[toml(default = Self::default().address, with = toml_spanner::helper::parse_string)]
    #[setting(restart, console)]
    pub address: SocketAddr,
    /// Encrypts the connection. Needed for `online_mode`.
    #[toml(default = Self::default().encryption)]
    pub encryption: bool,
    /// Only lets players with a bought Minecraft account in. While it is off, anybody can join under
    /// any name, also under that of an operator, unless a proxy checks the accounts. Changing it
    /// gives every player a new identity, so they lose their items and rights.
    #[toml(default = Self::default().online_mode)]
    pub online_mode: bool,
    /// Java players can't join while this many players, Java and Bedrock together, are online. 0
    /// means no limit.
    #[toml(default = Self::default().max_players)]
    #[setting(live)]
    pub max_players: u32,
    /// Whether players with Minecraft 26.3 and 26.4 can join too. They see something similar in
    /// place of what their version doesn't have.
    #[toml(default = Self::default().older_versions)]
    pub older_versions: bool,
    /// How many chunks far players can see.
    #[toml(default = Self::default().view_distance, with = crate::toml_adapters::serde_value)]
    #[setting(live, range = 2..=crate::MAX_VIEW_DISTANCE)]
    pub view_distance: NonZero<u8>,
    /// How many chunks around each player mobs, plants and redstone run in, for Bedrock players
    /// too. Higher values cost a lot of performance.
    #[toml(default = Self::default().simulation_distance, with = crate::toml_adapters::serde_value)]
    #[setting(live, range = 2..=crate::MAX_SIMULATION_DISTANCE)]
    pub simulation_distance: NonZero<u8>,
    /// Seconds between two checks whether a player is still there. Who doesn't answer for twice as
    /// long is kicked.
    #[serde(
        alias = "keep-alive-time",
        alias = "keep_alive_interval",
        alias = "keep-alive-interval"
    )]
    #[toml(default = Self::default().keep_alive_time, alias = "keep-alive-time", alias = "keep_alive_interval", alias = "keep-alive-interval")]
    #[setting(range = 5..=300)]
    pub keep_alive_time: u64,
    /// Java Edition packet compression settings.
    #[toml(default = Self::default().compression)]
    pub compression: CompressionConfig,
    /// The text below the name of the server in the list of servers, with at most 2000 characters.
    #[toml(default = Self::default().motd)]
    #[setting(live, multiline)]
    pub motd: String,
    /// Authentication settings for client connections.
    #[toml(default = Self::default().authentication)]
    pub authentication: AuthenticationConfig,
    /// Packet rate limiting settings.
    #[toml(default = Self::default().packet_limiter)]
    pub packet_limiter: PacketLimiterConfig,
    /// Byte limits for books edited by clients.
    #[toml(default = Self::default().book_size)]
    pub book_size: BookSizeConfig,
}

impl Default for JavaConfig {
    fn default() -> Self {
        let address = "0.0.0.0:25565"
            .parse()
            .unwrap_or_else(|_| std::net::SocketAddr::from(([0, 0, 0, 0], 25565)));
        let view_distance = NonZero::new(10).unwrap_or(NonZero::<u8>::MIN);
        let simulation_distance = NonZero::new(10).unwrap_or(NonZero::<u8>::MIN);
        Self {
            enabled: true,
            address,
            encryption: true,
            online_mode: true,
            max_players: 1000,
            older_versions: true,
            view_distance,
            simulation_distance,
            keep_alive_time: 15,
            compression: CompressionConfig::default(),
            motd: "A blazingly fast Phynix server!".to_string(),
            authentication: AuthenticationConfig::default(),
            packet_limiter: PacketLimiterConfig::default(),
            book_size: BookSizeConfig::default(),
        }
    }
}

pub(crate) fn from_toml<'de>(
    ctx: &mut Context<'de>,
    item: &Item<'de>,
) -> Result<JavaConfig, Failed> {
    let mut config = JavaConfig::from_toml(ctx, item)?;
    let table = item.require_table(ctx)?;
    if config.online_mode
        && !config.encryption
        && table
            .get("online_mode")
            .is_none_or(|value| value.as_bool().is_none())
        && let Some(encryption) = table.get("encryption")
    {
        ctx.report_custom_error(
            "encryption must be enabled when online_mode defaults to true; using default encryption",
            encryption,
        );
        config.encryption = JavaConfig::default().encryption;
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keep_alive_time() {
        let config = JavaConfig::default();
        assert_eq!(config.keep_alive_time, 15);
    }

    #[test]
    fn keep_alive_time_deserialization() {
        let toml_snake = r"
            keep_alive_time = 20
        ";
        let config: JavaConfig = toml::from_str(toml_snake).unwrap();
        assert_eq!(config.keep_alive_time, 20);

        let toml_kebab = r"
            keep-alive-time = 25
        ";
        let config: JavaConfig = toml::from_str(toml_kebab).unwrap();
        assert_eq!(config.keep_alive_time, 25);

        let toml_interval = r"
            keep_alive_interval = 30
        ";
        let config: JavaConfig = toml::from_str(toml_interval).unwrap();
        assert_eq!(config.keep_alive_time, 30);

        let toml_interval_kebab = r"
            keep-alive-interval = 35
        ";
        let config: JavaConfig = toml::from_str(toml_interval_kebab).unwrap();
        assert_eq!(config.keep_alive_time, 35);
    }
}
