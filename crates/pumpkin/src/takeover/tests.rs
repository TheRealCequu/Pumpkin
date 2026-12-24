use std::{fs, path::Path};

use pumpkin_config::{LoadConfiguration, PumpkinConfig, chunk::ChunkConfig};
use pumpkin_nbt::{compound::NbtCompound, nbt_compress::write_gzip_compound_tag_to_bytes};
use pumpkin_util::{Difficulty, world_seed::Seed};
use pumpkin_world::world_info::{LevelData, WorldRules};
use tempfile::{TempDir, tempdir};

use super::{RECORD, STAGING, run};

const PLAYER: &str = "4b94bf2e-50a0-3844-9e30-ef8ab8d7544b";

fn write(folder: &Path, file: &str, content: impl AsRef<[u8]>) {
    let path = folder.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn read(folder: &Path, file: &str) -> String {
    fs::read_to_string(folder.join(file)).unwrap()
}

fn old_server(properties: &str) -> TempDir {
    let folder = tempdir().unwrap();
    write(folder.path(), "server.properties", properties);
    folder
}

fn level_data(version: i32) -> NbtCompound {
    let mut data = NbtCompound::new();
    data.put_int("DataVersion", version);
    data.put_int("version", 19133);
    let mut settings = NbtCompound::new();
    settings.put_long("seed", 42);
    data.put_compound("WorldGenSettings", settings);
    let mut values = NbtCompound::new();
    values.put_int("shop:owner", 1);
    data.put_compound("BukkitValues", values);
    data
}

fn packed(data: NbtCompound) -> Vec<u8> {
    let mut root = NbtCompound::new();
    root.put_compound("Data", data);
    write_gzip_compound_tag_to_bytes(root).unwrap()
}

fn level(version: i32) -> Vec<u8> {
    packed(level_data(version))
}

/// Of a Nether that was a world of its own, with rules of its own.
fn nether_level() -> Vec<u8> {
    let mut rules = NbtCompound::new();
    rules.put_bool("minecraft:keep_inventory", true);
    let mut data = level_data(4671);
    data.put_byte("Difficulty", 3);
    data.put_bool("DifficultyLocked", true);
    data.put_compound("game_rules", rules);
    packed(data)
}

fn refusal(folder: &TempDir) -> String {
    let error = run(folder.path(), false).err().unwrap();
    assert!(!folder.path().join("phynix.toml").exists());
    assert!(!folder.path().join("phynix").exists());
    error
}

#[test]
fn reads_settings_like_java() {
    let folder = old_server(
        "# comment\r\n white-list = TRUE\r\nonline-mode:true\r\nmotd=\\u00a7aA\\: \\\r\n   b\\\\\r\n\
         max-players 7\r\nserver-port=25570\r\nnetwork-compression-threshold=-1\r\n\
         enable-rcon=true\r\nrcon.password=topsecret\r\n",
    );
    let report = run(folder.path(), false).unwrap().unwrap();
    let config = PumpkinConfig::load(folder.path()).unwrap();
    let java = &config.advanced.networking.java;
    assert!(config.basic.white_list);
    assert_eq!(java.motd, "\u{a7}aA: b\\");
    assert_eq!(java.max_players, 7);
    assert_eq!(java.address.port(), 25570);
    assert!(!java.compression.enabled);
    assert!(report.notes.iter().any(|line| line.contains("enable-rcon")));
    let record = read(folder.path(), "phynix/taken-over.txt");
    assert!(!record.contains("topsecret"));
}

#[test]
fn takes_over_lists_with_vanilla_dates() {
    let folder = old_server("online-mode=true\nwhite-list=false");
    write(
        folder.path(),
        "ops.json",
        format!(r#"[{{"uuid":"{PLAYER}","name":"Op","level":2,"bypassesPlayerLimit":true}}]"#),
    );
    write(
        folder.path(),
        "usercache.json",
        format!(
            r#"[{{"uuid":"{PLAYER}","name":"Griefer","expiresOn":"2099-01-01 00:00:00 +0000"}}]"#
        ),
    );
    write(
        folder.path(),
        "banned-players.json",
        r#"[{"name":"griefer","created":"2024-01-01 10:00:00 +0200","expires":"2099-01-01 00:00:00 +0000","reason":"x"},
            {"uuid":"10920508-d5d8-3eed-93d2-92f193afe7d7","name":"Over","expires":"2020-01-01 00:00:00 +0000"}]"#,
    );
    write(
        folder.path(),
        "banned-ips.json",
        r#"[{"ip":"203.0.113.9"}]"#,
    );
    run(folder.path(), false).unwrap().unwrap();

    let ops: pumpkin_core::data::op::OperatorConfig =
        serde_json::from_str(&read(folder.path(), "data/ops.json")).unwrap();
    assert_eq!(ops.ops[0].level as u8, 2);
    assert!(ops.ops[0].bypasses_player_limit);
    let bans: pumpkin_core::data::banned_player::BannedPlayerList =
        serde_json::from_str(&read(folder.path(), "data/banned-players.json")).unwrap();
    assert_eq!(bans.banned_players.len(), 1);
    assert_eq!(bans.banned_players[0].uuid.to_string(), PLAYER);
    assert_eq!(
        bans.banned_players[0].created.unix_timestamp(),
        1_704_096_000
    );
    assert_eq!(
        bans.banned_players[0].expires.unwrap().unix_timestamp(),
        4_070_908_800
    );
    let ips: pumpkin_core::data::banned_ip::BannedIpList =
        serde_json::from_str(&read(folder.path(), "data/banned-ips.json")).unwrap();
    assert!(ips.banned_ips[0].expires.is_none());
}

#[test]
fn refuses_what_would_open_the_server() {
    for (properties, file, content) in [
        ("white-list=yes", "x", ""),
        ("online-mode=true", "whitelist.json", ""),
        ("online-mode=true", "banned-players.json", "[{"),
        (
            "online-mode=true",
            "banned-players.json",
            r#"[{"name":"Nobody"}]"#,
        ),
        (
            "online-mode=true",
            "banned-ips.json",
            r#"[{"ip":"nowhere"}]"#,
        ),
        ("online-mode=false", "mods/a.jar", ""),
        (
            "online-mode=false",
            "spigot.yml",
            "settings:\n  bungeecord: yes\n",
        ),
        (
            "online-mode=false",
            "spigot.yml",
            "settings:\n\tbungeecord: true\n",
        ),
        (
            "online-mode=false",
            "config/paper-global.yml",
            "proxies:\n  velocity:\n    enabled: true\n    secret: ''\n",
        ),
        (
            "online-mode=false",
            "config/paper-global.yml",
            "proxies:\n  velocity:\n",
        ),
        ("online-mode=false", "spigot.yml", "\0\0\0"),
        ("online-mode=true\nlevel-name=phynix", "x", ""),
        ("online-mode=true", "world/level.dat", "not a world"),
        ("online-mode=true", "world/region/r.0.0.mca", ""),
    ] {
        let folder = old_server(properties);
        write(folder.path(), file, content);
        refusal(&folder);
    }
    let folder = old_server("online-mode=true");
    write(folder.path(), "world/level.dat", level(4440));
    assert!(refusal(&folder).contains("1.21.11"));

    let folder = tempdir().unwrap();
    write(folder.path(), "whitelist.json", "[]");
    refusal(&folder);

    // For example a disk that is not mounted.
    #[cfg(unix)]
    for link in ["banned-players.json", "config", "world"] {
        let folder = old_server("online-mode=false");
        std::os::unix::fs::symlink("/missing/elsewhere", folder.path().join(link)).unwrap();
        refusal(&folder);
    }
}

#[test]
fn says_that_the_program_is_in_the_way() {
    let folder = old_server("online-mode=true");
    write(folder.path(), "phynix", "program");
    let error = run(folder.path(), false).err().unwrap();
    assert!(error.contains("rename it"), "{error}");
    assert_eq!(read(folder.path(), "phynix"), "program");
}

#[test]
fn takes_over_forwarding_with_its_secret() {
    let folder = old_server("online-mode=false");
    write(
        folder.path(),
        "config/paper-global.yml",
        "proxies:\n  velocity: {enabled: true, secret: hidden, online-mode: false}\n",
    );
    run(folder.path(), false).unwrap().unwrap();
    let networking = PumpkinConfig::load(folder.path())
        .unwrap()
        .advanced
        .networking;
    assert!(!networking.java.encryption);
    let proxy = networking.proxy;
    assert!(proxy.enabled && proxy.velocity.enabled);
    assert_eq!(proxy.velocity.secret, "hidden");
    assert!(!proxy.online_mode);
    assert!(!read(folder.path(), "phynix/taken-over.txt").contains("hidden"));
    let copy = "phynix/old-settings/config/paper-global.yml";
    assert!(read(folder.path(), copy).contains("hidden"));

    let folder = old_server("online-mode=false");
    write(
        folder.path(),
        "spigot.yml",
        "settings:\n  bungeecord: true\n",
    );
    write(
        folder.path(),
        "plugins/BungeeGuard/config.yml",
        "allowed-tokens:\n- token\n",
    );
    run(folder.path(), false).unwrap().unwrap();
    let proxy = PumpkinConfig::load(folder.path())
        .unwrap()
        .advanced
        .networking
        .proxy;
    assert!(proxy.enabled && proxy.bungeecord.enabled);
    assert_eq!(proxy.bungeecord.secret, "token");
    assert!(proxy.online_mode);
}

fn old_world() -> TempDir {
    let folder = old_server("online-mode=true\nlevel-name=lobby");
    write(folder.path(), "lobby/level.dat", level(4671));
    write(folder.path(), "lobby/stats/a.json", "stats");
    write(folder.path(), "lobby/lost+found/x", "");
    write(folder.path(), "lobby_nether/level.dat", nether_level());
    write(folder.path(), "lobby_nether/DIM-1/region/x", "nether");
    write(folder.path(), "lobby_nether/uid.dat", "id of the nether");
    write(folder.path(), "other/level.dat", level(4671));
    folder
}

#[test]
fn copies_the_world_and_leaves_the_old_one() {
    let folder = old_world();
    let report = run(folder.path(), false).unwrap().unwrap();
    assert!(!folder.path().join("phynix/lobby/lost+found").exists());
    let config = PumpkinConfig::load(folder.path()).unwrap();
    assert_eq!(config.basic.default_level_name, "phynix/lobby");
    assert_eq!(config.basic.seed.0, 42);
    assert!(matches!(config.advanced.world.chunk, ChunkConfig::Anvil(_)));
    for (file, content) in [
        ("lobby/stats/a.json", "stats"),
        ("phynix/lobby/players/stats/a.json", "stats"),
        ("lobby_nether/DIM-1/region/x", "nether"),
        (
            "phynix/lobby/dimensions/minecraft/the_nether/region/x",
            "nether",
        ),
        (
            "phynix/lobby/dimensions/minecraft/the_nether/uid.dat",
            "id of the nether",
        ),
    ] {
        assert_eq!(read(folder.path(), file), content);
    }
    for dimension in ["overworld", "the_nether"] {
        let folder = folder.path().join("phynix/lobby/dimensions/minecraft");
        let values = folder
            .join(dimension)
            .join("data/paper/persistent_data_container.dat");
        assert!(values.exists(), "what plugins stored on {dimension}");
    }
    let overworld = LevelData::default(Seed(42));
    let nether = folder
        .path()
        .join("phynix/lobby/dimensions/minecraft/the_nether");
    let rules = WorldRules::read(&overworld, "minecraft:the_nether", &nether);
    assert!(rules.game_rules.keep_inventory);
    assert_eq!(rules.difficulty, Difficulty::Hard);
    assert!(rules.difficulty_locked);
    assert!(
        report
            .notes
            .contains(&"These worlds were not taken over: other".to_owned())
    );

    // Later starts leave everything alone, also the one that was asked to do it again.
    write(folder.path(), "phynix/lobby/new", "new");
    assert!(run(folder.path(), false).unwrap().is_none());
    assert!(run(folder.path(), true).is_err());
    fs::remove_file(folder.path().join("phynix").join(RECORD)).unwrap();
    assert!(run(folder.path(), false).unwrap().is_none());
    assert!(run(folder.path(), true).unwrap().is_some());
    assert!(!folder.path().join("phynix/lobby/new").exists());
    let backup = super::names(&folder.path().join("phynix"))
        .into_iter()
        .find(|name| name.starts_with("before-"))
        .unwrap();
    assert_eq!(
        read(folder.path(), &format!("phynix/{backup}/lobby/new")),
        "new"
    );
}

#[test]
fn ends_or_repeats_what_a_crash_left() {
    let folder = old_world();
    run(folder.path(), false).unwrap().unwrap();
    let home = folder.path().join("phynix");
    let staging = home.join(STAGING);

    // As if the power went after the first move.
    fs::create_dir(&staging).unwrap();
    fs::rename(home.join(RECORD), staging.join(RECORD)).unwrap();
    fs::rename(
        folder.path().join("phynix.toml"),
        staging.join("phynix.toml"),
    )
    .unwrap();
    assert!(run(folder.path(), false).unwrap().is_none());
    assert!(home.join("lobby/level.dat").exists());
    assert!(folder.path().join("phynix.toml").exists());
    assert!(!staging.exists());

    // And before everything was prepared.
    let folder = old_world();
    write(folder.path(), "phynix/.takeover/world/half", "");
    run(folder.path(), false).unwrap().unwrap();
    assert!(!folder.path().join("phynix/lobby/half").exists());
}

#[test]
fn tells_a_new_folder_of_a_panel_from_an_old_server() {
    for (file, is_old) in [("server.jar", false), ("ops.json", true)] {
        let folder = old_server("server-port=25570");
        write(folder.path(), file, "[]");
        run(folder.path(), false).unwrap().unwrap();
        let config = PumpkinConfig::load(folder.path()).unwrap();
        assert_eq!(config.basic.white_list, is_old);
        assert_eq!(config.basic.default_level_name, "phynix/world");
    }
}

#[test]
fn knows_the_settings_that_java_plugins_need() {
    let folder = tempdir().unwrap();
    write(folder.path(), "config/paper-global.yml", "");
    refusal(&folder);
    write(folder.path(), "data/ops.json", "[]");
    assert!(run(folder.path(), false).unwrap().is_none());
}

#[test]
fn reports_chunks_that_were_cut_off() {
    let folder = old_world();
    let mut region = vec![0; 3 * 4096];
    region[3] = 1;
    region[2] = 2;
    region[7] = 1;
    region[5] = 200;
    write(folder.path(), "lobby/region/r.0.0.mca", region);
    write(folder.path(), "lobby/region/r.0.1.mca", "");
    let notes = run(folder.path(), false).unwrap().unwrap().notes.join("\n");
    assert!(notes.contains("2 damaged chunks"), "{notes}");
    assert!(notes.contains("1 region files are empty"), "{notes}");
}

#[test]
fn leaves_other_folders_alone() {
    let folder = tempdir().unwrap();
    assert!(run(folder.path(), false).unwrap().is_none());
    assert!(run(folder.path(), true).is_err());
    let folder = old_server("online-mode=nonsense");
    write(
        folder.path(),
        "phynix.toml",
        "default_level_name = \"world\"",
    );
    assert!(run(folder.path(), false).unwrap().is_none());
    // Its bans would be missing without a word.
    write(folder.path(), "banned-players.json", "[]");
    assert!(run(folder.path(), false).unwrap().unwrap().taken.is_empty());
    fs::write(folder.path().join("phynix.toml"), "\n").unwrap();
    assert!(run(folder.path(), false).is_err());
}
