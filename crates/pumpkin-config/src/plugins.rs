use std::collections::HashMap;

use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Plugin system configuration.
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "plugins that load from now on", console)]
pub struct PluginsConfig {
    /// Whether the plugin system is enabled. If false, no plugins will be loaded.
    #[toml(default = Self::default().enabled)]
    #[setting(restart)]
    pub enabled: bool,
    /// Whether to watch the plugins directory and automatically hot-reload modified plugins.
    #[toml(default = Self::default().hot_reload)]
    #[setting(restart)]
    pub hot_reload: bool,
    /// Asks in the console before a plugin gets a new permission. While this is off, every plugin
    /// gets all it asks for and keeps it, except what you refused before and what is in
    /// `blocked_permissions`. Java plugins (`.jar`) are never asked about.
    #[toml(default = Self::default().ask_permission_confirmation)]
    pub ask_permission_confirmation: bool,
    /// Whether to allow loading unsigned WASM plugins.
    #[toml(default = Self::default().allow_unsigned)]
    pub allow_unsigned: bool,
    /// List of permissions that are globally pre-approved for all plugins (bypassing confirmation).
    /// Doesn't count for Java plugins (`.jar`).
    #[toml(default = Self::default().allowed_permissions)]
    pub allowed_permissions: Vec<String>,
    /// List of permissions that are globally blocked for all plugins. Doesn't count for Java
    /// plugins (`.jar`).
    #[toml(default = Self::default().blocked_permissions)]
    pub blocked_permissions: Vec<String>,
    /// Lets every plugin read the environment variables of this machine, which can contain
    /// passwords. Java plugins (`.jar`) always can.
    #[toml(default = Self::default().inherit_env)]
    pub inherit_env: bool,
    /// Whether network sockets in plugins are restricted to localhost/loopback by default. Doesn't
    /// count for Java plugins (`.jar`).
    #[toml(default = Self::default().loopback_only)]
    pub loopback_only: bool,
    /// Most memory a plugin may use, in megabytes. Without a value there is no limit. Java plugins
    /// (`.jar`) have `plugins.java.max_memory_mb` for all of them together.
    #[toml(default = Self::default().max_memory_mb)]
    #[setting(range = 16..)]
    pub max_memory_mb: Option<u64>,
    /// Per-plugin configuration and overrides, keyed by plugin name. Doesn't count for Java plugins
    /// (`.jar`).
    ///
    /// Each entry is named after the plugin it applies to (for example `my_plugin`).
    /// You only need to list the plugins you actually want to configure or override.
    ///
    /// Example:
    ///
    /// ```toml
    /// [plugins.overrides.my_plugin]
    /// enabled = true
    /// allow_unsigned = true
    /// max_memory_mb = 128
    /// allowed_permissions = ["fs.read.data", "fs.write.data"]
    /// blocked_permissions = ["network.outbound"]
    /// loopback_only = true
    ///
    /// [plugins.overrides.my_plugin.environment]
    /// MY_API_KEY = "secret_key"
    /// ```
    #[toml(default = Self::default().overrides)]
    pub overrides: HashMap<String, PluginOverride>,
    /// Whether the server should verify WASM plugin signatures before loading.
    #[toml(default = Self::default().verify_signatures)]
    #[setting(restart)]
    pub verify_signatures: bool,
    /// Plugins for Bukkit, Spigot, Paper and Folia, the `.jar` files in the plugin folder.
    #[toml(default = Self::default().java)]
    pub java: JavaPluginsConfig,
}

/// How to run Java plugins. Without a `.jar` file in the plugin folder nothing of this is used.
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(restart, console)]
pub struct JavaPluginsConfig {
    /// Whether Java plugins are loaded.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// The folder of the Java to use. Without a value the server looks for one that is new enough.
    #[toml(default = Self::default().java_home)]
    pub java_home: Option<String>,
    /// Most memory all Java plugins together may use, in megabytes. Without a value it is half of
    /// the memory of the machine or container, but at most 4096.
    #[toml(default = Self::default().max_memory_mb)]
    #[setting(range = 512..)]
    pub max_memory_mb: Option<u64>,
    /// More arguments for Java, for example `-XX:+UseZGC`.
    #[toml(default = Self::default().arguments)]
    pub arguments: Vec<String>,
    /// Whether the server may download Paper, which Java plugins need. It does that once, and
    /// again after an update of Phynix that needs another version of it.
    #[toml(default = Self::default().download)]
    pub download: bool,
}

impl Default for JavaPluginsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            java_home: None,
            max_memory_mb: None,
            arguments: Vec::new(),
            download: true,
        }
    }
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hot_reload: false,
            ask_permission_confirmation: true,
            allow_unsigned: true,
            allowed_permissions: Vec::new(),
            blocked_permissions: Vec::new(),
            inherit_env: false,
            loopback_only: false,
            max_memory_mb: None,
            overrides: HashMap::new(),
            verify_signatures: true,
            java: JavaPluginsConfig::default(),
        }
    }
}

/// Settings for a single plugin, letting a server owner turn it off or change
/// its permissions, unsigned execution policy, memory limit, or environment variables.
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(next = "plugins that load from now on", console)]
pub struct PluginOverride {
    /// Whether this specific plugin is enabled. If set to `false`, the plugin will be ignored during loading.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Override whether this plugin is allowed to run if unsigned.
    #[toml(default = Self::default().allow_unsigned)]
    pub allow_unsigned: Option<bool>,
    /// Most memory this plugin may use, in megabytes, instead of `plugins.max_memory_mb`.
    #[toml(default = Self::default().max_memory_mb)]
    #[setting(range = 16..)]
    pub max_memory_mb: Option<u64>,
    /// Permissions pre-approved specifically for this plugin (skips interactive confirmation).
    #[toml(default = Self::default().allowed_permissions)]
    pub allowed_permissions: Vec<String>,
    /// Additional permissions blocked specifically for this plugin.
    #[toml(default = Self::default().blocked_permissions)]
    pub blocked_permissions: Vec<String>,
    /// Override whether network access is restricted to loopback for this plugin.
    #[toml(default = Self::default().loopback_only)]
    pub loopback_only: Option<bool>,
    /// Custom environment variables passed directly to this plugin's WASI environment.
    #[toml(default = Self::default().environment)]
    #[setting(secret)]
    pub environment: HashMap<String, String>,
}

impl Default for PluginOverride {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_unsigned: None,
            max_memory_mb: None,
            allowed_permissions: Vec::new(),
            blocked_permissions: Vec::new(),
            loopback_only: None,
            environment: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config() {
        let config = PluginsConfig::default();
        assert!(config.enabled);
        assert!(!config.hot_reload);
        assert!(config.ask_permission_confirmation);
        assert!(config.allow_unsigned);
        assert!(config.allowed_permissions.is_empty());
        assert!(config.blocked_permissions.is_empty());
        assert!(!config.inherit_env);
        assert!(!config.loopback_only);
        assert_eq!(config.max_memory_mb, None);
        assert!(config.overrides.is_empty());
        assert!(config.verify_signatures);
    }

    #[test]
    fn parse_toml_overrides() {
        let toml_str = r#"
            enabled = true
            hot_reload = true
            ask_permission_confirmation = false
            allow_unsigned = false
            allowed_permissions = ["fs:read:data"]
            blocked_permissions = ["network:outbound"]
            inherit_env = true
            loopback_only = true
            max_memory_mb = 256
            verify_signatures = false

            [overrides.my_plugin]
            enabled = false
            allow_unsigned = true
            max_memory_mb = 128
            allowed_permissions = ["network:tcp"]
            blocked_permissions = ["fs:write:data"]
            loopback_only = false

            [overrides.my_plugin.environment]
            API_KEY = "12345"
        "#;

        let config: PluginsConfig = toml::from_str(toml_str).unwrap();
        assert!(config.enabled);
        assert!(config.hot_reload);
        assert!(!config.ask_permission_confirmation);
        assert!(!config.allow_unsigned);
        assert_eq!(config.allowed_permissions, vec!["fs:read:data"]);
        assert_eq!(config.blocked_permissions, vec!["network:outbound"]);
        assert!(config.inherit_env);
        assert!(config.loopback_only);
        assert_eq!(config.max_memory_mb, Some(256));
        assert!(!config.verify_signatures);

        let override_cfg = config.overrides.get("my_plugin").unwrap();
        assert!(!override_cfg.enabled);
        assert_eq!(override_cfg.allow_unsigned, Some(true));
        assert_eq!(override_cfg.max_memory_mb, Some(128));
        assert_eq!(override_cfg.allowed_permissions, vec!["network:tcp"]);
        assert_eq!(override_cfg.blocked_permissions, vec!["fs:write:data"]);
        assert_eq!(override_cfg.loopback_only, Some(false));
        assert_eq!(override_cfg.environment.get("API_KEY").unwrap(), "12345");
    }
}
