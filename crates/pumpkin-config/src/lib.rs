//! Configuration management and serialization for the Phynix Minecraft server.
#![deny(missing_docs)]
#![deny(clippy::unwrap_used)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use fun::FunConfig;

use logging::LoggingConfig;
use pumpkin_macros::Settings;
use pumpkin_util::world_seed::Seed;
use pumpkin_util::{Difficulty, GameMode, PermissionLvl, random};
use recipe::RecipeConfig;
use region_threading::RegionThreadingConfig;
use serde::{Deserialize, Serialize};
use toml_spanner::{Context, Failed, FromToml, Item};

use std::num::NonZero;
use std::path::PathBuf;
use std::{fs, path::Path};
use tracing::{debug, warn};

/// Fun and experimental configuration options.
pub mod fun;
mod live;
/// Server logging configuration options.
pub mod logging;
/// Networking and protocol configuration options.
pub mod networking;
/// Entity limits, and what the server does less often when it is busy.
pub mod performance;
/// Plugin management configuration options.
pub mod plugins;
/// Recipe system configuration options.
pub mod recipe;
/// Region threading configuration.
pub mod region_threading;

/// Resource pack configuration options.
pub mod resource_pack;
pub mod settings;

pub use chat::{AntiSpamConfig, ChatConfig};
pub use commands::{CommandOverride, CommandsConfig};
pub use live::Live;
pub use networking::auth::AuthenticationConfig;
pub use networking::bedrock::BedrockConfig;
pub use networking::book_size::BookSizeConfig;
pub use networking::compression::CompressionConfig;
pub use networking::java::JavaConfig;
pub use networking::lan_broadcast::LANBroadcastConfig;
pub use networking::management::ManagementServerConfig;
pub use networking::packet_limiter::PacketLimiterConfig;
pub use performance::PerformanceConfig;
pub use plugins::{JavaPluginsConfig, PluginOverride, PluginsConfig};
pub use pvp::PVPConfig;
pub use server_links::ServerLinksConfig;
pub use telemetry::TelemetryConfig;
pub use update_checker::UpdateCheckerConfig;
pub use vanilla_fixes::VanillaFixesConfig;

/// Telemetry configuration options.
pub mod telemetry;
/// Update checker configuration options.
pub mod update_checker;

mod commands;

mod chat;
/// Chunk loading and saving configuration options.
pub mod chunk;
/// Lighting engine configuration options.
pub mod lighting;
/// Operator permission level configuration options.
pub mod op;

mod advancement;
mod player_data;
mod pvp;
mod server_links;
mod toml_adapters;
mod vanilla_fixes;
/// Whitelist configuration options.
pub mod whitelist;
/// World generation and dimension configuration options.
pub mod world;

use advancement::AdvancementConfig;
use chunk::ChunkConfig;
use networking::NetworkingConfig;
use player_data::PlayerDataConfig;
use resource_pack::ResourcePackConfig;
use world::LevelConfig;

/// Root configuration container for the server settings.
#[derive(Deserialize, Serialize, Default, Settings)]
#[serde(default)]
pub struct PumpkinConfig {
    /// Core basic configuration settings.
    #[serde(flatten)]
    pub basic: BasicConfiguration,
    /// Advanced and feature-specific configuration settings.
    #[serde(flatten)]
    pub advanced: AdvancedConfiguration,
    /// What the server reports about itself.
    #[serde(default)]
    pub telemetry: TelemetryConfig,
}

impl<'de> FromToml<'de> for PumpkinConfig {
    fn from_toml(ctx: &mut Context<'de>, item: &Item<'de>) -> Result<Self, Failed> {
        // The file has two flattened root sections; each reader ignores the other's keys.
        let basic = BasicConfiguration::from_toml(ctx, item)?;
        let advanced = AdvancedConfiguration::from_toml(ctx, item)?;
        let telemetry = item
            .table_helper(ctx)?
            .optional("telemetry")
            .unwrap_or_default();
        Ok(Self {
            basic,
            advanced,
            telemetry,
        })
    }
}

/// The highest level of zlib and gzip, which panic above it.
const MAX_COMPRESSION_LEVEL: u32 = 9;

const MIN_DISTANCE: u8 = 2;

/// Largest chunk view accepted for Java and Bedrock players.
pub const MAX_VIEW_DISTANCE: u8 = 64;

/// Largest distance that chunks can tick in.
pub const MAX_SIMULATION_DISTANCE: u8 = 48;

/// Clients only take 32767 characters for everything in the list of servers, and the icon needs a
/// good part of them.
const MAX_MOTD_LENGTH: usize = 2000;

const CHAT_REPORTS_NEED_ACCOUNTS: &str = "allow_chat_reports only works with networking.java.online_mode or a proxy that checks the accounts.";

impl LoadConfiguration for PumpkinConfig {
    fn get_path() -> &'static Path {
        Path::new("phynix.toml")
    }

    fn old_path() -> Option<&'static Path> {
        Some(Path::new("pumpkin.toml"))
    }

    fn check_guards(source: &str, config_dir: &Path) -> Result<(), String> {
        settings::check_guards(source)?;
        // A file that lost its end, for example on a full disk, has lost the setting.
        let invited = fs::read_to_string(config_dir.join("data/whitelist.json"));
        if settings::lacks(source, "white_list") && invited.is_ok_and(|list| list.contains("uuid"))
        {
            return Err(
                "white_list is missing, but there are players on the whitelist".to_string(),
            );
        }
        Ok(())
    }

    fn find_unknown(source: &str) -> Vec<String> {
        settings::find_unknown(source)
    }

    fn adopt(&mut self, source: &str, config_dir: &Path) -> Option<String> {
        if settings::has(source, &["world", "chunk", "type"]) {
            return None;
        }
        let world = config_dir.join(self.basic.get_world_path());
        let (used, name) = ChunkConfig::of_world(&world)?;
        self.advanced.world.chunk = used;
        Some(format!(
            "world.chunk.type is not set. The world keeps its format, which is {name}."
        ))
    }

    fn out_of_range(&self) -> Vec<String> {
        settings::out_of_range(self)
    }

    fn correct(&mut self) -> Vec<String> {
        let networking = &mut self.advanced.networking;
        let (java, bedrock) = (&mut networking.java, &mut networking.bedrock);
        let mut corrected = Vec::new();
        for (name, value, max) in [
            (
                "java.view_distance",
                &mut java.view_distance,
                MAX_VIEW_DISTANCE,
            ),
            (
                "bedrock.view_distance",
                &mut bedrock.view_distance,
                MAX_VIEW_DISTANCE,
            ),
            (
                "java.simulation_distance",
                &mut java.simulation_distance,
                MAX_SIMULATION_DISTANCE,
            ),
            (
                "bedrock.simulation_distance",
                &mut bedrock.simulation_distance,
                MAX_SIMULATION_DISTANCE,
            ),
        ] {
            let nearest = value.get().clamp(MIN_DISTANCE, max);
            if nearest != value.get() {
                corrected.push(format!(
                    "networking.{name} must be from {MIN_DISTANCE} to {max}, not {value}. Using {nearest}."
                ));
                *value = NonZero::new(nearest).unwrap_or(*value);
            }
        }
        for (name, motd) in [("java", &mut java.motd), ("bedrock", &mut bedrock.motd)] {
            if let Some((end, _)) = motd.char_indices().nth(MAX_MOTD_LENGTH) {
                corrected.push(format!(
                    "networking.{name}.motd can have at most {MAX_MOTD_LENGTH} characters. Using only the first {MAX_MOTD_LENGTH}."
                ));
                motd.truncate(end);
            }
        }
        if let ChunkConfig::Anvil(anvil) = &mut self.advanced.world.chunk {
            let level = &mut anvil.compression.level;
            if *level > MAX_COMPRESSION_LEVEL {
                corrected.push(format!(
                    "world.chunk.compression.level must be from 0 to {MAX_COMPRESSION_LEVEL}, not {level}. Using {MAX_COMPRESSION_LEVEL}."
                ));
                *level = MAX_COMPRESSION_LEVEL;
            }
        }
        if self.basic.allow_chat_reports && !self.advanced.networking.has_account_ids() {
            corrected.push(format!(
                "{CHAT_REPORTS_NEED_ACCOUNTS} It has no effect now."
            ));
            self.basic.allow_chat_reports = false;
        }
        corrected
    }

    fn validate(&self) -> Result<(), String> {
        self.check()
    }

    fn fill_in(&self, source: &str) -> Result<Option<String>, String> {
        settings::fill_in(source, self)
    }
}

impl PumpkinConfig {
    /// Checks what no single setting can check alone, and what must not be wrong. The error is a
    /// sentence for the owner of the server.
    pub(crate) fn check(&self) -> Result<(), String> {
        let networking = &self.advanced.networking;
        if networking.java.keep_alive_time == 0 {
            return Err("networking.java.keep_alive_time must be 1 or more.".to_string());
        }
        for (name, distance) in [
            ("java", networking.java.view_distance),
            ("bedrock", networking.bedrock.view_distance),
        ] {
            if !(MIN_DISTANCE..=MAX_VIEW_DISTANCE).contains(&distance.get()) {
                return Err(format!(
                    "networking.{name}.view_distance must be from {MIN_DISTANCE} to {MAX_VIEW_DISTANCE}."
                ));
            }
        }
        for (name, motd) in [
            ("java", &networking.java.motd),
            ("bedrock", &networking.bedrock.motd),
        ] {
            if motd.chars().count() > MAX_MOTD_LENGTH {
                return Err(format!(
                    "networking.{name}.motd can have at most {MAX_MOTD_LENGTH} characters."
                ));
            }
        }
        if networking.java.compression.info.level > MAX_COMPRESSION_LEVEL {
            return Err(format!(
                "networking.java.compression.level must be from 0 to {MAX_COMPRESSION_LEVEL}."
            ));
        }
        if networking.bedrock.compression.info.level > MAX_COMPRESSION_LEVEL {
            return Err(format!(
                "networking.bedrock.compression.level must be from 0 to {MAX_COMPRESSION_LEVEL}."
            ));
        }
        // Neither counts for players that a proxy forwards.
        if networking.java.online_mode
            && !networking.java.encryption
            && !networking.proxy.forwards_players()
        {
            return Err(
                "networking.java.online_mode only works with networking.java.encryption. Behind a proxy, turn on networking.proxy."
                    .to_string(),
            );
        }
        if self.basic.allow_chat_reports && !networking.has_account_ids() {
            return Err(CHAT_REPORTS_NEED_ACCOUNTS.to_string());
        }
        self.advanced.performance.check()
    }
}

/// Advanced configuration for optional and feature-specific server settings.
///
/// Allows enabling/disabling features, customizing behaviour, and
/// tweaking performance or experimental options.
///
/// `Important`: The configuration should match vanilla by default.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct AdvancedConfiguration {
    /// What the server writes to the log and how it looks.
    #[toml(default = Self::default().logging)]
    pub logging: LoggingConfig,
    /// A resource pack that players get when they join.
    #[toml(default = Self::default().resource_pack)]
    pub resource_pack: ResourcePackConfig,
    /// How worlds are stored, loaded and saved.
    #[toml(default = Self::default().world)]
    pub world: LevelConfig,
    /// Regions that run on their own, and the threads for them.
    #[toml(default = Self::default().region_threading)]
    pub region_threading: RegionThreadingConfig,
    /// Addresses, login, server list, compression, proxies and Bedrock.
    #[toml(default = Self::default().networking)]
    pub networking: NetworkingConfig,
    /// Which commands there are and who can use them.
    #[toml(default = Self::default().commands)]
    pub commands: CommandsConfig,
    /// How chat messages look, and protection from spam.
    #[toml(default = Self::default().chat)]
    pub chat: ChatConfig,
    /// Fights between players.
    #[toml(default = Self::default().pvp)]
    pub pvp: PVPConfig,
    /// Entity limits, load dependent throttling and cheaper ticking.
    #[toml(default = Self::default().performance)]
    pub performance: PerformanceConfig,
    /// Fixes for bugs of the vanilla server.
    #[toml(default = Self::default().vanilla_fixes)]
    pub vanilla_fixes: VanillaFixesConfig,
    /// Links that players find in their pause menu.
    #[toml(default = Self::default().server_links)]
    pub server_links: ServerLinksConfig,
    /// Whether and how often players are saved.
    #[toml(default = Self::default().player_data)]
    pub player_data: PlayerDataConfig,
    /// Things that are only for fun.
    #[toml(default = Self::default().fun)]
    pub fun: FunConfig,
    /// Crafting recipes.
    #[toml(default = Self::default().recipe)]
    pub recipe: RecipeConfig,
    /// Which plugins are loaded and what they may do.
    #[toml(default = Self::default().plugins)]
    pub plugins: PluginsConfig,
    /// Advancements of players.
    #[toml(default = Self::default().advancement)]
    pub advancement: AdvancementConfig,
    /// Whether the server looks for new versions.
    #[toml(default = Self::default().update_checker)]
    pub update_checker: UpdateCheckerConfig,
}

/// Basic configuration for core server settings.
///
/// Covers edition support, world, networking, gameplay rules, and security options.
#[derive(Serialize, Deserialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct BasicConfiguration {
    /// The seed for the world generation.
    #[toml(default = Self::default().seed, with = crate::toml_adapters::serde_value)]
    #[setting(new_world)]
    pub seed: Seed,
    /// The difficulty a new main world starts with, the Nether and the End too. Later `/difficulty`
    /// changes it in the world you are in, and from the console in the Overworld. For another one
    /// use `/execute in minecraft:the_nether run difficulty hard`.
    #[toml(default = Self::default().default_difficulty, with = crate::toml_adapters::serde_value)]
    #[setting(new_world)]
    pub default_difficulty: Difficulty,
    /// How much power a player gets with /op, from 1 (little) to 4 (everything). /phynix changes
    /// something only for level 4.
    #[toml(default = Self::default().op_permission_level, with = crate::toml_adapters::serde_value)]
    #[setting(live)]
    pub op_permission_level: PermissionLvl,
    /// Whether the Nether dimension is enabled.
    #[toml(default = Self::default().allow_nether)]
    #[setting(restart)]
    pub allow_nether: bool,
    /// Whether the End dimension is enabled.
    #[toml(default = Self::default().allow_end)]
    #[setting(restart)]
    pub allow_end: bool,
    /// Whether players who die can only watch from then on. It sets every world to hard, whatever
    /// `default_difficulty` says. After you turn it off, the worlds stay on hard until you use
    /// `/difficulty` in each of them.
    #[toml(default = Self::default().hardcore)]
    #[setting(restart)]
    pub hardcore: bool,
    /// How many ticks the server runs per second. Minecraft is made for 20.
    #[toml(default = Self::default().tps)]
    #[setting(live, range = 1..=100)]
    pub tps: f32,
    /// The game mode of players who join for the first time.
    #[toml(default = Self::default().default_gamemode, with = crate::toml_adapters::serde_value)]
    #[setting(live)]
    pub default_gamemode: GameMode,
    /// Whether players start in the default game mode each time they join, instead of the one they
    /// had.
    #[toml(default = Self::default().force_gamemode)]
    #[setting(live)]
    pub force_gamemode: bool,
    /// Hides the IP addresses of players in the log. The answers of commands still show them.
    #[toml(default = Self::default().scrub_ips)]
    #[setting(live)]
    pub scrub_ips: bool,
    /// Whether the server list shows a picture next to the server.
    #[toml(default = Self::default().use_favicon)]
    #[setting(live)]
    pub use_favicon: bool,
    /// The picture for the server list, a PNG file with 64x64 pixels. Without a value it is the one
    /// of Phynix.
    #[toml(default = Self::default().favicon_path)]
    #[setting(live, console)]
    pub favicon_path: Option<String>,
    /// The folder of the main world. Another name is another world.
    #[toml(default = Self::default().default_level_name)]
    #[setting(restart, console)]
    pub default_level_name: String,
    /// Makes Java players sign their chat messages, so that they can be reported to Microsoft.
    /// Needs `online_mode`, or a proxy that checks the accounts.
    #[toml(default = Self::default().allow_chat_reports)]
    #[setting(restart)]
    pub allow_chat_reports: bool,
    /// Whether to enable the whitelist.
    #[toml(default = Self::default().white_list)]
    #[setting(live)]
    pub white_list: bool,
    /// Whether players who aren't on the whitelist are kicked when it changes or is turned on.
    #[toml(default = Self::default().enforce_whitelist)]
    #[setting(live)]
    pub enforce_whitelist: bool,
    /// Whether this server accepts incoming transfers from other servers.
    #[serde(alias = "accepts-transfers", alias = "accepts_transfers")]
    #[toml(default = Self::default().accepts_transfers, alias = "accepts-transfers")]
    #[setting(live)]
    pub accepts_transfers: bool,
    /// Lets players float in the air without being kicked. While it is off, who floats in survival
    /// mode for more than 4 seconds is kicked, also on a vehicle that can't fly, unless a plugin
    /// lets them fly. It gives nobody the ability to fly.
    #[serde(alias = "allow-flight", alias = "allow_flight")]
    #[toml(default = Self::default().allow_flight, alias = "allow-flight")]
    #[setting(live)]
    pub allow_flight: bool,
    /// Blocks this close to the spawn point can only be changed by operators of level 4. 0 turns it
    /// off.
    #[toml(default = Self::default().spawn_protection)]
    #[setting(live)]
    pub spawn_protection: u32,
    /// Minutes after which a player who does nothing is kicked. Set to 0 to never do that.
    #[toml(default = Self::default().player_idle_timeout)]
    #[setting(live)]
    pub player_idle_timeout: i32,
    /// Contact details shown in the server list (vanilla `status-contact-details`).
    /// Left out of the status response when empty.
    #[toml(default = Self::default().status_contact_details)]
    #[setting(live)]
    pub status_contact_details: String,
    /// Data packs a new world starts with, like vanilla's `initial-enabled-packs`.
    /// Add `minecart_improvements`, `redstone_experiments` or `trade_rebalance` to create an
    /// experimental world. Existing worlds keep the packs in their `level.dat`.
    #[toml(default = Self::default().initial_enabled_packs)]
    #[setting(new_world)]
    pub initial_enabled_packs: Vec<String>,
    /// Data packs a new world starts without, like vanilla's `initial-disabled-packs`.
    #[toml(default = Self::default().initial_disabled_packs)]
    #[setting(new_world)]
    pub initial_disabled_packs: Vec<String>,
}

impl Default for BasicConfiguration {
    fn default() -> Self {
        Self {
            seed: Seed(random::get_seed()),
            default_difficulty: Difficulty::Normal,
            op_permission_level: PermissionLvl::Four,
            allow_nether: true,
            allow_end: true,
            hardcore: false,
            tps: 20.0,
            default_gamemode: GameMode::Survival,
            force_gamemode: false,
            scrub_ips: true,
            use_favicon: true,
            favicon_path: None,
            default_level_name: "world".to_string(),
            allow_chat_reports: false,
            white_list: false,
            enforce_whitelist: false,
            accepts_transfers: true,
            allow_flight: false,
            spawn_protection: 16,
            player_idle_timeout: 0,
            status_contact_details: String::new(),
            initial_enabled_packs: vec!["vanilla".to_string()],
            initial_disabled_packs: Vec::new(),
        }
    }
}

impl BasicConfiguration {
    /// Returns the path to the server's default world folder.
    #[must_use]
    pub fn get_world_path(&self) -> PathBuf {
        PathBuf::from(&self.default_level_name)
    }
}

/// Trait for loading and validating configuration from a TOML file.
///
/// Provides default implementations for loading, merging with defaults,
/// and writing missing values back to disk. Also requires validation logic.
pub trait LoadConfiguration {
    /// Loads the configuration from the given directory.
    ///
    /// Creates the directory if it doesn't exist, reads the TOML file,
    /// merges it with defaults, writes missing fields, and validates the result.
    /// Reports a wrong value to stderr and uses the default for it.
    ///
    /// # Errors
    /// If the file can't be read, or not well enough to know who may join. The error is a sentence
    /// for the owner, and nothing has changed then.
    // NOTE: Logger may not be ready.
    #[expect(clippy::print_stdout, clippy::print_stderr)]
    fn load(config_dir: &Path) -> Result<Self, String>
    where
        Self: Sized + Default + Serialize + for<'de> FromToml<'de>,
    {
        if !config_dir.exists() {
            debug!("creating new config root folder");
            let _ = fs::create_dir(config_dir);
        }

        let mut path = Self::path_in(config_dir);
        // A link to something that is missing is not the same as no file.
        let config = if path.symlink_metadata().is_ok() {
            let file_content = fs::read_to_string(&path)
                .map_err(|err| format!("Can't read {}: {err}", path.display()))?;
            let (mut merged_config, changed, diagnostics) =
                read_configuration::<Self>(&file_content, &path)?;
            Self::check_guards(&file_content, config_dir).map_err(|problem| {
                format!(
                    "{} can't be used: {problem}. Nothing was changed",
                    path.display()
                )
            })?;
            let adopted = merged_config.adopt(&file_content, config_dir);
            let corrections = merged_config.correct();
            merged_config
                .validate()
                .map_err(|problem| format!("{} can't be used: {problem}", path.display()))?;
            for diagnostic in &diagnostics {
                eprintln!("{diagnostic}");
            }
            for unknown in Self::find_unknown(&file_content) {
                eprintln!("{}, {unknown}", path.display());
            }
            if let Some(adopted) = adopted {
                println!("{adopted}");
            }
            for correction in &corrections {
                eprintln!("{}: {correction}", path.display());
            }
            for problem in merged_config.out_of_range() {
                eprintln!("{}: {problem}", path.display());
            }

            let new_path = config_dir.join(Self::get_path());
            if path != new_path {
                match fs::rename(&path, &new_path) {
                    Ok(()) => {
                        println!("Renamed {} to {}", path.display(), new_path.display());
                        path = new_path;
                    }
                    Err(err) => eprintln!("Couldn't rename {}: {err}", path.display()),
                }
            }

            if changed && diagnostics.is_empty() {
                let file_name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |f| f.to_string_lossy().into_owned(),
                );
                let written = merged_config.fill_in(&file_content).and_then(|filled| {
                    filled.map_or(Ok(false), |text| {
                        settings::write(&path, &text)
                            .map(|()| true)
                            .map_err(|error| error.to_string())
                    })
                });
                match written {
                    Ok(true) => println!(
                        "{file_name} changed because values were missing. The missing values were filled with default values."
                    ),
                    Ok(false) => {}
                    Err(err) => {
                        eprintln!(
                            "Couldn't add the missing values to {}: {err}",
                            path.display()
                        );
                    }
                }
            }

            merged_config
        } else {
            let mut content = Self::default();
            if let Some(adopted) = content.adopt("", config_dir) {
                println!("{adopted}");
            }
            match toml::to_string(&content) {
                Ok(toml_str) => {
                    if let Err(err) = fs::write(&path, toml_str) {
                        warn!(
                            "Couldn't write default config to {:?}. Reason: {}",
                            path.display(),
                            err
                        );
                    }
                }
                Err(err) => {
                    warn!(
                        "Couldn't serialize default config for {:?}. Reason: {}",
                        path.display(),
                        err
                    );
                }
            }

            content
        };

        Ok(config)
    }

    /// Reads the configuration and changes nothing on disk. `None` if there is no readable file.
    /// Unlike [`Self::load`] it doesn't validate.
    #[must_use]
    fn read(config_dir: &Path) -> Option<Self>
    where
        Self: Sized + Default + Serialize + for<'de> FromToml<'de>,
    {
        let path = Self::path_in(config_dir);
        let content = fs::read_to_string(&path).ok()?;
        Some(parse_configuration::<Self>(&content, &path).0)
    }

    /// The file in this directory that [`Self::load`] has read.
    #[must_use]
    fn path_in(config_dir: &Path) -> PathBuf {
        let path = config_dir.join(Self::get_path());
        match Self::old_path().map(|old| config_dir.join(old)) {
            Some(old) if path.symlink_metadata().is_err() && old.exists() => old,
            _ => path,
        }
    }

    /// Returns the path to the configuration file relative to the config directory.
    fn get_path() -> &'static Path;

    /// The name the configuration file had in earlier versions, it is renamed on load.
    #[must_use]
    fn old_path() -> Option<&'static Path> {
        None
    }

    /// Fails if a setting that keeps somebody out is there, but not where it has an effect.
    fn check_guards(_source: &str, _config_dir: &Path) -> Result<(), String> {
        Ok(())
    }

    /// A sentence about each name in the file that nothing reads.
    #[must_use]
    fn find_unknown(_source: &str) -> Vec<String> {
        Vec::new()
    }

    /// Takes what is not set in `source` from the files of the server where the default would change
    /// them. Returns a sentence about it.
    fn adopt(&mut self, _source: &str, _config_dir: &Path) -> Option<String> {
        None
    }

    /// A sentence about each value that is used although its setting doesn't take it.
    #[must_use]
    fn out_of_range(&self) -> Vec<String> {
        Vec::new()
    }

    /// Puts the nearest allowed value where one is too high or too low, so that the server still
    /// starts. Returns a sentence about each. The file stays as it is.
    fn correct(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Validates the configuration after loading or merging.
    fn validate(&self) -> Result<(), String>;

    /// The text of the file with the values that are missing in it. `None` if none is missing.
    ///
    /// # Errors
    /// If the text can't be changed without changing something else too.
    fn fill_in(&self, source: &str) -> Result<Option<String>, String>;
}

/// Settings whose default can let in somebody the owner has kept out, start another world or
/// convert all of them.
const GUARDS: [&str; 12] = [
    "white_list",
    "enforce_whitelist",
    "op_permission_level",
    "commands",
    "networking.proxy",
    "networking.management",
    "networking.java.address",
    "networking.bedrock.nethernet.address",
    "networking.query.address",
    "plugins",
    "default_level_name",
    "world.chunk.type",
];

/// The parser gives up after this many mistakes.
const MAX_MISTAKES: usize = 25;

/// Like [`parse_configuration`], but fails if a mistake can hide more than one harmless setting.
fn read_configuration<T>(source: &str, path: &Path) -> Result<(T, bool, Vec<String>), String>
where
    T: Default + Serialize + for<'de> FromToml<'de>,
{
    let arena = toml_spanner::Arena::new();
    let mut document = toml_spanner::parse_recoverable(source, &arena);
    let broken = document.errors().len();
    let errors = match document.to_allowing_errors::<T>() {
        Ok((_, errors)) | Err(errors) => errors.errors,
    };
    let is_harmless = |index: usize, error: &toml_spanner::Error| {
        let is_guard = error.path().is_some_and(|path| {
            let path = path.to_string();
            GUARDS.iter().any(|guard| {
                let is_in = |outer: &str, inner: &str| {
                    let rest = inner.strip_prefix(outer);
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                };
                // A mistake in the table around it takes the setting along.
                is_in(guard, &path) || is_in(&path, guard)
            })
        });
        // Every other mistake in the text can take the lines after it along.
        let is_one_value =
            index >= broken || matches!(error.kind(), toml_spanner::ErrorKind::UnquotedString);
        error.path().is_some() && is_one_value && !is_guard && errors.len() < MAX_MISTAKES
    };
    if let Some((_, error)) = errors
        .iter()
        .enumerate()
        .find(|(index, error)| !is_harmless(*index, error))
    {
        let (line, _) = line_and_start(source, error);
        let what = if settings::holds_secret(source, error) {
            "there is a mistake near a secret".to_string()
        } else {
            error.message(source).trim_end().replace('\n', " ")
        };
        let setting = settings::place(source, error)
            .map_or_else(String::new, |setting| format!(" ({setting})"));
        return Err(format!(
            "{} can't be read, line {line}{setting}: {what}. Nothing was changed",
            path.display()
        ));
    }
    Ok(parse_configuration(source, path))
}

/// The number of the line with the mistake, and where the line starts.
fn line_and_start(source: &str, error: &toml_spanner::Error) -> (usize, usize) {
    let offset = source.floor_char_boundary((error.span().start as usize).min(source.len()));
    let before = &source[..offset];
    (
        before.bytes().filter(|byte| *byte == b'\n').count() + 1,
        before.rfind('\n').map_or(0, |index| index + 1),
    )
}

fn parse_configuration<T>(source: &str, path: &Path) -> (T, bool, Vec<String>)
where
    T: Default + Serialize + for<'de> FromToml<'de>,
{
    let arena = toml_spanner::Arena::new();
    let mut document = toml_spanner::parse_recoverable(source, &arena);
    let (config, errors) = match document.to_allowing_errors::<T>() {
        Ok(result) => result,
        Err(errors) => {
            let mut diagnostics: Vec<_> = errors
                .errors
                .iter()
                .map(|error| configuration_error(path, source, error))
                .collect();
            diagnostics.push("Falling back to default configuration settings.".to_string());
            return (T::default(), false, diagnostics);
        }
    };
    let changed = errors.errors.is_empty()
        && toml::Value::try_from(&config)
            .is_ok_and(|values| missing_values(&values, document.table().as_item()));
    let mut diagnostics: Vec<_> = errors
        .errors
        .iter()
        .map(|error| configuration_error(path, source, error))
        .collect();
    if !diagnostics.is_empty() {
        diagnostics.push(
            "Falling back to default configuration settings for invalid fields. Valid settings have been retained."
                .to_string(),
        );
    }
    (config, changed, diagnostics)
}

fn missing_values(values: &toml::Value, item: &Item<'_>) -> bool {
    let Some(fields) = values.as_table() else {
        return false;
    };
    fields.iter().any(|(key, value)| {
        item.as_table()
            .and_then(|table| table.get(key))
            .is_none_or(|item| missing_values(value, item))
    })
}

fn configuration_error(path: &Path, source: &str, error: &toml_spanner::Error) -> String {
    let setting = settings::place(source, error).map_or_else(
        || "configuration".to_string(),
        |field| format!("setting `{field}`"),
    );
    let span = error.span().range();
    let offset = source.floor_char_boundary(span.start.min(source.len()));
    let (line, line_start) = line_and_start(source, error);
    let line_end = source[offset..]
        .find('\n')
        .map_or(source.len(), |index| offset + index);
    let column = source[line_start..offset].chars().count() + 1;
    let end = source
        .floor_char_boundary(span.end.min(line_end))
        .max(offset);
    let width = source[offset..end].chars().count().max(1);
    let gutter = line.to_string().len();
    if settings::holds_secret(source, error) {
        return format!(
            "Invalid {setting} in {}:\nTOML error at line {line}, column {column}\nThe line isn't shown, because it may hold a secret.\n",
            path.display(),
        );
    }
    format!(
        "Invalid {setting} in {}:\nTOML error at line {line}, column {column}\n{space:>gutter$} |\n{line} | {}\n{space:>gutter$} | {}{}\n{}\n",
        path.display(),
        &source[line_start..line_end],
        " ".repeat(column - 1),
        "^".repeat(width),
        error.message(source).trim_end(),
        space = ""
    )
}

#[cfg(test)]
mod tests {
    use toml::from_str;

    use super::{
        BasicConfiguration, ChunkConfig, LoadConfiguration, PumpkinConfig, fs, parse_configuration,
    };
    use pumpkin_util::GameMode;

    #[test]
    fn configuration_load_diagnostics() {
        let path = std::path::Path::new("phynix.toml");
        for (source, diagnostic, expected_mode, field) in [
            (
                "default_gamemode = Creative\n",
                "default_gamemode = Creative",
                GameMode::Survival,
                "default_gamemode",
            ),
            (
                "default_gamemode =\n",
                "default_gamemode =",
                GameMode::Survival,
                "default_gamemode",
            ),
            (
                "default_gamemode = \"Invalid\"\n",
                "default_gamemode = \"Invalid\"",
                GameMode::Survival,
                "default_gamemode",
            ),
            (
                "default_gamemode = \"Creative\"\n[networking.java]\nmax_players = \"six\"\n",
                "max_players = \"six\"",
                GameMode::Creative,
                "networking.java.max_players",
            ),
            (
                "default_gamemode = \"Creative\"\n[telemetry]\nenabled = \"yes\"\n",
                "enabled = \"yes\"",
                GameMode::Creative,
                "telemetry.enabled",
            ),
            (
                "default_gamemode = \"Creative\"\n[logging]\nfile = latest.log\n",
                "file = latest.log",
                GameMode::Creative,
                "logging.file",
            ),
            (
                "default_gamemode = \"Creative\"\n[world.chunk]\ntype = \"anvil\"\n[world.chunk.compression]\nlevel = \"six\"\n",
                "level = \"six\"",
                GameMode::Creative,
                "world.chunk.compression.level",
            ),
            (
                "[world.chunk]\ntype = \"anvil\"\n[world.chunk.compression]\nalgorithm = \"Custom\"\n",
                "algorithm = \"Custom\"",
                GameMode::Survival,
                "world.chunk.compression.algorithm",
            ),
            (
                "[networking.java.book_size]\npage_max = \"many\"\n",
                "page_max = \"many\"",
                GameMode::Survival,
                "networking.java.book_size.page_max",
            ),
            (
                "[update_checker]\nconnect_timeout = \"five seconds\"\n",
                "connect_timeout = \"five seconds\"",
                GameMode::Survival,
                "update_checker.connect_timeout",
            ),
            (
                "[networking.proxy.haproxy]\nenabled = \"yes\"\n",
                "enabled = \"yes\"",
                GameMode::Survival,
                "networking.proxy.haproxy.enabled",
            ),
        ] {
            let source = format!(
                "force_gamemode = true\ndefault_level_name = \"kids\"\ntps = 12.5\n{source}"
            );
            let (config, _, diagnostics) = parse_configuration::<PumpkinConfig>(&source, path);
            assert_eq!(config.basic.default_gamemode, expected_mode);
            assert!(config.basic.force_gamemode);
            assert_eq!(config.basic.default_level_name, "kids");
            assert_eq!(config.basic.tps, 12.5);
            assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
            let error = &diagnostics[0];
            assert!(error.contains("phynix.toml"), "{error}");
            assert!(error.contains(diagnostic), "{error}");
            assert!(
                error.contains(&format!("Invalid setting `{field}`")),
                "{error}"
            );
            assert!(error.contains("line "), "{error}");
            assert!(error.contains("column "), "{error}");
            assert_eq!(
                diagnostics[1],
                "Falling back to default configuration settings for invalid fields. Valid settings have been retained."
            );
        }
    }

    #[test]
    fn valid_configuration_has_no_diagnostics() {
        let source = "default_gamemode = \"Creative\"\nforce_gamemode = true\n";
        let (config, changed, diagnostics) =
            parse_configuration::<PumpkinConfig>(source, std::path::Path::new("phynix.toml"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(changed);
        assert_eq!(config.basic.default_gamemode, GameMode::Creative);
        assert!(config.basic.force_gamemode);
    }

    #[test]
    fn a_value_that_is_too_high_does_not_keep_the_server_from_starting() {
        let dir = tempfile::tempdir().unwrap();
        let motd = "ü".repeat(2001);
        let distances = "view_distance = 100\nsimulation_distance = 1";
        let chunk = "[world.chunk]\ntype = \"anvil\"\n[world.chunk.compression]\nlevel = 12";
        let source = format!(
            "[networking.java]\nmotd = \"{motd}\"\n{distances}\n[networking.bedrock]\nsimulation_distance = 64\n{chunk}\n"
        );
        fs::write(dir.path().join("phynix.toml"), source).unwrap();

        let config = PumpkinConfig::load(dir.path()).unwrap().advanced;
        assert!(
            matches!(&config.world.chunk, ChunkConfig::Anvil(anvil) if anvil.compression.level == 9)
        );
        let networking = config.networking;
        assert_eq!(networking.java.motd, "ü".repeat(2000));
        assert_eq!(networking.java.view_distance.get(), 64);
        assert_eq!(networking.java.simulation_distance.get(), 2);
        assert_eq!(networking.bedrock.simulation_distance.get(), 48);
        // What the owner wrote stays there.
        let file = fs::read_to_string(dir.path().join("phynix.toml")).unwrap();
        for line in distances
            .lines()
            .chain(chunk.lines())
            .chain([motd.as_str()])
        {
            assert!(file.contains(line), "{line}");
        }
    }

    #[test]
    fn the_file_of_the_first_start_loads_again() {
        let source = toml::to_string_pretty(&PumpkinConfig::default()).unwrap();
        let (_, changed, diagnostics) =
            parse_configuration::<PumpkinConfig>(&source, std::path::Path::new("phynix.toml"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(!changed);
    }

    #[test]
    fn recovered_online_mode_enables_encryption_without_rewriting_config() {
        for settings in [
            "online_mode = \"false\"\nencryption = false\n",
            "online_mode = falsee\nencryption = false\n",
            "encryption = false\nonline_mode = falsee\n",
            "encryption = false\n",
        ] {
            let source = format!(
                "default_level_name = \"kids\"\n[networking.java]\nmotd = \"Family server\"\n{settings}"
            );
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(PumpkinConfig::get_path());
            fs::write(&path, &source).unwrap();

            let (config, changed, diagnostics) =
                parse_configuration::<PumpkinConfig>(&source, &path);
            assert!(config.advanced.networking.java.online_mode);
            assert!(
                config.advanced.networking.java.encryption,
                "{source}\n{diagnostics:?}"
            );
            assert!(!changed);
            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.contains("Invalid setting `networking.java.encryption`")
                        && diagnostic.contains("online_mode")
                        && diagnostic.contains("encryption = false")
                }),
                "{diagnostics:?}"
            );

            let loaded = PumpkinConfig::load(dir.path()).unwrap();
            assert!(loaded.advanced.networking.java.online_mode);
            assert!(loaded.advanced.networking.java.encryption);
            assert_eq!(loaded.basic.default_level_name, "kids");
            assert_eq!(loaded.advanced.networking.java.motd, "Family server");
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }
    }

    #[test]
    fn valid_offline_mode_keeps_encryption_disabled() {
        for extra in ["", "max_players = \"six\"\n"] {
            let source =
                format!("[networking.java]\nonline_mode = false\nencryption = false\n{extra}");
            let (config, _, diagnostics) =
                parse_configuration::<PumpkinConfig>(&source, std::path::Path::new("phynix.toml"));
            assert!(!config.advanced.networking.java.online_mode);
            assert!(!config.advanced.networking.java.encryption);
            assert_eq!(diagnostics.is_empty(), extra.is_empty());
            assert!(
                diagnostics.iter().all(|diagnostic| !diagnostic
                    .contains("Invalid setting `networking.java.encryption`")),
                "{diagnostics:?}"
            );
            config.validate().unwrap();
        }
    }

    #[test]
    fn a_proxy_needs_only_its_own_settings() {
        let parse = |source: &str| {
            let path = std::path::Path::new("phynix.toml");
            let (mut config, _, _) = parse_configuration::<PumpkinConfig>(source, path);
            let corrected = config.correct();
            (
                config.validate(),
                config.basic.allow_chat_reports,
                corrected,
            )
        };
        let java = "[networking.java]\nonline_mode = ";
        let proxy =
            "[networking.proxy]\nenabled = true\n[networking.proxy.velocity]\nenabled = true\n";
        let reports = "allow_chat_reports = true\n";

        for java in [
            String::new(),
            format!("{java}true\nencryption = false\n"),
            format!("{java}false\nencryption = false\n"),
        ] {
            let read = parse(&format!("{reports}{java}{proxy}"));
            assert_eq!(read, (Ok(()), true, Vec::new()), "{java}");
        }
        let (valid, reports_used, corrected) =
            parse(&format!("{reports}{java}false\nencryption = false\n"));
        assert_eq!((valid, reports_used, corrected.len()), (Ok(()), false, 1));
        assert!(
            parse(&format!("{java}true\nencryption = false\n"))
                .0
                .is_err()
        );
    }

    #[test]
    fn spanner_reads_the_existing_generated_configuration() {
        let expected = PumpkinConfig::default();
        let source = toml::to_string(&expected).unwrap();
        let (actual, changed, diagnostics) =
            parse_configuration::<PumpkinConfig>(&source, std::path::Path::new("phynix.toml"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(!changed);
        assert_eq!(
            toml::Value::try_from(actual).unwrap(),
            toml::Value::try_from(expected).unwrap()
        );
    }

    #[test]
    fn spanner_preserves_aliases_and_custom_field_formats() {
        let source = r#"
seed = "-42"
op_permission_level = 3
accepts-transfers = false
allow-flight = true
initial_enabled_packs = ["vanilla", "minecart_improvements"]
initial_disabled_packs = ["trade_rebalance"]
[update_checker]
enabled = false
connect_timeout = 3000
[networking.proxy.haproxy]
enabled = true
[networking.java]
keep-alive-time = 25
view_distance = 8
address = "127.0.0.1:25566"
[networking.java.book_size]
enabled = false
page-max = 1024
total-multiplier = 0.75
[networking.java.authentication]
fallback_urls = ["https://example.com/auth"]
[networking.java.authentication.player_profile]
allowed_actions = ["USING_BANNED_SKIN"]
[networking.bedrock.nethernet]
external_ip = ""
[world.chunk]
type = "anvil"
[world.chunk.compression]
algorithm = "ZLib"
level = 3
[world.entity_islands]
unaudited_reach = -1.0
knockback_reach = nan
[resource_pack.bedrock]
packs = [{ uuid = "00000000-0000-0000-0000-000000000001", version = "1.0.0", size = 128, download_url = "https://example.com/pack", path = "packs/family.mcpack" }]
"#;
        let expected: PumpkinConfig = toml::from_str(source).unwrap();
        let (actual, _, diagnostics) =
            parse_configuration::<PumpkinConfig>(source, std::path::Path::new("phynix.toml"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            toml::Value::try_from(actual).unwrap(),
            toml::Value::try_from(expected).unwrap()
        );
    }

    #[test]
    fn new_flattened_and_tagged_sections_need_no_loader_registration() {
        use serde::Serialize;
        use toml_spanner::Toml;

        #[derive(Default, Serialize, Toml)]
        struct FutureConfig {
            #[toml(default)]
            future: FutureSection,
        }
        #[derive(Default, Serialize, Toml)]
        struct FutureSection {
            #[toml(flatten, with = toml_spanner::helper::flatten_any)]
            options: FutureOptions,
        }
        #[derive(Default, Serialize, Toml)]
        struct FutureOptions {
            #[toml(default = 7)]
            limit: u32,
            #[toml(default)]
            strategy: FutureStrategy,
        }
        #[derive(Default, Serialize, Toml)]
        #[toml(tag = "kind")]
        enum FutureStrategy {
            #[default]
            Automatic,
            Custom {
                #[toml(default = 5)]
                value: u32,
                #[toml(default)]
                enabled: bool,
            },
        }
        let source = r#"
[future]
limit = "invalid"
[future.strategy]
kind = "Custom"
value = "invalid"
enabled = true
"#;
        let (config, _, diagnostics) =
            parse_configuration::<FutureConfig>(source, std::path::Path::new("phynix.toml"));
        assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
        assert!(diagnostics[0].contains("Invalid setting `future.limit`"));
        assert!(diagnostics[1].contains("Invalid setting `future.strategy.value`"));
        assert_eq!(config.future.options.limit, 7);
        assert!(matches!(
            config.future.options.strategy,
            FutureStrategy::Custom {
                value: 5,
                enabled: true
            }
        ));
    }

    /// Parses as TOML, but `tps` is an `f32` and this gives it a string.
    const BAD_FIELD_TYPE: &str = r#"
default_level_name = "my-precious-world"
hardcore = true
allow_nether = false
tps = "sixty"
"#;

    /// Valid, but leaves nearly every key for the defaults to fill in.
    const MISSING_VALUES: &str = r#"
default_level_name = "my-precious-world"
"#;

    #[test]
    fn accepts_transfers_defaults_to_true() {
        let config: BasicConfiguration = BasicConfiguration::default();
        assert!(config.accepts_transfers);
    }

    #[test]
    fn accepts_transfers_reads_vanilla_aliases() {
        let config: BasicConfiguration = from_str("accepts-transfers = false").unwrap();
        assert!(!config.accepts_transfers);

        let config: BasicConfiguration = from_str("accepts_transfers = false").unwrap();
        assert!(!config.accepts_transfers);
    }

    #[test]
    fn a_field_of_the_wrong_type_does_not_overwrite_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(PumpkinConfig::get_path());
        fs::write(&path, BAD_FIELD_TYPE).expect("write config");

        let config = PumpkinConfig::load(dir.path()).unwrap();

        assert_eq!(config.basic.default_level_name, "my-precious-world");
        assert!(config.basic.hardcore);
        assert!(!config.basic.allow_nether);
        assert_eq!(config.basic.tps, BasicConfiguration::default().tps);
        assert_eq!(
            fs::read_to_string(&path).expect("read config back"),
            BAD_FIELD_TYPE
        );
    }

    #[test]
    fn a_file_that_could_open_the_server_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PumpkinConfig::get_path());
        for (source, line) in [
            ("tps = 20.0\nwhite_list = yes\n", "line 2 (white_list)"),
            ("[networking.proxy.velocity]\nenabled = 1\n", "line 2"),
            ("[networking.java\nmotd = \"a\"\n", "line 1"),
            ("motd = \"\"\"a\nwhite_list = true\n", "(motd)"),
            ("tps = 20.0\n<<<<<<< mine\nwhite_list = true\n", "line 2"),
            ("white_list = true\nwhite_list = false\n", "line 2"),
            (
                "[networking.java]\nkeep_alive_time = 0\n",
                "keep_alive_time",
            ),
            ("tps = 20.0\nwhite-list = true\n", "line 2 (white-list)"),
            ("[world]\nwhite_list = true\n", "line 2 (white_list)"),
            ("[whitelist]\nenabled = true\n", "line 1 (whitelist)"),
            (
                "[commands.overrides.say]\nenabled = false\nwhite_list = true\n",
                "line 3",
            ),
            ("default_level_name = 5\n", "line 1"),
            ("[networking.java]\naddress = 25565\n", "line 2"),
            (
                "[networking.bedrock.nethernet]\naddress = localhost:19132\n",
                "line 2",
            ),
            ("[networking.query]\naddress = 25565\n", "line 2"),
            ("[world.chunk]\ntype = \"zip\"\n", "line 2"),
            ("[world.chunk]\ntyp = \"anvil\"\n", "type"),
            ("[world]\nchunk = \"anvil\"\n", "line 2"),
        ] {
            fs::write(&path, source).unwrap();
            let error = PumpkinConfig::load(dir.path()).err().unwrap();
            assert!(error.contains(line), "{error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }
        let command = "white_list = true\n[commands.overrides.whitelist]\npermission_level = 4\n";
        fs::write(&path, command).unwrap();
        assert!(PumpkinConfig::load(dir.path()).unwrap().basic.white_list);
        fs::write(&path, "[world.chunk]\ntype = \"Anvil\"\n").unwrap();
        let chunk = PumpkinConfig::load(dir.path())
            .unwrap()
            .advanced
            .world
            .chunk;
        assert!(matches!(chunk, ChunkConfig::Anvil(_)));
        fs::create_dir(dir.path().join("data")).unwrap();
        let list = dir.path().join("data/whitelist.json");
        fs::write(&path, "tps = 20.0\n").unwrap();
        fs::write(&list, r#"[{"uuid": "a", "name": "b"}]"#).unwrap();
        let error = PumpkinConfig::load(dir.path()).err().unwrap();
        assert!(error.contains("white_list is missing"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "tps = 20.0\n");
        fs::write(&path, b"motd = \"\xff\"\nwhite_list = true").unwrap();
        assert!(PumpkinConfig::load(dir.path()).is_err());
        let secret = "[networking.proxy.velocity]\nsecret = xyzzy\n";
        fs::write(&path, secret).unwrap();
        let error = PumpkinConfig::load(dir.path()).err().unwrap();
        assert!(!error.contains("xyzzy"), "{error}");
    }

    #[test]
    fn a_world_keeps_its_format_until_one_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PumpkinConfig::get_path());
        let regions = dir
            .path()
            .join("world/dimensions/minecraft/overworld/region");
        fs::create_dir_all(&regions).unwrap();
        fs::write(regions.join("r.0.-1.mca"), "").unwrap();
        let uses_anvil = || {
            let chunk = PumpkinConfig::load(dir.path())
                .unwrap()
                .advanced
                .world
                .chunk;
            matches!(chunk, ChunkConfig::Anvil(_))
        };
        // Without a file, with a file that says nothing about it and after it was filled in.
        assert!(uses_anvil() && uses_anvil());
        for source in ["tps = 20.0\n", "[world.chunks]\ntype = \"pump\"\n"] {
            fs::write(&path, source).unwrap();
            assert!(uses_anvil() && uses_anvil(), "{source}");
            assert!(
                fs::read_to_string(&path)
                    .unwrap()
                    .contains("type = \"anvil\"")
            );
        }
        fs::write(&path, "[world.chunk]\ntype = \"pump\"\n").unwrap();
        assert!(!uses_anvil());
        fs::write(&path, "").unwrap();
        fs::remove_dir_all(dir.path().join("world")).unwrap();
        assert!(!uses_anvil());
    }

    #[test]
    fn a_value_out_of_its_range_is_reported() {
        assert_eq!(PumpkinConfig::default().out_of_range(), [""; 0]);
        let source = "[performance.entities.limits]\nglobal = 0\nitems = 0\n\
                      [player_data]\nsave_player_cron_interval = 0\n";
        let found = toml::from_str::<PumpkinConfig>(source).unwrap();
        let found = found.out_of_range();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("performance.entities.limits.global takes"));
        assert!(found[1].starts_with("player_data.save_player_cron_interval takes"));
    }

    #[test]
    fn a_name_that_nothing_reads_is_reported() {
        let first_start = toml::to_string(&PumpkinConfig::default()).unwrap();
        assert_eq!(PumpkinConfig::find_unknown(&first_start), [""; 0]);
        let source = "allow-flight = true\ndefault_gamemod = \"Creative\"\nxyz = 1\n\
                      [networking.java]\nhardcore = true\n[plugins.overrides.mine]\n\
                      [java]\n[networking.proxy.velocity]\nhunter2 = \"\"\n";
        let found = PumpkinConfig::find_unknown(source).join("\n");
        let hints: Vec<_> = found
            .lines()
            .map(|line| line.split_once(": ").unwrap())
            .collect();
        assert_eq!(hints.len(), 5, "{found}");
        assert!(hints[0].0 == "line 2" && hints[0].1.ends_with("mean default_gamemode?"));
        assert!(
            hints[1].0 == "line 3" && hints[1].1.ends_with("no effect"),
            "{found}"
        );
        assert!(
            hints[2].0 == "line 5" && hints[2].1.ends_with("mean hardcore?"),
            "{found}"
        );
        assert!(hints[3].1.contains("networking.java or "), "{found}");
        assert!(
            hints[4].0 == "line 9" && !found.contains("hunter2"),
            "{found}"
        );
    }

    #[test]
    fn missing_values_are_still_filled_in() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(PumpkinConfig::get_path());
        fs::write(&path, MISSING_VALUES).expect("write config");

        let config = PumpkinConfig::load(dir.path()).unwrap();

        assert_eq!(config.basic.default_level_name, "my-precious-world");

        let on_disk = fs::read_to_string(&path).expect("read config back");
        assert!(on_disk.contains("my-precious-world"), "{on_disk}");
        assert!(on_disk.contains("allow_nether"), "{on_disk}");
    }
}
