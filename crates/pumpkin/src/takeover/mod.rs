//! Takes over the settings, lists and worlds of the server that ran in this folder before.
//!
//! The old files are only read here. Everything is prepared in a folder of its own and moved into place
//! once it is complete. The record that says so is written before the first move, so that a start
//! after a crash either begins anew or ends what was begun.

mod lists;
mod settings;
#[cfg(test)]
mod tests;
mod world;

use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use pumpkin_world::world_info::directory_lock::{DirectoryLock, LOCK_FILE_NAME};

/// Holds what the takeover brought into the folder: the worlds and its record.
const FOLDER: &str = "phynix";
const STAGING: &str = ".takeover";
/// What was taken over. While it is in the staging folder, parts can still have to be moved.
const RECORD: &str = "taken-over.txt";
const CONFIG: &str = "phynix.toml";
const OLD_CONFIG: &str = "pumpkin.toml";
const PROPERTIES: &str = "server.properties";
const DATA: &str = "data";

/// Files that a server with a `server.properties` writes.
const OLD_SERVER_FILES: [&str; 8] = [
    "usercache.json",
    "bukkit.yml",
    "whitelist.json",
    "ops.json",
    "banned-players.json",
    "banned-ips.json",
    "spigot.yml",
    "config/paper-global.yml",
];

/// Java plugins make the server write these too. It uses the old ones where they are and brings
/// them up to date, so the takeover keeps a copy.
const PLUGIN_SETTINGS: [&str; 6] = [
    "bukkit.yml",
    "spigot.yml",
    "commands.yml",
    "paper.yml",
    "config/paper-global.yml",
    "config/paper-world-defaults.yml",
];
const OLD_SETTINGS: &str = "old-settings";

/// More than any of the text files that a server writes itself.
const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;

/// What an owner has to know about a takeover.
#[derive(Default)]
pub struct Report {
    /// There was no old server, only its settings.
    pub is_new: bool,
    pub taken: Vec<String>,
    pub notes: Vec<String>,
}

/// Runs the takeover if this is the first start in the folder of another server, or if `again`
/// asks for it in a folder that has settings already.
///
/// An error is a sentence for the owner, and the server must not start then.
pub fn run(folder: &Path, again: bool) -> Result<Option<Report>, String> {
    let home = folder.join(FOLDER);
    let staging = home.join(STAGING);
    if staging.join(RECORD).exists() {
        let _lock = lock(&home)?;
        move_into_place(folder)?;
        return Ok(None);
    }

    if staging.exists() {
        let _lock = lock(&home)?;
        remove_folder(&staging)?;
    }

    let config = read_text(&folder.join(CONFIG))?.unwrap_or_default();
    let has_config = !config.trim().is_empty() || is_there(&folder.join(OLD_CONFIG));
    if home.join(RECORD).exists() {
        if has_config && !again {
            return Ok(None);
        }
        return Err(format!(
            "{} The old server was already taken over. Delete {FOLDER}/{RECORD} to do it again.",
            if has_config {
                String::new()
            } else {
                format!("{CONFIG} is missing. Put it back.")
            }
        )
        .trim_start()
        .to_owned());
    }
    let has_lists = lists::FILES
        .iter()
        .any(|file| is_there(&folder.join(DATA).join(file)));
    if has_config && !again {
        let has_old_lists = lists::FILES.iter().any(|file| is_there(&folder.join(file)));
        return Ok((has_old_lists && !has_lists).then(|| Report {
            notes: vec![format!(
                "The lists of the old server are not used, because there is a {CONFIG}. Start with \
                 --take-over to take over the old server"
            )],
            ..Default::default()
        }));
    }
    if !is_there(&folder.join(PROPERTIES)) {
        if let Some(file) = OLD_SERVER_FILES.iter().find(|file| {
            is_there(&folder.join(file)) && !(has_lists && PLUGIN_SETTINGS.contains(file))
        }) {
            return Err(format!(
                "Can't take over the old server: there is {file}, but no {PROPERTIES}, so nobody \
                 knows who may join"
            ));
        }
        return if again {
            Err(format!("There is no {PROPERTIES} to take over"))
        } else {
            Ok(None)
        };
    }
    if !again && has_lists {
        return Err(format!(
            "{CONFIG} is missing, but Phynix has lists in {DATA}. Put {CONFIG} back, or start with \
             --take-over to use the files of the old server"
        ));
    }

    let (report, _locks) = refuse_own_server(folder, &config)
        .and_then(|()| prepare(folder))
        .map_err(|error| format!("Can't take over the old server: {error}. Nothing was changed"))?;
    move_into_place(folder)?;
    Ok(Some(report))
}

/// A server of ours that still runs would write its lists over the new ones.
fn refuse_own_server(folder: &Path, config: &str) -> Result<(), String> {
    let config: toml::Table = toml::from_str(config).map_err(|_| format!("{CONFIG} is damaged"))?;
    let world = config
        .get("default_level_name")
        .and_then(toml::Value::as_str)
        .unwrap_or("world");
    world::refuse_running(folder, &folder.join(world))
}

/// Whether the folder only has the settings that a panel writes before the first start.
fn is_new(folder: &Path) -> bool {
    !OLD_SERVER_FILES
        .iter()
        .any(|file| is_there(&folder.join(file)))
        && !names(folder)
            .iter()
            .any(|name| is_there(&folder.join(name).join("level.dat")))
}

/// Writes everything to the staging folder and ends with the record.
fn prepare(folder: &Path) -> Result<(Report, Vec<DirectoryLock>), String> {
    let home = folder.join(FOLDER);
    if is_there(&home) && !home.is_dir() {
        return Err(format!(
            "{FOLDER} is no folder, but Phynix needs a folder with that name. If it is the program, \
             rename it to phynix-server, or delete it if there is a phynix-server already. Then \
             change the start command too"
        ));
    }

    let mut report = Report {
        is_new: is_new(folder),
        ..Default::default()
    };
    let mut settings = settings::read(folder, &mut report)?;
    let lists = lists::read(folder, &mut report)?;
    let name = world::name(folder, &settings.level_name)?;
    settings.config.basic.default_level_name = format!("{FOLDER}/{name}");
    let world = world::find(folder, &settings.level_name, name, &mut report)?;
    if let Some(world) = &world {
        world.apply(&mut settings.config);
        if world.has_other_rules() {
            report.notes.push(
                "The Nether and the End have the game rules of the main world now".to_owned(),
            );
        }
        if !settings.game_rules.is_empty() {
            report.notes.push(format!(
                "{} in server.properties had no effect: the game rules of the world count",
                settings.game_rules.join(", ")
            ));
        }
    }

    let staging = home.join(STAGING);
    let had_home = home.exists();
    let mut locks = vec![lock(&home)?];
    if world.is_some() && home.join(name).exists() {
        locks.push(lock(&home.join(name))?);
    }
    let prepared = (|| {
        check_targets(folder)?;
        remove_folder(&staging)?;
        fs::create_dir_all(staging.join(DATA))
            .map_err(|error| failed("write", &staging, &error))?;
        if let Some(world) = &world {
            world.copy_to(&staging.join("world"), &mut report)?;
        }
        for (file, content) in &lists {
            write(&staging.join(DATA).join(file), content)?;
        }
        if copy_plugin_settings(folder, &staging.join(OLD_SETTINGS))? {
            report.notes.push(format!(
                "Java plugins go on with their files in plugins/ and the old settings. A copy of \
                 the settings is in {FOLDER}/{OLD_SETTINGS}"
            ));
        }
        let config = toml::to_string(&settings.config).map_err(|error| error.to_string())?;
        write(&staging.join(CONFIG), &config)?;
        sync_tree(&staging).map_err(|error| failed("write", &staging, &error))?;

        let record = staging.join("record");
        write(&record, &record_text(world.as_ref(), &report))?;
        sync(&record).map_err(|error| failed("write", &record, &error))?;
        fs::rename(&record, staging.join(RECORD))
            .and_then(|()| sync(&staging))
            .map_err(|error| failed("write", &staging, &error))
    })();
    if let Err(error) = prepared {
        let _ = fs::remove_dir_all(&staging);
        if !had_home {
            drop(locks);
            let _ = fs::remove_file(home.join(LOCK_FILE_NAME));
            let _ = fs::remove_dir(&home);
        }
        return Err(error);
    }
    Ok((report, locks))
}

/// Says whether there was something to copy.
fn copy_plugin_settings(folder: &Path, copies: &Path) -> Result<bool, String> {
    let mut found = false;
    for file in PLUGIN_SETTINGS {
        let (from, to) = (folder.join(file), copies.join(file));
        if !from.is_file() {
            continue;
        }
        to.parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::copy(&from, &to))
            .map_err(|error| failed("copy", &from, &error))?;
        found = true;
    }
    Ok(found)
}

/// Finds out before the record is written whether the parts can be moved.
fn check_targets(folder: &Path) -> Result<(), String> {
    let data = folder.join(DATA);
    if is_there(&data) && !data.is_dir() {
        return Err(format!("{DATA} is no folder"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let disk = |path: &Path| fs::metadata(path).ok().map(|metadata| metadata.dev());
        for part in [FOLDER, DATA] {
            if disk(&folder.join(part)).is_some_and(|other| Some(other) != disk(folder)) {
                return Err(format!(
                    "{part} is on another disk than the folder of the server"
                ));
            }
        }
    }
    Ok(())
}

/// The first line names the world for [`move_into_place`]; the rest is for the owner.
fn record_text(world: Option<&world::OldWorld>, report: &Report) -> String {
    let mut text = format!("{}\n", world.map_or("", |world| &world.name));
    for (title, lines) in [
        ("\nTaken over:", &report.taken),
        ("\nPlease note:", &report.notes),
    ] {
        if !lines.is_empty() {
            text.push_str(title);
            for line in lines {
                text.push_str("\n- ");
                text.push_str(line);
            }
            text.push('\n');
        }
    }
    text
}

/// Moves the prepared parts to where the server looks for them. Each move is done as a whole, and
/// a part that was moved is no longer in the staging folder, so this can be repeated.
fn move_into_place(folder: &Path) -> Result<(), String> {
    move_parts(folder).map_err(|error| {
        format!("The old server is not completely taken over: {error}. The next start tries again")
    })
}

fn move_parts(folder: &Path) -> Result<(), String> {
    let home = folder.join(FOLDER);
    let staging = home.join(STAGING);
    let record = staging.join(RECORD);
    let text = read_text(&record)?.unwrap_or_default();
    let world = text.lines().next().unwrap_or_default();

    let mut moves = vec![
        (staging.join("world"), home.join(world)),
        (staging.join(OLD_SETTINGS), home.join(OLD_SETTINGS)),
    ];
    fs::create_dir_all(folder.join(DATA))
        .map_err(|error| failed("write", &folder.join(DATA), &error))?;
    for file in lists::FILES {
        moves.push((staging.join(DATA).join(file), folder.join(DATA).join(file)));
    }
    moves.push((staging.join(CONFIG), folder.join(CONFIG)));

    let backup = home.join(format!("before-{}", seconds()));
    for (from, to) in moves {
        if !from.exists() {
            continue;
        }
        if is_there(&to)
            && let Some(name) = to.file_name()
        {
            fs::create_dir_all(&backup)
                .and_then(|()| fs::rename(&to, backup.join(name)))
                .map_err(|error| failed("move", &to, &error))?;
        }
        fs::rename(&from, &to).map_err(|error| failed("move", &from, &error))?;
    }
    for changed in [folder, &folder.join(DATA), &home] {
        sync(changed).map_err(|error| failed("write", changed, &error))?;
    }
    fs::rename(&record, home.join(RECORD))
        .and_then(|()| sync(&home))
        .map_err(|error| failed("write", &home.join(RECORD), &error))?;
    remove_folder(&staging)
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn lock(folder: &Path) -> Result<DirectoryLock, String> {
    DirectoryLock::create(folder).map_err(|error| error.to_string())
}

fn failed(what: &str, path: &Path, error: &io::Error) -> String {
    format!("can't {what} {}: {error}", path.display())
}

/// Also true for a link to something that is missing, which must not look like no file at all.
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// An error if `path` or a folder it is in is a link to something that is missing, for example
/// because a disk is not mounted.
fn refuse_broken_link(path: &Path) -> Result<(), String> {
    path.ancestors()
        .find(|part| is_there(part) && !part.exists())
        .map_or(Ok(()), |part| {
            Err(format!(
                "{} is a link to something that is missing",
                part.display()
            ))
        })
}

/// Returns `None` for a missing file.
fn read_text(path: &Path) -> Result<Option<String>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return refuse_broken_link(path).map(|()| None);
        }
        Err(error) => return Err(failed("read", path, &error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_TEXT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failed("read", path, &error))?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(format!("{} is too big", path.display()));
    }
    // Java reads its properties as Latin-1 when they are not UTF-8.
    Ok(Some(String::from_utf8(bytes).unwrap_or_else(|error| {
        error.as_bytes().iter().map(|&byte| byte as char).collect()
    })))
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    fs::write(path, content).map_err(|error| failed("write", path, &error))
}

fn remove_folder(folder: &Path) -> Result<(), String> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(failed("remove", folder, &error)),
        _ => Ok(()),
    }
}

fn sync_tree(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            sync(&entry.path())?;
        }
    }
    sync(folder)
}

/// Windows can't open a folder like a file, and it needs no write for a rename.
fn sync(path: &Path) -> io::Result<()> {
    if cfg!(windows) && path.is_dir() {
        return Ok(());
    }
    File::options()
        .read(true)
        .write(cfg!(windows))
        .open(path)?
        .sync_all()
}

/// The names in `folder`, sorted, without those that are not text.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    names
}

/// `path` as the owner sees it in the file manager of the panel.
fn shown(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .display()
        .to_string()
}
