use std::{
    collections::BTreeMap,
    net::{SocketAddr, ToSocketAddrs},
    num::NonZero,
    path::Path,
};

use pumpkin_config::{MAX_VIEW_DISTANCE, PumpkinConfig, networking::NetworkingConfig};
use pumpkin_util::{Difficulty, GameMode, permission::PermissionLvl, world_seed::Seed};
use yaml_rust2::{Yaml, YamlLoader};

use super::{PROPERTIES, Report, names, read_text};

const SPIGOT_CONFIG: &str = "spigot.yml";
const GLOBAL_CONFIG: &str = "config/paper-global.yml";
const TOKEN_CONFIG: &str = "plugins/BungeeGuard/config.yml";
const FAVICON: &str = "server-icon.png";

/// Settings that Phynix has no counterpart for, with the value that changes nothing.
const WITHOUT_COUNTERPART: [(&str, &str); 27] = [
    ("allowed-connection-ids", ""),
    ("bug-report-link", ""),
    ("debug", "false"),
    ("enable-code-of-conduct", "false"),
    ("enable-jmx-monitoring", "false"),
    ("enable-legacy-status", "true"),
    ("enable-rcon", "false"),
    ("enable-status", "true"),
    ("entity-broadcast-range-percentage", "100"),
    ("function-permission-level", "2"),
    ("generate-structures", "true"),
    ("generator-settings", "{}"),
    ("hide-online-players", "false"),
    ("key-rotation-period-seconds", "60"),
    ("level-type", "minecraft:normal"),
    ("management-server-enabled", "false"),
    ("max-chained-neighbor-updates", "1000000"),
    ("max-tick-time", "60000"),
    ("max-world-size", "29999984"),
    ("pause-when-empty-seconds", "60"),
    ("rate-limit", "0"),
    ("region-file-compression", "deflate"),
    ("resource-pack-id", ""),
    ("sync-chunk-writes", "true"),
    ("text-filtering-config", ""),
    ("text-filtering-version", "0"),
    ("use-native-transport", "true"),
];

/// Game rules of the world by now. A server for a world that we can read ignores them.
const GAME_RULES: [(&str, &str); 3] = [
    ("enable-command-block", "false"),
    ("pvp", "true"),
    ("spawn-monsters", "true"),
];

pub struct Settings {
    pub config: PumpkinConfig,
    pub level_name: String,
    /// Those of [`GAME_RULES`] that the old server still had in its settings.
    pub game_rules: Vec<&'static str>,
}

pub fn read(folder: &Path, report: &mut Report) -> Result<Settings, String> {
    let content = read_text(&folder.join(PROPERTIES))?.unwrap_or_default();
    let properties = Properties(parse_properties(&content));
    let mut config = PumpkinConfig::default();

    // Who may join. The others are read like the old server did, but a typo must not open these.
    let online_mode = properties.sure_flag("online-mode", true)?;
    let is_new = report.is_new;
    config.basic.white_list = properties.sure_flag("white-list", !is_new)?;
    config.basic.enforce_whitelist = properties.sure_flag("enforce-whitelist", false)?;
    config.advanced.networking.java.online_mode = online_mode;
    // Vanilla only encrypts for the check of an account, and a proxy can't answer the request.
    config.advanced.networking.java.encryption = online_mode;
    proxy(folder, online_mode, &mut config.advanced.networking, report)?;

    basic(folder, &properties, &mut config);
    network(&properties, &mut config.advanced.networking)?;
    dimensions(folder, &properties, &mut config)?;

    let pack = &mut config.advanced.resource_pack.java;
    properties
        .text("resource-pack", "")
        .clone_into(&mut pack.url);
    pack.enabled = !pack.url.is_empty();
    properties
        .text("resource-pack-sha1", "")
        .clone_into(&mut pack.sha1);
    pack.force = properties.flag("require-resource-pack", false);
    pack.prompt_message = prompt(properties.text("resource-pack-prompt", ""));

    report.taken.insert(
        0,
        format!(
            "Settings of {PROPERTIES}, now in phynix.toml: online mode {}, whitelist {}, {} players",
            on(online_mode),
            on(config.basic.white_list),
            config.advanced.networking.java.max_players
        ),
    );
    without_counterpart(folder, &properties, report);
    Ok(Settings {
        config,
        level_name: properties.text("level-name", "world").to_owned(),
        game_rules: changed(&properties, &GAME_RULES),
    })
}

const fn on(flag: bool) -> &'static str {
    if flag { "on" } else { "off" }
}

fn basic(folder: &Path, properties: &Properties, config: &mut PumpkinConfig) {
    let basic = &mut config.basic;
    let seed = properties.text("level-seed", "");
    if !seed.trim().is_empty() {
        basic.seed = Seed::from(seed);
    }
    basic.default_difficulty = match properties.text("difficulty", "easy") {
        "peaceful" | "0" => Difficulty::Peaceful,
        "normal" | "2" => Difficulty::Normal,
        "hard" | "3" => Difficulty::Hard,
        _ => Difficulty::Easy,
    };
    basic.default_gamemode = match properties.text("gamemode", "survival") {
        "creative" | "1" => GameMode::Creative,
        "adventure" | "2" => GameMode::Adventure,
        "spectator" | "3" => GameMode::Spectator,
        _ => GameMode::Survival,
    };
    basic.op_permission_level = match properties.number("op-permission-level", 4) {
        i64::MIN..=0 => PermissionLvl::Zero,
        1 => PermissionLvl::One,
        2 => PermissionLvl::Two,
        3 => PermissionLvl::Three,
        _ => PermissionLvl::Four,
    };
    basic.force_gamemode = properties.flag("force-gamemode", false);
    basic.hardcore = properties.flag("hardcore", false);
    basic.allow_flight = properties.flag("allow-flight", false);
    basic.accepts_transfers = properties.flag("accepts-transfers", false);
    basic.scrub_ips = !properties.flag("log-ips", true);
    basic.spawn_protection = clamped(properties.number("spawn-protection", 16));
    basic.player_idle_timeout = properties
        .number("player-idle-timeout", 0)
        .clamp(0, i64::from(i32::MAX)) as i32;
    // Without accounts nobody has a key to sign with.
    basic.allow_chat_reports = config.advanced.networking.java.online_mode
        && properties.flag("enforce-secure-profile", true);
    properties
        .text("status-contact-details", "")
        .clone_into(&mut basic.status_contact_details);
    basic.initial_enabled_packs = properties.list("initial-enabled-packs", "vanilla");
    basic.initial_disabled_packs = properties.list("initial-disabled-packs", "");
    if folder.join(FAVICON).is_file() {
        basic.favicon_path = Some(FAVICON.to_owned());
    }
    config.advanced.commands.broadcast_console_to_ops =
        properties.flag("broadcast-console-to-ops", true);
    // Vanilla has no limit at 0.
    let threshold = |key| match properties.number(key, 10) {
        ..=0 => Some(u32::MAX),
        10 => None,
        seconds => Some(clamped(seconds)),
    };
    let anti_spam = &mut config.advanced.chat.anti_spam;
    anti_spam.chat_spam_threshold_seconds = threshold("chat-spam-threshold-seconds");
    anti_spam.command_spam_threshold_seconds = threshold("command-spam-threshold-seconds");
    config.advanced.pvp.enabled = properties.flag("pvp", true);
}

fn network(properties: &Properties, networking: &mut NetworkingConfig) -> Result<(), String> {
    let port = |key, default| {
        u16::try_from(properties.number(key, default))
            .map_err(|_| format!("{key} in {PROPERTIES} is no port"))
    };
    let java_port = port("server-port", 25565)?;
    let query_port = port("query.port", i64::from(java_port))?;
    let host = properties.text("server-ip", "").trim();
    let ip = if host.is_empty() {
        networking.java.address.ip()
    } else {
        (host, 0)
            .to_socket_addrs()
            .ok()
            .and_then(|mut addresses| addresses.next())
            .ok_or_else(|| format!("server-ip in {PROPERTIES} is no address of this machine"))?
            .ip()
    };
    networking.java.address = SocketAddr::new(ip, java_port);
    networking.query.address = SocketAddr::new(ip, query_port);
    networking.query.enabled = properties.flag("enable-query", false);
    // It would be a second door that nobody asked for, past the proxy and the bans.

    networking.management.status_heartbeat_interval =
        clamped(properties.number("status-heartbeat-interval", 0));

    let java = &mut networking.java;
    java.view_distance = distance(properties.number("view-distance", 10));
    java.simulation_distance = distance(properties.number("simulation-distance", 10));
    // For us 0 is no limit.
    java.max_players = clamped(properties.number("max-players", 20)).max(1);
    properties
        .text("motd", "A Minecraft Server")
        .clone_into(&mut java.motd);
    java.authentication.prevent_proxy_connections =
        properties.flag("prevent-proxy-connections", false);
    let threshold = properties.number("network-compression-threshold", 256);
    java.compression.enabled = threshold >= 0;
    if java.compression.enabled {
        java.compression.info.threshold = clamped(threshold);
    }
    Ok(())
}

fn clamped(number: i64) -> u32 {
    number.clamp(0, i64::from(u32::MAX)) as u32
}

fn distance(chunks: i64) -> NonZero<u8> {
    NonZero::new(chunks.clamp(2, i64::from(MAX_VIEW_DISTANCE)) as u8).unwrap_or(NonZero::<u8>::MIN)
}

/// The old server took text or a text component, we only take text.
fn prompt(prompt: &str) -> String {
    let component: serde_json::Value = match serde_json::from_str(prompt) {
        Ok(component) => component,
        Err(_) => return prompt.to_owned(),
    };
    component
        .as_str()
        .or_else(|| component.get("text")?.as_str())
        .unwrap_or(prompt)
        .to_owned()
}

fn dimensions(
    folder: &Path,
    properties: &Properties,
    config: &mut PumpkinConfig,
) -> Result<(), String> {
    let global = yaml(folder, GLOBAL_CONFIG)?;
    let bukkit = yaml(folder, "bukkit.yml")?;
    config.basic.allow_nether = flag(&global["misc"]["enable-nether"], "enable-nether")?
        .unwrap_or_else(|| properties.flag("allow-nether", true));
    config.basic.allow_end = flag(&global["misc"]["enable-end"], "enable-end")?
        .or(flag(&bukkit["settings"]["allow-end"], "allow-end")?)
        .unwrap_or(true);
    Ok(())
}

/// Behind a proxy the server believes who somebody is. Without the secret it would believe
/// everybody, so nothing here falls back to something else.
fn proxy(
    folder: &Path,
    online_mode: bool,
    networking: &mut NetworkingConfig,
    report: &mut Report,
) -> Result<(), String> {
    let global = yaml(folder, GLOBAL_CONFIG)?;
    let spigot = yaml(folder, SPIGOT_CONFIG)?;
    let proxies = &global["proxies"];
    let velocity = &proxies["velocity"];
    if !online_mode {
        // The old server wrote all of its settings, so without this one the file is cut off.
        for (file, value, setting) in [
            (
                GLOBAL_CONFIG,
                &velocity["enabled"],
                "proxies.velocity.enabled",
            ),
            (
                SPIGOT_CONFIG,
                &spigot["settings"]["bungeecord"],
                "settings.bungeecord",
            ),
        ] {
            if value.is_badvalue() && folder.join(file).exists() {
                return Err(format!(
                    "{file} is damaged: {setting} is missing, which says whether a proxy checks \
                     the players"
                ));
            }
        }
    }
    let has_velocity = flag(&velocity["enabled"], "velocity")? == Some(true);
    let has_bungeecord = flag(&proxies["bungee-cord"]["enabled"], "bungee-cord")? == Some(true)
        || flag(&spigot["settings"]["bungeecord"], "bungeecord")? == Some(true);

    let proxy = &mut networking.proxy;
    if flag(&proxies["proxy-protocol"], "proxy-protocol")? == Some(true) {
        proxy.enabled = true;
        proxy.haproxy.enabled = true;
        report.taken.push("The PROXY protocol".to_owned());
    }
    if online_mode {
        if has_velocity || has_bungeecord {
            report.notes.push(format!(
                "The forwarding of a proxy is off, because online-mode is true in {PROPERTIES}"
            ));
        }
    } else if has_velocity {
        if velocity["secret"].as_i64().is_some() || velocity["secret"].as_f64().is_some() {
            return Err(format!(
                "the secret of Velocity in {GLOBAL_CONFIG} is a number. Put quotes around it"
            ));
        }
        let secret = std::env::var("PAPER_VELOCITY_SECRET")
            .ok()
            .filter(|secret| !secret.is_empty())
            .or_else(|| velocity["secret"].as_str().map(str::to_owned))
            .filter(|secret| !secret.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "Velocity forwarding is on in {GLOBAL_CONFIG}, but there is no secret, so \
                     anybody could join under any name"
                )
            })?;
        proxy.enabled = true;
        proxy.velocity.enabled = true;
        proxy.velocity.secret = secret;
        proxy.online_mode = flag(&velocity["online-mode"], "online-mode")?.unwrap_or(true);
        report
            .taken
            .push("The forwarding of Velocity with its secret".to_owned());
    } else if has_bungeecord {
        let guard = yaml(folder, TOKEN_CONFIG)?;
        let tokens: Vec<&str> = guard["allowed-tokens"]
            .as_vec()
            .into_iter()
            .flatten()
            .filter_map(Yaml::as_str)
            .filter(|token| !token.trim().is_empty())
            .collect();
        let [token] = tokens[..] else {
            return Err(format!(
                "BungeeCord forwarding is on, but {TOKEN_CONFIG} has {} tokens instead of one, so \
                 anybody who reaches this port could join under any name",
                tokens.len()
            ));
        };
        proxy.enabled = true;
        proxy.bungeecord.enabled = true;
        token.clone_into(&mut proxy.bungeecord.secret);
        proxy.online_mode =
            flag(&proxies["bungee-cord"]["online-mode"], "online-mode")?.unwrap_or(true);
        report
            .taken
            .push("The forwarding of BungeeCord with its token".to_owned());
    } else if folder.join("mods").is_dir() {
        return Err(format!(
            "online-mode is false in {PROPERTIES} and the old server had mods. Phynix can't tell \
             whether one of them checked the players"
        ));
    } else {
        report.notes.push(format!(
            "online-mode is false in {PROPERTIES}: anybody can join under any name, like before"
        ));
    }
    Ok(())
}

fn changed(properties: &Properties, settings: &[(&'static str, &str)]) -> Vec<&'static str> {
    settings
        .iter()
        .filter(|(key, default)| {
            let value = properties.text(key, default);
            value != *default && !value.is_empty()
        })
        .map(|(key, _)| *key)
        .collect()
}

fn without_counterpart(folder: &Path, properties: &Properties, report: &mut Report) {
    let settings: Vec<_> = changed(properties, &WITHOUT_COUNTERPART)
        .into_iter()
        // The old server turned it off itself.
        .filter(|key| *key != "pause-when-empty-seconds" || properties.number(key, -1) >= 0)
        .collect();
    if !settings.is_empty() {
        report.notes.push(format!(
            "Phynix doesn't have these settings of {PROPERTIES}: {}",
            settings.join(", ")
        ));
    }
    if properties.number("max-players", 20) <= 0 {
        report
            .notes
            .push("max-players is 0 in server.properties, but 1 is the least".to_owned());
    }
    let mut files: Vec<String> = [
        "bukkit.yml",
        "commands.yml",
        "permissions.yml",
        "spigot.yml",
    ]
    .into_iter()
    .filter(|file| folder.join(file).exists())
    .map(str::to_owned)
    .collect();
    files.extend(
        names(&folder.join("config"))
            .into_iter()
            .map(|file| format!("config/{file}")),
    );
    if !files.is_empty() {
        report.notes.push(format!(
            "The other settings in {} were not taken over",
            files.join(", ")
        ));
    }
    if folder.join("mods").is_dir() {
        report.notes.push("Mods don't run on Phynix".to_owned());
    }
}

/// A missing file is [`Yaml::BadValue`], like a missing key.
pub fn yaml(folder: &Path, file: &str) -> Result<Yaml, String> {
    let Some(content) = read_text(&folder.join(file))? else {
        return Ok(Yaml::BadValue);
    };
    let content = content.trim_start_matches('\u{feff}');
    let documents = YamlLoader::load_from_str(content)
        .map_err(|error| format!("{file} is damaged ({error})"))?;
    documents
        .into_iter()
        .next()
        .filter(|root| root.as_hash().is_some() && !content.contains('\0'))
        .ok_or_else(|| format!("{file} is damaged"))
}

/// The old server also knew the older words of YAML for a flag.
fn flag(value: &Yaml, name: &str) -> Result<Option<bool>, String> {
    if value.is_badvalue() || value.is_null() {
        return Ok(None);
    }
    let word = match value {
        Yaml::Boolean(flag) => return Ok(Some(*flag)),
        Yaml::String(word) => word.to_lowercase(),
        _ => String::new(),
    };
    match word.as_str() {
        "true" | "yes" | "on" => Ok(Some(true)),
        "false" | "no" | "off" => Ok(Some(false)),
        _ => Err(format!("the setting {name} is neither true nor false")),
    }
}

struct Properties(BTreeMap<String, String>);

impl Properties {
    fn text<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.0.get(key).map_or(default, String::as_str)
    }

    fn flag(&self, key: &str, default: bool) -> bool {
        self.0
            .get(key)
            .map_or(default, |value| value.eq_ignore_ascii_case("true"))
    }

    fn sure_flag(&self, key: &str, default: bool) -> Result<bool, String> {
        self.0.get(key).map_or(Ok(default), |value| {
            value
                .trim()
                .to_lowercase()
                .parse()
                .map_err(|_| format!("{key} in {PROPERTIES} is neither true nor false"))
        })
    }

    fn number(&self, key: &str, default: i64) -> i64 {
        self.0
            .get(key)
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(default)
    }

    fn list(&self, key: &str, default: &str) -> Vec<String> {
        self.text(key, default)
            .split(',')
            .map(str::trim)
            .filter(|pack| !pack.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

/// `java.util.Properties.load`
fn parse_properties(content: &str) -> BTreeMap<String, String> {
    let mut properties = BTreeMap::new();
    let content = content.replace("\r\n", "\n");
    let mut lines = content.split(['\n', '\r']).map(java_trim_start);
    while let Some(line) = lines.next() {
        if line.is_empty() || line.starts_with(['#', '!']) {
            continue;
        }
        let mut line = line.to_owned();
        while (line.len() - line.trim_end_matches('\\').len()) & 1 == 1 {
            line.pop();
            match lines.next() {
                Some(next) => line.push_str(next),
                None => break,
            }
        }

        let mut escaped = false;
        let end = line
            .find(|character| {
                let is_end = !escaped && matches!(character, '=' | ':' | ' ' | '\t' | '\x0c');
                escaped = character == '\\' && !escaped;
                is_end
            })
            .unwrap_or(line.len());
        let (key, value) = line.split_at(end);
        let value = java_trim_start(value);
        let value = java_trim_start(value.strip_prefix(['=', ':']).unwrap_or(value));
        properties.insert(unescape(key), unescape(value));
    }
    properties
}

fn java_trim_start(line: &str) -> &str {
    line.trim_start_matches([' ', '\t', '\x0c'])
}

fn unescape(text: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        let character = if character == '\\' {
            match characters.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('f') => '\x0c',
                Some('u') => {
                    let digits: String = characters.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&digits, 16).unwrap_or(0xFFFD));
                    continue;
                }
                Some(other) => other,
                None => break,
            }
        } else {
            character
        };
        units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}
