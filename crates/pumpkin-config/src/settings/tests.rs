use std::fmt::Write;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use super::*;
use crate::LoadConfiguration;

/// A running server without the server.
struct Running {
    folder: TempDir,
    basic: Live<BasicConfiguration>,
    advanced: Live<AdvancedConfiguration>,
    telemetry: Live<TelemetryConfig>,
    file: SettingsFile,
}

impl Running {
    fn start(source: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("phynix.toml");
        fs::write(&path, source).unwrap();
        let config = file::read(source).unwrap();
        Self {
            folder,
            basic: config.basic.into(),
            advanced: config.advanced.into(),
            telemetry: config.telemetry.into(),
            file: SettingsFile::open(path, vec![("networking.query.address", "--port")]),
        }
    }

    fn settings(&self) -> Settings<'_> {
        Settings {
            basic: &self.basic,
            advanced: &self.advanced,
            telemetry: &self.telemetry,
            file: Some(&self.file),
        }
    }

    fn source(&self) -> String {
        fs::read_to_string(&self.file.path).unwrap()
    }

    fn set(&self, path: &str, to: To) -> Result<Changed, String> {
        self.settings()
            .change(&console(), &[Change::new(path, to)], |_| {})
            .map(|mut changed| changed.remove(0))
            .map_err(|error| error.to_string())
    }
}

fn console() -> Actor {
    Actor {
        name: "Console".to_string(),
        console: true,
    }
}

fn operator() -> Actor {
    Actor {
        name: "Alex".to_string(),
        console: false,
    }
}

fn to(value: &str) -> To {
    To::Value(value.to_string())
}

const FILE: &str = r#"# My server, do not touch!
hardcore = false
accepts-transfers   =   false     # Tom wants it
tps = 20.0

# only for events
[pvp]  # fights
enabled = true  # yes
swing = true

[networking.java]
# the first line of the list
motd = 'Hello'
view_distance = 10 # low

[networking]
[networking.proxy.velocity]
secret = "hunter2" # from Tom

[performance.entities.limits]
exempt_items = [
    "minecraft:elytra", # wings
    "minecraft:beacon",
] # end of the list
# last words
"#;

#[test]
fn every_setting_explains_itself_and_reads_what_it_shows() {
    let running = Running::start(
        "[commands.overrides.tp]\n[plugins.overrides.\"a.b\".environment]\nKEY = \"x\"\n[world.chunk]\ntype = \"anvil\"\n",
    );
    let all = running.settings().all();
    assert!(all.len() > 200);
    for view in &all {
        let path = &view.setting.path;
        assert!(!view.setting.description.is_empty(), "{path}");
        assert!(!view.setting.description.contains(['[', '`']), "{path}");
        assert_eq!(view.waiting, None, "{path}");
        let node = Node::find(path).unwrap();
        assert_eq!(&node.path(), path);
        let value = tree::get(&running.settings().running(), &node.path).cloned();
        let read = match &view.value {
            Shown::Text(text) => value::parse(&node, text),
            Shown::List(texts) if view.setting.kind != Kind::Records => {
                value::parse_list(&node, texts)
            }
            _ => continue,
        };
        assert!(same(read.as_ref().ok(), value.as_ref()), "{path}: {read:?}");
    }
}

#[test]
fn the_file_keeps_everything_the_owner_wrote() {
    let running = Running::start(FILE);
    let settings = running.settings();
    let changes = [
        Change::new("accepts_transfers", to("true")),
        Change::new("tps", to("19.9")),
        Change::new("pvp.enabled", to("off")),
        Change::new("networking.java.view_distance", to("12")),
        Change::new("networking.java.max_players", to("50")),
        Change::new("chat.anti_spam.message_cost", to("5")),
        Change::new(
            "performance.entities.limits.exempt_items",
            To::With("minecraft:dirt".to_string()),
        ),
    ];
    let changed = settings.change(&console(), &changes, |_| {}).unwrap();

    assert_eq!(
        running.source(),
        FILE.replace("=   false ", "=   true ")
            .replace("tps = 20.0", "tps = 19.9")
            .replace("enabled = true  # yes", "enabled = false  # yes")
            .replace(
                "view_distance = 10 # low\n",
                "view_distance = 12 # low\nmax_players = 50\n"
            )
            .replace(
                "\"minecraft:beacon\",\n",
                "\"minecraft:beacon\",\n    \"minecraft:dirt\",\n"
            )
            .replace(
                "] # end of the list\n",
                "] # end of the list\n\n[chat.anti_spam]\nmessage_cost = 5\n"
            )
    );
    assert!(running.basic.accepts_transfers);
    assert_eq!(running.basic.tps, 19.9);
    assert_eq!(settings.get("tps").unwrap().value.to_string(), "19.9");
    assert!(!running.advanced.pvp.enabled);
    assert_eq!(running.advanced.networking.java.view_distance.get(), 12);
    assert_eq!(running.advanced.chat.anti_spam.message_cost, 5);
    assert_eq!(changed[1].old.to_string(), "20");
    assert_eq!(changed[1].new.to_string(), "19.9");

    running.set("tps", To::Default).unwrap();
    assert!(running.source().contains("tps = 20.0\n"));
}

#[test]
fn a_new_version_adds_its_settings_without_touching_the_rest() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("phynix.toml");
    fs::write(&path, FILE).unwrap();

    let config = PumpkinConfig::load(folder.path()).unwrap();
    let filled = fs::read_to_string(&path).unwrap();
    assert!(!config.basic.accepts_transfers);

    let mut rest = filled.lines();
    for line in FILE.lines() {
        assert!(
            rest.any(|filled| filled == line),
            "{line} is gone from\n{filled}"
        );
    }
    assert!(!filled.contains("accepts_transfers"), "{filled}");
    let everything = tree_of(&config).unwrap();
    for node in Node::root().settings(&[&everything]) {
        let missing = tree::get(&everything, &node.path).is_some()
            && !filled.contains(node.path.last().unwrap().as_str())
            && node.path() != "accepts_transfers";
        assert!(!missing, "{} is missing in\n{filled}", node.path());
    }
    // The second start has nothing to add.
    let _ = PumpkinConfig::load(folder.path()).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), filled);
}

#[test]
fn nonsense_is_refused_and_changes_nothing() {
    let running = Running::start(FILE);
    for (path, value, answer) in [
        (
            "pvp.enabled",
            "maybe",
            "pvp.enabled takes true or false, not \"maybe\".",
        ),
        (
            "networking.java.view_distance",
            "65",
            "networking.java.view_distance takes a whole number from 2 to 64, not \"65\".",
        ),
        (
            "default_gamemode",
            "Flying",
            "default_gamemode takes Survival, Creative, Adventure or Spectator, not \"Flying\".",
        ),
        (
            "tps",
            "NaN",
            "tps takes a number from 1 to 100, not \"NaN\".",
        ),
        (
            "networking.java.address",
            "localhost",
            "networking.java.address takes an address with a port, like 0.0.0.0:25565, not \"localhost\".",
        ),
        (
            "networking.java.encryption",
            "false",
            "networking.java.online_mode only works with networking.java.encryption. Behind a proxy, turn on networking.proxy.",
        ),
        (
            "world.chunk.compression.level",
            "3",
            "world.chunk.compression.level isn't used with the other settings as they are.",
        ),
        (
            "networking.java.modt",
            "Hi",
            "There is no setting networking.java.modt. /phynix config search finds settings by a word.",
        ),
        (
            "motd",
            "Hi",
            "There is no setting motd. Do you mean networking.lan_broadcast.motd or networking.java.motd or networking.bedrock.motd?",
        ),
        ("pvp", "true", "pvp is a section with several settings."),
    ] {
        assert_eq!(running.set(path, to(value)).unwrap_err(), answer);
    }
    assert_eq!(
        running
            .set("networking.java.motd", to(&"x".repeat(2001)))
            .unwrap_err(),
        "networking.java.motd can have at most 2000 characters."
    );
    // One wrong value takes the good ones with it.
    let changes = [
        Change::new("hardcore", to("true")),
        Change::new(
            "performance.entities.tick_throttling.start_threshold",
            to("2"),
        ),
    ];
    let error = running
        .settings()
        .change(&console(), &changes, |_| {})
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "performance.entities.tick_throttling.start_threshold (2) must be less than max_threshold (0.9)."
    );
    assert_eq!(running.source(), FILE);

    // If the file can't be written, the server doesn't change either.
    fs::create_dir_all(running.folder.path().join(".phynix.toml.new/x")).unwrap();
    let error = running.set("pvp.enabled", to("false")).unwrap_err();
    assert!(
        error.starts_with("phynix.toml can't be written: "),
        "{error}"
    );
    assert_eq!(running.source(), FILE);
    assert!(running.advanced.pvp.enabled);
    fs::remove_dir_all(running.folder.path().join(".phynix.toml.new")).unwrap();

    // Neither does a file with a mistake in it.
    let broken = FILE.replace("swing = true", "swing = perhaps");
    fs::write(&running.file.path, &broken).unwrap();
    let error = running.set("pvp.enabled", to("false")).unwrap_err();
    assert!(
        error.starts_with("There is a mistake in phynix.toml, please correct it first. It is in line 9 (pvp.swing): "),
        "{error}"
    );
    assert_eq!(running.source(), broken);

    // A password in the wrong place is still a password.
    let password = FILE.replace("[pvp]", "[networking.management]\n\"hunter2\"\n[pvp]");
    assert_ne!(password, FILE);
    fs::write(&running.file.path, &password).unwrap();
    let error = running.set("pvp.enabled", to("false")).unwrap_err();
    assert!(!error.contains("hunter2"), "{error}");
}

/// The start corrects some values and leaves the file as it is, so they can't stop anything later.
#[test]
fn a_value_that_the_start_corrects_stops_no_change() {
    let source = FILE.replace("view_distance = 10", "view_distance = 100");
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("phynix.toml"), &source).unwrap();
    let config = PumpkinConfig::load(folder.path()).unwrap();
    let filled = fs::read_to_string(folder.path().join("phynix.toml")).unwrap();
    assert!(filled.contains("view_distance = 100 # low"));
    assert!(filled.contains("white_list = false"), "{filled}");

    let mut running = Running::start(&source);
    running.basic = config.basic.into();
    running.advanced = config.advanced.into();
    running.set("white_list", to("true")).unwrap();
    assert!(running.basic.white_list);
    assert!(running.source().contains("white_list = true"));
    assert!(running.source().contains("view_distance = 100 # low"));
    running
        .set("networking.java.motd", to(&"x".repeat(2001)))
        .unwrap_err();

    let edited = running.source().replace("swing = true", "swing = false");
    fs::write(&running.file.path, edited).unwrap();
    let changed = running.settings().reload(&console(), |_| {}).unwrap();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert!(!running.advanced.pvp.swing);
    assert_eq!(running.advanced.networking.java.view_distance.get(), 64);
}

#[test]
fn a_setting_that_needs_a_restart_only_changes_in_the_file() {
    let running = Running::start(FILE);
    let changed = running.set("hardcore", to("true")).unwrap();
    assert_eq!(changed.effect, Effect::Restart);
    assert!(!running.basic.hardcore);
    let view = running.settings().get("hardcore").unwrap();
    assert_eq!(view.value.to_string(), "false");
    assert_eq!(view.waiting.unwrap().to_string(), "true");

    // The owner changes the file, and reloads it. That hardcore waits is no news.
    let edited = running
        .source()
        .replace("'Hello'", "'Bye'")
        .replace("hardcore = true", "hardcore = true\nallow_end = false")
        + "\n[networking.query]\naddress = \"0.0.0.0:1\"\n[performance.redstone.activation_limit.overrides]\n\"minecraft:repeater\" = 5\n";
    fs::write(&running.file.path, edited).unwrap();
    let mut reacted = Vec::new();
    let changed = running
        .settings()
        .reload(&operator(), |paths| reacted = paths.to_vec())
        .unwrap();
    let mut paths: Vec<_> = changed
        .iter()
        .map(|change| (change.path.as_str(), change.new.to_string()))
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            ("allow_end", "false".to_string()),
            ("networking.java.motd", "Bye".to_string()),
            (
                "performance.redstone.activation_limit.overrides.minecraft:observer",
                "not set".to_string()
            ),
            (
                "performance.redstone.activation_limit.overrides.minecraft:repeater",
                "5".to_string()
            ),
        ]
    );
    assert!(reacted.iter().any(|path| path == "networking.java.motd"));
    assert_eq!(running.advanced.networking.java.motd, "Bye");
    let overrides = &running
        .advanced
        .performance
        .redstone
        .activation_limit
        .overrides;
    assert_eq!(
        overrides.iter().collect::<Vec<_>>(),
        [(&"minecraft:repeater".to_string(), &5)]
    );
    assert!(running.basic.allow_end);
}

#[test]
fn power_over_the_machine_needs_the_console_and_secrets_stay_secret() {
    let running = Running::start(FILE);
    let change = |who: &Actor, path: &str, value: &str| {
        running
            .settings()
            .change(who, &[Change::new(path, to(value))], |_| {})
            .map_err(|error| error.to_string())
    };
    for (path, value) in [
        ("plugins.verify_signatures", "false"),
        ("plugins.overrides.evil.allowed_permissions", "fs.write"),
        ("networking.java.address", "0.0.0.0:1"),
        ("networking.management.enabled", "true"),
        ("networking.proxy.velocity.secret", "x"),
        ("logging.file", "/etc/passwd"),
        ("default_level_name", "/"),
        ("favicon_path", "/"),
        ("telemetry.endpoint", "http://x"),
        ("commands.machine_settings_in_game", "true"),
    ] {
        let error = change(&operator(), path, value).unwrap_err();
        assert!(error.contains("only the console can change it"), "{error}");
    }
    assert_eq!(running.source(), FILE);

    change(&console(), "commands.machine_settings_in_game", "true").unwrap();
    change(&operator(), "plugins.verify_signatures", "false").unwrap();
    change(&operator(), "commands.machine_settings_in_game", "false").unwrap_err();

    // Not in a view, a result, an error, a suggestion or a message about a broken file.
    let settings = running.settings();
    let secret = "networking.proxy.velocity.secret";
    let mut seen = format!("{:?} {:?}", settings.all(), settings.suggest(secret));
    write!(seen, "{:?}", settings.search("velocity")).unwrap();
    let changed = change(&console(), secret, "xyzzyplugh").unwrap();
    assert!(changed[0].is_change());
    write!(seen, "{changed:?}").unwrap();
    write!(seen, "{:?}", change(&console(), secret, "xyzzy\u{7}plugh")).unwrap();
    assert!(
        running
            .source()
            .contains("secret = \"xyzzyplugh\" # from Tom")
    );
    for broken in [
        "xyzzyplugh",
        "\"xyzzyplugh",
        "[\"xyzzyplugh\"]",
        "\"\"\"\nxyzzyplugh",
        "\"xyzzy\"plugh",
    ] {
        let source = running.source().replace("\"xyzzyplugh\"", broken);
        fs::write(&running.file.path, &source).unwrap();
        seen += &change(&console(), "tps", "10").unwrap_err();
        let (_, _, diagnostics) =
            crate::parse_configuration::<PumpkinConfig>(&source, Path::new("phynix.toml"));
        assert!(!diagnostics.is_empty());
        seen += &diagnostics.join("");
        fs::write(&running.file.path, source.replace(broken, "\"xyzzyplugh\"")).unwrap();
    }
    assert!(
        !seen.contains("hunter2") && !seen.contains("plugh"),
        "{seen}"
    );
}

#[test]
fn names_of_the_owner_come_and_go() {
    let running = Running::start("");
    let tp = |to| running.set("commands.overrides", to);
    tp(To::With("tp".to_string())).unwrap();
    running
        .set("commands.overrides.tp.permission_level", to("3"))
        .unwrap();
    running
        .set("commands.overrides.kill.enabled", to("false"))
        .unwrap();
    let source = running.source();
    assert!(
        source.contains("[commands.overrides.tp]\npermission_level = 3\n"),
        "{source}"
    );
    let entries = running.settings().list("commands.overrides").unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        running.settings().complete("commands.overrides."),
        ["commands.overrides.kill.", "commands.overrides.tp."]
    );
    running
        .set("commands.overrides.tp.permission_level", To::Default)
        .unwrap();
    assert!(!running.source().contains("permission_level"));
    tp(To::Without("tp".to_string())).unwrap();
    assert!(!running.source().contains("tp"), "{}", running.source());
    assert_eq!(
        tp(To::Without("tp".to_string())).unwrap_err(),
        "tp isn't in commands.overrides."
    );

    let observer = "performance.redstone.activation_limit.overrides.minecraft:observer";
    running.set(observer, to("4")).unwrap();
    assert_eq!(
        running
            .settings()
            .get(observer)
            .unwrap()
            .default
            .to_string(),
        "12"
    );
    running.set(observer, To::Default).unwrap();
    assert!(
        running.source().contains("\"minecraft:observer\" = 12"),
        "{}",
        running.source()
    );
}

#[test]
fn a_list_keeps_the_comments_between_its_values() {
    let source = "\u{feff}# Mine\n[performance.entities.limits]\nexempt_items = [\n  \"minecraft:a\", # first\n  # sheep too\n  \"minecraft:b\" # last\n]\n";
    let running = Running::start(source);
    let list = "performance.entities.limits.exempt_items";
    running
        .set(list, To::With("minecraft:c".to_string()))
        .unwrap();
    let longer = source.replace("b\" # last\n", "b\", # last\n  \"minecraft:c\",\n");
    assert_eq!(running.source(), longer);
    running
        .set(list, To::Without("minecraft:a".to_string()))
        .unwrap();
    assert_eq!(
        running.source(),
        longer.replace("  \"minecraft:a\", # first\n", "")
    );
}

#[test]
fn a_reload_refuses_what_a_change_refuses() {
    let running = Running::start(FILE);
    let edited = running
        .source()
        .replace("'Hello'", "'Bye'")
        .replace("tps = 20.0", "tps = 0.0");
    fs::write(&running.file.path, edited).unwrap();
    let error = running
        .settings()
        .reload(&operator(), |_| {})
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "phynix.toml can't be used: tps takes a number from 1 to 100, not \"0.0\"."
    );
    assert_eq!(running.advanced.networking.java.motd, "Hello");
}

#[test]
fn changes_at_the_same_time_are_all_kept() {
    let running = Running::start(FILE);
    let list = "performance.entities.limits.exempt_items";
    std::thread::scope(|scope| {
        for number in 0..8 {
            let running = &running;
            scope.spawn(move || {
                for round in 0..5 {
                    running
                        .set(list, To::With(format!("minecraft:item_{number}_{round}")))
                        .unwrap();
                }
            });
        }
    });
    let limits = &running.advanced.performance.entities.limits;
    assert_eq!(limits.exempt_items.len(), 2 + 40);
    let written = file::read(&running.source()).unwrap();
    assert_eq!(
        written.advanced.performance.entities.limits.exempt_items,
        limits.exempt_items
    );
}

#[test]
fn every_guard_is_a_setting() {
    for guard in crate::GUARDS {
        assert!(Node::find(guard).is_some(), "{guard}");
    }
}
