use std::collections::HashMap;

use pumpkin_macros::Settings;
use pumpkin_util::PermissionLvl;
use serde::{Deserialize, Serialize};

/// Configuration for command handling and execution.
///
/// Controls how commands are accepted, logged, and which permission
/// level non-operator players receive by default.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct CommandsConfig {
    /// Whether commands from the console are accepted. Leave it on if a hosting panel runs the
    /// server: without it the server doesn't hear the `stop` of the panel either, so the panel can
    /// only kill it, and what changed since the last autosave is lost.
    #[toml(default = Self::default().use_console)]
    #[setting(restart)]
    pub use_console: bool,
    /// Lets the console complete commands with Tab and remember what you typed.
    #[toml(default = Self::default().use_tty)]
    #[setting(restart)]
    pub use_tty: bool,
    /// Whether commands from players are logged in the console.
    #[toml(default = Self::default().log_console)]
    #[setting(live)]
    pub log_console: bool,
    /// Whether console command output is broadcast to online operators.
    /// Corresponds to vanilla's `broadcast-console-to-ops` server property.
    #[toml(default = Self::default().broadcast_console_to_ops)]
    #[setting(live)]
    pub broadcast_console_to_ops: bool,
    /// The permission level of everyone who is not an operator. Leave it at 0. /phynix stays closed
    /// for them at any level, and plugins don't take them for operators.
    #[toml(default = Self::default().default_op_level, with = crate::toml_adapters::serde_value)]
    #[setting(next = "players who join from now on")]
    pub default_op_level: PermissionLvl,
    /// Per-command settings, so you can turn individual commands off or change
    /// who is allowed to use them.
    ///
    /// Each entry is named after the command it applies to (without the leading
    /// slash), for example `gamemode` or `tp`. You only need to list the
    /// commands you actually want to change; everything you leave out keeps its
    /// normal behaviour.
    ///
    /// Example:
    ///
    /// ```toml
    /// # Only server owners may change gamemodes
    /// [commands.overrides.gamemode]
    /// permission_level = 4
    ///
    /// # Turn the /tp command off completely
    /// [commands.overrides.tp]
    /// enabled = false
    /// ```
    #[toml(default = Self::default().overrides)]
    #[setting(restart)]
    pub overrides: HashMap<String, CommandOverride>,
    /// Lets operators change from inside the game what only the console may change otherwise,
    /// because it gives power over the machine and not only the game: plugins, addresses, files,
    /// the management interface and passwords.
    #[toml(default = Self::default().machine_settings_in_game)]
    #[setting(live, console)]
    pub machine_settings_in_game: bool,
}

impl Default for CommandsConfig {
    fn default() -> Self {
        Self {
            use_console: true,
            log_console: true,
            use_tty: true,
            broadcast_console_to_ops: true,
            default_op_level: PermissionLvl::Zero,
            overrides: HashMap::new(),
            machine_settings_in_game: false,
        }
    }
}

/// Settings for a single command, letting a server owner turn it off or change
/// who is allowed to run it.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(restart)]
pub struct CommandOverride {
    /// Whether this command can be used at all. When set to `false` the command
    /// is hidden completely: it won't run, won't show up in the command list,
    /// and won't appear in tab-completion. Players who try to use it simply get
    /// the normal "unknown command" message. Set to `true` (the default) to
    /// leave the command available.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Who is allowed to use this command, given as a permission level:
    ///
    /// - `0` = everyone can use it
    /// - `2` = normal operators (the usual level for most cheat-style commands)
    /// - `3` = admins (player management, kicking, banning, and so on)
    /// - `4` = the server owner only (full server management)
    ///
    /// Leave this out to keep the command's normal requirement.
    #[toml(default = Self::default().permission_level, with = crate::toml_adapters::serde_value)]
    pub permission_level: Option<PermissionLvl>,
}

impl Default for CommandOverride {
    fn default() -> Self {
        Self {
            enabled: true,
            permission_level: None,
        }
    }
}
