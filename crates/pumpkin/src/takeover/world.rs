use std::{
    collections::BTreeMap,
    fs::{self, File, TryLockError},
    io::{self, BufReader, BufWriter, Read},
    path::{Path, PathBuf},
};

use pumpkin_config::{
    PumpkinConfig,
    chunk::{AnvilChunkConfig, ChunkConfig},
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_datafix::file_fixes::{WORLD_LAYOUT_MIGRATION_VERSION, upgrade_world_layout};
use pumpkin_nbt::{
    Nbt,
    compound::NbtCompound,
    deserializer::NbtReadHelperJava,
    nbt_compress::{read_gzip_compound_tag, write_gzip_compound_tag},
    tag::NbtTag,
};
use pumpkin_util::{math::vector2::Vector2, world_seed::Seed};
use pumpkin_world::world_info::uid::UID_FILE;
use pumpkin_world::{
    chunk::{
        ChunkReadingError,
        format::{anvil::AnvilRegion, linear::LinearV2File, pump::PumpFile},
        io::{
            RegionFile,
            converter::{RegionFormat, parse_region_file_name},
        },
    },
    world_info::{
        MAXIMUM_SUPPORTED_WORLD_DATA_VERSION, MINIMUM_SUPPORTED_WORLD_DATA_VERSION,
        data_files::{LOST_AND_FOUND, holds_a_world},
        directory_lock::LOCK_FILE_NAME,
    },
};
use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};

use super::{
    FOLDER, OLD_SETTINGS, PROPERTIES, RECORD, Report, STAGING, failed, names, refuse_broken_link,
    shown,
};

const LEVEL_DAT: &str = "level.dat";
const LEVEL_DAT_BACKUP: &str = "level.dat_old";
const NETHER: &str = "DIM-1";
const END: &str = "DIM1";
const CHUNKS_PER_REGION: usize = 32 * 32;
/// The locations of the chunks and when they were saved.
const ANVIL_HEADER_BYTES: u64 = 8 * CHUNKS_PER_REGION as u64;
/// The first version that Phynix can read.
const FIRST_VERSION: &str = "1.21.11";
/// Room for the files that are not copied as they are.
const SPARE_BYTES: u64 = 64 * 1024 * 1024;
const UNREADABLE_PLAYERS: &str = "unreadable";

pub struct OldWorld {
    pub name: String,
    level: NbtCompound,
    /// The `level.dat` of a Nether and an End with a folder of their own.
    nether_level: Option<NbtCompound>,
    end_level: Option<NbtCompound>,
    files: Vec<OldFile>,
    /// Chunks that nobody can read any more, by their region file in the copy.
    damaged: BTreeMap<PathBuf, Vec<usize>>,
}

struct OldFile {
    from: PathBuf,
    /// Relative to the copy of the world.
    to: PathBuf,
    size: u64,
}

/// The folder in ours that the world gets.
pub fn name<'a>(folder: &Path, level_name: &'a str) -> Result<&'a str, String> {
    let is_ours = |name: &str| {
        [RECORD, STAGING, OLD_SETTINGS, LOCK_FILE_NAME].contains(&name)
            || name.starts_with("before-")
    };
    if folder.join(level_name) == folder.join(FOLDER) {
        return Err(format!(
            "its world is in {FOLDER}, which Phynix needs for itself. Rename the folder and change \
             level-name in {PROPERTIES}"
        ));
    }
    Path::new(level_name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.chars().any(char::is_control) && !is_ours(name))
        .ok_or_else(|| {
            format!(
                "level-name \"{}\" is no name for a world",
                level_name.escape_debug()
            )
        })
}

/// Finds the world of the old server and checks everything that could keep us from reading it.
/// Returns `None` if the server never made one.
pub fn find(
    folder: &Path,
    level_name: &str,
    name: &str,
    report: &mut Report,
) -> Result<Option<OldWorld>, String> {
    let container = container(folder)?;
    let root = container.join(level_name);
    for part in ["", "_nether", "_the_end"] {
        refuse_broken_link(&container.join(format!("{level_name}{part}")))?;
    }
    if !root.join(LEVEL_DAT).exists() {
        if holds_a_world(&root) || root.join(LEVEL_DAT_BACKUP).exists() {
            return Err(format!("{} has no {LEVEL_DAT}", shown(folder, &root)));
        }
        if !report.is_new {
            report.notes.push(format!(
                "There is no world in {}, so a new one is made",
                shown(folder, &root)
            ));
        }
        return Ok(None);
    }
    refuse_running(folder, &root)?;
    let level = read_level(folder, &root)?;

    let mut files = Vec::new();
    list_files(&root, Path::new(""), &mut files)?;
    let mut worlds = vec![shown(folder, &root)];
    let mut separate = |suffix: &str, dimension: &str, name: &str| {
        let separate = container.join(format!("{level_name}{suffix}"));
        let old = separate.join(dimension);
        // A newer server moved it into the main world and left the rest.
        let is_moved = root
            .join("dimensions/minecraft")
            .join(name)
            .join("region")
            .exists();
        if is_moved || !old.join("region").exists() {
            return Ok(None);
        }
        refuse_running(folder, &separate)?;
        let level = separate
            .join(LEVEL_DAT)
            .exists()
            .then(|| read_level(folder, &separate))
            .transpose()?;
        files.retain(|file: &OldFile| !file.to.starts_with(dimension));
        list_files(&old, Path::new(dimension), &mut files)?;
        let uid = separate.join(UID_FILE);
        if uid.is_file() {
            files.push(OldFile {
                from: uid,
                to: Path::new("dimensions/minecraft").join(name).join(UID_FILE),
                size: 0,
            });
        }
        worlds.push(shown(folder, &separate));
        Ok::<_, String>(level)
    };
    let nether_level = separate("_nether", NETHER, "the_nether")?;
    let end_level = separate("_the_end", END, "the_end")?;

    let empty: Vec<_> = files.iter().filter(|file| has_no_chunks(file)).collect();
    if let Some(file) = empty.first() {
        report.notes.push(format!(
            "{} region files are empty or damaged, and their chunks are generated anew, for \
             example {}",
            empty.len(),
            shown(folder, &file.from)
        ));
    }
    let damaged = check_chunks(folder, &files)?;
    let count: usize = damaged.values().map(Vec::len).sum();
    if count > 0 {
        report
            .notes
            .push(format!("{count} damaged chunks are generated anew"));
    }
    report.taken.push(format!(
        "The world ({}), now in {FOLDER}/{name}",
        worlds.join(", ")
    ));
    report_other_worlds(folder, &container, &root, &worlds, report);
    Ok(Some(OldWorld {
        name: name.to_owned(),
        level,
        nether_level,
        end_level,
        files,
        damaged,
    }))
}

/// `settings.world-container` in `bukkit.yml`
fn container(folder: &Path) -> Result<PathBuf, String> {
    let bukkit = super::settings::yaml(folder, "bukkit.yml")?;
    Ok(bukkit["settings"]["world-container"]
        .as_str()
        .map_or_else(|| folder.to_path_buf(), |container| folder.join(container)))
}

impl OldWorld {
    /// What the server reads from its settings, but the old one had in its world.
    pub fn apply(&self, config: &mut PumpkinConfig) {
        // Map and backup programs go on reading the files until the owner wants another format.
        let has = |format: &str| {
            let mut files = self.files.iter();
            files.any(|file| file.to.extension().is_some_and(|end| end == format))
        };
        config.advanced.world.chunk = if has("linear") && !has("mca") {
            ChunkConfig::Linear
        } else {
            ChunkConfig::Anvil(AnvilChunkConfig::of_vanilla())
        };
        let basic = &mut config.basic;
        if let Some(seed) = self
            .level
            .get_compound("WorldGenSettings")
            .and_then(|settings| settings.get_long("seed"))
        {
            basic.seed = Seed(seed as u64);
        }
        basic.hardcore = self
            .level
            .get_compound("difficulty_settings")
            .unwrap_or(&self.level)
            .get_bool("hardcore")
            .unwrap_or_default();
        config.advanced.pvp.enabled = true;
    }

    /// Writes the world to the new folder `target` in the layout that Phynix reads.
    pub fn copy_to(&self, target: &Path, report: &mut Report) -> Result<(), String> {
        self.check_space(target)?;
        self.files.par_iter().try_for_each(|file| {
            let to = target.join(&file.to);
            copy(&file.from, &to).map_err(|error| failed("copy", &file.from, &error))
        })?;
        for (file, chunks) in &self.damaged {
            delete_chunks(&target.join(file), chunks)?;
        }
        // It only moves what is still in an old place.
        upgrade_world_layout(target, 0).map_err(|error| failed("write", target, &error))?;
        self.split_level(target)?;
        use_overworld_clocks(target)?;
        check_players(target, report)?;
        report_unused(target, report);
        Ok(())
    }

    fn check_space(&self, target: &Path) -> Result<(), String> {
        let needed = self.files.iter().map(|file| file.size).sum::<u64>() + SPARE_BYTES;
        let folder = target.parent().unwrap_or(target);
        match free_space(folder) {
            Some(free) if free < needed => Err(format!(
                "the copy of the world needs {} MB, but only {} MB are free",
                needed.div_ceil(1024 * 1024),
                free / (1024 * 1024)
            )),
            _ => Ok(()),
        }
    }

    /// `LevelDatToSavedDataPreparationFix` and the file fixes after it: a newer server has these
    /// parts of `level.dat` in files of their own.
    fn split_level(&self, target: &Path) -> Result<(), String> {
        let level = &self.level;
        let data = target.join("data/minecraft");
        let version = level.get_int("DataVersion").unwrap_or_default();
        if version >= WORLD_LAYOUT_MIGRATION_VERSION {
            return Ok(());
        }
        if let Some(rules) = level.get_compound("game_rules") {
            write_data(&data.join("game_rules.dat"), version, rules.clone())?;
        }
        for (level, name) in [
            (&self.nether_level, "the_nether"),
            (&self.end_level, "the_end"),
        ] {
            if let Some(level) = level {
                keep_rules(level, &target.join("dimensions/minecraft").join(name))?;
            }
        }
        if let Some(settings) = level.get_compound("WorldGenSettings") {
            let settings = renamed(settings, &[("generate_features", "generate_structures")]);
            write_data(&data.join("world_gen_settings.dat"), version, settings)?;
        }
        write_data(
            &data.join("weather.dat"),
            version,
            picked(
                level,
                &[
                    ("clearWeatherTime", "clear_weather_time"),
                    ("rainTime", "rain_time"),
                    ("thunderTime", "thunder_time"),
                    ("raining", "raining"),
                    ("thundering", "thundering"),
                ],
            ),
        )?;
        write_data(
            &data.join("wandering_trader.dat"),
            version,
            picked(
                level,
                &[
                    ("WanderingTraderSpawnDelay", "spawn_delay"),
                    ("WanderingTraderSpawnChance", "spawn_chance"),
                ],
            ),
        )?;
        if let Some(bars) = level.get_compound("CustomBossEvents") {
            write_data(&data.join("custom_boss_events.dat"), version, bars.clone())?;
        }
        if let Some(events) = level.get_list("ScheduledEvents") {
            let events = events.iter().filter_map(NbtTag::extract_compound);
            let events = events.map(|event| NbtTag::Compound(scheduled_event(event)));
            let mut scheduled = NbtCompound::new();
            scheduled.put_list("events", events.collect());
            write_data(&data.join("scheduled_events.dat"), version, scheduled)?;
        }
        if let Some(fight) = self
            .end_level
            .as_ref()
            .unwrap_or(level)
            .get_compound("DragonFight")
        {
            let mut fight = renamed(
                fight,
                &[
                    ("NeedsStateScanning", "needs_state_scanning"),
                    ("DragonKilled", "dragon_killed"),
                    ("PreviouslyKilled", "previously_killed"),
                    ("Dragon", "dragon_uuid"),
                    ("ExitPortalLocation", "exit_portal_location"),
                    ("Gateways", "gateways"),
                ],
            );
            if fight.get_bool("IsRespawning").unwrap_or_default() {
                fight.put_string("respawn_stage", "start".to_owned());
                fight.put_int("respawn_time", 0);
            }
            fight.child_tags.remove("IsRespawning");
            let end = target.join("dimensions/minecraft/the_end/data/minecraft");
            write_data(&end.join("ender_dragon_fight.dat"), version, fight)?;
        }
        // What plugins have stored on the worlds.
        for (dimension, level) in [
            ("overworld", Some(level)),
            ("the_nether", self.nether_level.as_ref()),
            ("the_end", self.end_level.as_ref()),
        ] {
            if let Some(values) = level.and_then(|level| level.get_compound("BukkitValues")) {
                let data = target
                    .join("dimensions/minecraft")
                    .join(dimension)
                    .join("data");
                let file = data.join("paper/persistent_data_container.dat");
                write_data(&file, version, values.clone())?;
            }
        }
        Ok(())
    }
}

/// Gives a dimension the game rules and the difficulty that it had as a world of its own.
fn keep_rules(level: &NbtCompound, dimension: &Path) -> Result<(), String> {
    let version = level.get_int("DataVersion").unwrap_or_default();
    let Some(rules) = level.get_compound("game_rules") else {
        return Ok(());
    };
    let rules_file = dimension.join("data/minecraft/game_rules.dat");
    write_data(&rules_file, version, rules.clone())?;

    let difficulty = match level.get_byte("Difficulty") {
        Some(0) => "peaceful",
        Some(1) => "easy",
        Some(3) => "hard",
        _ => "normal",
    };
    let mut settings = NbtCompound::new();
    settings.put_string("difficulty", difficulty.to_owned());
    let locked = level.get_bool("DifficultyLocked").unwrap_or_default();
    settings.put_bool("locked", locked);
    let mut data = NbtCompound::new();
    data.put_compound("difficulty_settings", settings);
    // The server only reads the rules above if this file is there too.
    write_data(
        &dimension.join("data/pumpkin/difficulty.dat"),
        version,
        data,
    )
}

fn renamed(tag: &NbtCompound, names: &[(&str, &str)]) -> NbtCompound {
    let mut tag = tag.clone();
    for (old, new) in names {
        if let Some(value) = tag.child_tags.remove(*old) {
            tag.put(new, value);
        }
    }
    tag
}

fn scheduled_event(event: &NbtCompound) -> NbtCompound {
    let mut event = renamed(
        event,
        &[
            ("Name", "id"),
            ("TriggerTime", "trigger_time"),
            ("Callback", "callback"),
        ],
    );
    if let Some(callback) = event.get_compound("callback") {
        let callback = renamed(callback, &[("Type", "type"), ("Name", "id")]);
        event.put_compound("callback", callback);
    }
    event
}

fn picked(tag: &NbtCompound, names: &[(&str, &str)]) -> NbtCompound {
    let mut picked = NbtCompound::new();
    for (old, new) in names {
        if let Some(value) = tag.get(old) {
            picked.put(new, value.clone());
        }
    }
    picked
}

fn write_data(path: &Path, version: i32, data: NbtCompound) -> Result<(), String> {
    let mut root = NbtCompound::new();
    root.put_int("DataVersion", version);
    root.put_compound("data", data);
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| File::create(path))
        .map_err(|error| failed("write", path, &error))
        .and_then(|file| {
            write_gzip_compound_tag(root, BufWriter::new(file))
                .map_err(|error| format!("can't write {}: {error}", path.display()))
        })
}

fn read_nbt(path: &Path) -> Option<NbtCompound> {
    read_gzip_compound_tag(BufReader::new(File::open(path).ok()?)).ok()
}

const fn is_supported(version: i32) -> bool {
    version >= MINIMUM_SUPPORTED_WORLD_DATA_VERSION
        && version <= MAXIMUM_SUPPORTED_WORLD_DATA_VERSION
}

fn read_level(folder: &Path, world: &Path) -> Result<NbtCompound, String> {
    let path = world.join(LEVEL_DAT);
    let Some(NbtTag::Compound(level)) =
        read_nbt(&path).and_then(|mut root| root.child_tags.remove("Data"))
    else {
        return Err(format!("{} is damaged", shown(folder, &path)));
    };
    let version = level.get_int("DataVersion").unwrap_or_default();
    if is_supported(version) {
        return Ok(level);
    }
    let name = level
        .get_compound("Version")
        .and_then(|version| version.get_string("Name"))
        .map_or_else(
            || format!("an unknown version ({version})"),
            |name| format!("Minecraft {name}"),
        );
    Err(format!(
        "{} was saved by {name}. Phynix can read worlds of {FIRST_VERSION} up to \
         {CURRENT_MC_VERSION}, so open it with a server of such a version first",
        shown(folder, world)
    ))
}

fn list_files(from: &Path, to: &Path, files: &mut Vec<OldFile>) -> Result<(), String> {
    /// Deeper than any world. A link can lead back to a folder above it.
    const MAX_DEPTH: usize = 32;
    if to.components().count() > MAX_DEPTH {
        return Err(format!("{} never ends", from.display()));
    }
    let entries = fs::read_dir(from).map_err(|error| failed("read", from, &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| failed("read", from, &error))?;
        if entry.file_name() == LOST_AND_FOUND {
            continue;
        }
        let path = entry.path();
        let to = to.join(entry.file_name());
        let metadata = fs::metadata(&path).map_err(|error| failed("read", &path, &error))?;
        if metadata.is_dir() {
            list_files(&path, &to, files)?;
        } else if metadata.is_file() && entry.file_name() != LOCK_FILE_NAME {
            files.push(OldFile {
                from: path,
                to,
                size: metadata.len(),
            });
        }
    }
    Ok(())
}

/// The copy gets the rights of a new file, so that a file nobody may write stays usable.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    io::copy(&mut File::open(from)?, &mut File::create(to)?)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    Readable,
    Unsupported,
    Damaged,
}

/// A chunk keeps the version that saved it last, however new the world is.
fn check_chunks(folder: &Path, files: &[OldFile]) -> Result<BTreeMap<PathBuf, Vec<usize>>, String> {
    let checked: Vec<_> = files
        .par_iter()
        .filter_map(|file| {
            let parent = file.to.parent()?.file_name()?;
            if parent != "region" && parent != "entities" {
                return None;
            }
            let (region, format) = parse_region_file_name(file.to.file_name()?.to_str()?)?;
            let states = match format {
                RegionFormat::Anvil => check_region::<AnvilRegion>(&file.from, region),
                RegionFormat::Linear => check_region::<LinearV2File>(&file.from, region),
                RegionFormat::Pump => check_region::<PumpFile>(&file.from, region),
            };
            Some(states.map(|states| (file, states)))
        })
        .collect::<Result<_, String>>()?;

    let total: usize = checked.iter().map(|(_, states)| states.len()).sum();
    let with = |wanted: ChunkState| {
        checked.iter().flat_map(move |(file, states)| {
            states
                .iter()
                .filter(move |(_, state)| *state == wanted)
                .map(move |(index, _)| (*file, *index))
        })
    };
    if let Some((file, _)) = with(ChunkState::Unsupported).next() {
        return Err(format!(
            "{} of {total} chunks were not saved by a version from {FIRST_VERSION} to \
             {CURRENT_MC_VERSION}, for example in {}. Start the old server once with \
             --forceUpgrade, then they are",
            with(ChunkState::Unsupported).count(),
            shown(folder, &file.from)
        ));
    }
    let mut damaged = BTreeMap::<PathBuf, Vec<usize>>::new();
    for (file, index) in with(ChunkState::Damaged) {
        damaged.entry(file.to.clone()).or_default().push(index);
    }
    Ok(damaged)
}

/// The table of an anvil file, which says where each chunk is.
fn anvil_locations(path: &Path) -> io::Result<Vec<u8>> {
    let mut table = Vec::new();
    File::open(path)?
        .take(4 * CHUNKS_PER_REGION as u64)
        .read_to_end(&mut table)?;
    Ok(table)
}

fn has_no_chunks(file: &OldFile) -> bool {
    file.from.extension().is_some_and(|end| end == "mca")
        && (file.size < ANVIL_HEADER_BYTES
            || file.size > ANVIL_HEADER_BYTES
                && anvil_locations(&file.from)
                    .is_ok_and(|table| table.iter().all(|&byte| byte == 0)))
}

fn check_region<R: RegionFile>(
    path: &Path,
    region: Vector2<i32>,
) -> Result<Vec<(usize, ChunkState)>, String> {
    let file = R::open(path, region).map_err(|error| match error {
        ChunkReadingError::IoError(error) => failed("read", path, &error),
        error => format!("{} is damaged ({error})", path.display()),
    })?;
    let table = if path.extension().is_some_and(|end| end == "mca") {
        anvil_locations(path).map_err(|error| failed("read", path, &error))?
    } else {
        Vec::new()
    };
    // Opening the file leaves out chunks that would be behind its end.
    let is_listed = |index: usize| {
        table
            .get(4 * index..4 * index + 4)
            .is_some_and(|location| location != [0; 4])
    };
    Ok((0..CHUNKS_PER_REGION)
        .into_par_iter()
        .filter_map(|index| {
            let state = match file.read_chunk(index).map(|raw| raw.map(R::decode_chunk)) {
                Ok(None) if is_listed(index) => ChunkState::Damaged,
                Ok(None) => return None,
                Ok(Some(Ok(chunk))) => chunk_state(&chunk),
                Ok(Some(Err(_))) | Err(_) => ChunkState::Damaged,
            };
            Some((index, state))
        })
        .collect())
}

fn chunk_state(chunk: &[u8]) -> ChunkState {
    /// The start of an int tag with that name.
    const VERSION_TAG: &[u8] = b"\x03\x00\x0bDataVersion";
    if chunk.first() != Some(&0x0a) {
        // Our own format has its version checked when it is read.
        return if chunk.starts_with(b"PCHK") {
            ChunkState::Readable
        } else {
            ChunkState::Damaged
        };
    }
    let first = chunk
        .windows(VERSION_TAG.len())
        .position(|window| window == VERSION_TAG)
        .and_then(|start| chunk.get(start + VERSION_TAG.len()..)?.first_chunk())
        .map(|version| i32::from_be_bytes(*version));
    if first.is_some_and(is_supported) {
        return ChunkState::Readable;
    }
    // It could have been the tag of something inside the chunk.
    match Nbt::read(&mut NbtReadHelperJava::new(io::Cursor::new(chunk))) {
        Ok(root) if root.get_int("DataVersion").is_some_and(is_supported) => ChunkState::Readable,
        Ok(_) => ChunkState::Unsupported,
        Err(_) => ChunkState::Damaged,
    }
}

fn delete_chunks(path: &Path, chunks: &[usize]) -> Result<(), String> {
    fn delete<R: RegionFile>(
        path: &Path,
        region: Vector2<i32>,
        chunks: &[usize],
    ) -> io::Result<()> {
        let mut file = R::open(path, region).map_err(io::Error::other)?;
        for &index in chunks {
            file.delete_chunk(index)?;
        }
        file.flush(true)
    }
    let Some((region, format)) = path
        .file_name()
        .and_then(|name| parse_region_file_name(name.to_str()?))
    else {
        return Ok(());
    };
    match format {
        RegionFormat::Anvil => delete::<AnvilRegion>(path, region, chunks),
        RegionFormat::Linear => delete::<LinearV2File>(path, region, chunks),
        RegionFormat::Pump => delete::<PumpFile>(path, region, chunks),
    }
    .map_err(|error| failed("write", path, &error))
}

/// The old server kept the time in the folder of the overworld. The file of the whole world is
/// there too, but it stays at the beginning of time.
fn use_overworld_clocks(target: &Path) -> Result<(), String> {
    let clocks = target.join("dimensions/minecraft/overworld/data/minecraft/world_clocks.dat");
    if !clocks.exists() {
        return Ok(());
    }
    copy(&clocks, &target.join("data/minecraft/world_clocks.dat"))
        .map_err(|error| failed("copy", &clocks, &error))
}

/// Players who were not here for long have data that is older than the world. Reading it like new
/// data would lose their things without a word, so it is set aside.
fn check_players(target: &Path, report: &mut Report) -> Result<(), String> {
    let folder = target.join("players/data");
    let is_readable = |file: &Path| {
        read_nbt(file).is_some_and(|player| player.get_int("DataVersion").is_some_and(is_supported))
    };
    let mut set_aside = 0;
    let mut restored = 0;
    for name in names(&folder) {
        let file = folder.join(&name);
        if Path::new(&name).extension().is_none_or(|end| end != "dat") || is_readable(&file) {
            continue;
        }
        let aside = target.join("players").join(UNREADABLE_PLAYERS);
        fs::create_dir_all(&aside)
            .and_then(|()| fs::rename(&file, aside.join(&name)))
            .map_err(|error| failed("move", &file, &error))?;
        let backup = folder.join(format!("{name}_old"));
        if is_readable(&backup) {
            copy(&backup, &file).map_err(|error| failed("copy", &backup, &error))?;
            restored += 1;
        } else {
            set_aside += 1;
        }
    }
    if restored > 0 {
        report.notes.push(format!(
            "{restored} players have what they had one save earlier, because the last one is damaged"
        ));
    }
    if set_aside > 0 {
        report.notes.push(format!(
            "{set_aside} players start anew: their data is damaged or was saved before \
             {FIRST_VERSION}. It is in players/{UNREADABLE_PLAYERS} of the new world"
        ));
    }
    Ok(())
}

/// What is in the copy, but Phynix does not use.
fn report_unused(target: &Path, report: &mut Report) {
    let worlds: Vec<_> = names(&target.join("dimensions/minecraft"))
        .into_iter()
        .filter(|name| !["overworld", "the_nether", "the_end"].contains(&name.as_str()))
        .collect();
    if !worlds.is_empty() {
        report.notes.push(format!(
            "These worlds were not taken over: {}",
            worlds.join(", ")
        ));
    }
}

fn report_other_worlds(
    folder: &Path,
    container: &Path,
    root: &Path,
    taken: &[String],
    report: &mut Report,
) {
    let worlds: Vec<_> = names(container)
        .into_iter()
        .map(|name| container.join(name))
        .filter(|world| world != root && world.join(LEVEL_DAT).exists())
        .map(|world| shown(folder, &world))
        .filter(|world| !taken.contains(world))
        .collect();
    if !worlds.is_empty() {
        report.notes.push(format!(
            "These worlds were not taken over: {}",
            worlds.join(", ")
        ));
    }
}

/// Copying a world that a server still writes would give a broken copy. Java locks the file in a
/// way that [`File::try_lock`] doesn't see.
pub fn refuse_running(folder: &Path, world: &Path) -> Result<(), String> {
    let Ok(file) = File::open(world.join(LOCK_FILE_NAME)) else {
        return Ok(());
    };
    if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) || is_locked_by_java(&file) {
        return Err(format!(
            "{} is in use. Stop its server first",
            shown(folder, world)
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn is_locked_by_java(file: &File) -> bool {
    use std::os::fd::AsRawFd;

    // SAFETY: the kernel only fills in the structure, for which zeros are valid.
    unsafe {
        let mut lock: libc::flock = std::mem::zeroed();
        lock.l_type = libc::F_WRLCK as _;
        libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut lock) == 0
            && i32::from(lock.l_type) != libc::F_UNLCK
    }
}

#[cfg(not(target_os = "linux"))]
const fn is_locked_by_java(_file: &File) -> bool {
    false
}

/// Where this is unknown, the copy itself finds out.
#[cfg(target_os = "linux")]
fn free_space(folder: &Path) -> Option<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: the path ends with a zero, and zeros are valid for the structure.
    let (result, space) = unsafe {
        let mut space: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(folder.as_ptr(), &raw mut space), space)
    };
    (result == 0).then(|| space.f_bavail * space.f_frsize)
}

#[cfg(not(target_os = "linux"))]
const fn free_space(_folder: &Path) -> Option<u64> {
    None
}
