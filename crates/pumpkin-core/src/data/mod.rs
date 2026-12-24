use std::{
    collections::HashSet,
    env, fs,
    hash::Hash,
    path::Path,
    sync::{
        RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

const DATA_FOLDER: &str = "data/";

static CHANGES: AtomicU64 = AtomicU64::new(0);

/// How often the lists of this module were loaded or saved. Read it before a list to notice
/// later that the list may have changed.
#[must_use]
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

pub mod op;

pub mod advancement_data;
pub mod banlist_serializer;
pub mod banned_ip;
pub mod banned_player;
pub mod datapack;
pub mod player_server;
pub mod usercache;
pub mod whitelist;

#[derive(Default)]
pub struct VanillaData {
    pub banned_ip_list: RwLock<banned_ip::BannedIpList>,
    pub banned_player_list: RwLock<banned_player::BannedPlayerList>,
    pub operator_config: RwLock<op::OperatorConfig>,
    pub user_cache: RwLock<usercache::UserCache>,
    pub whitelist_config: RwLock<whitelist::WhitelistConfig>,
}

impl VanillaData {
    /// Fails if a list is there but unreadable: without its bans a server would be open to those
    /// who were locked out.
    pub fn load() -> Result<Self, String> {
        Ok(Self {
            banned_ip_list: RwLock::new(banned_ip::BannedIpList::load()?),
            banned_player_list: RwLock::new(banned_player::BannedPlayerList::load()?),
            operator_config: RwLock::new(op::OperatorConfig::load()?),
            user_cache: RwLock::new(usercache::UserCache::load()),
            whitelist_config: RwLock::new(whitelist::WhitelistConfig::load()?),
        })
    }
}

pub trait LoadJSONConfiguration {
    fn load() -> Result<Self, String>
    where
        Self: Sized + Default + Serialize + for<'de> Deserialize<'de>,
    {
        CHANGES.fetch_add(1, Ordering::AcqRel);
        let exe_dir = env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let data_dir = exe_dir.join(DATA_FOLDER);
        if !data_dir.exists() {
            debug!("creating new data root folder");
            let _ = fs::create_dir(&data_dir);
        }
        let path = data_dir.join(Self::get_path());

        let mut config = if path.symlink_metadata().is_ok() {
            fs::read_to_string(&path)
                .map_err(|err| err.to_string())
                .and_then(|content| serde_json::from_str(&content).map_err(|err| err.to_string()))
                .map_err(|err| format!("Can't read the list {}: {err}", path.display()))?
        } else {
            let content = Self::default();

            if let Ok(json_str) = serde_json::to_string_pretty(&content) {
                let _ = fs::write(&path, json_str);
            }

            content
        };

        config.validate();
        Ok(config)
    }

    fn get_path() -> &'static Path;

    /// Warns about mistakes in a list that was just loaded and takes double entries out.
    fn validate(&mut self);
}

/// Like the official server, which keeps the last of several entries with the same `key`. Another
/// one would stay when somebody is taken off the list.
fn keep_last_of_each<T, K: Eq + Hash>(entries: &mut Vec<T>, key: impl Fn(&T) -> K) {
    let mut seen = HashSet::new();
    entries.reverse();
    entries.retain(|entry| seen.insert(key(entry)));
    entries.reverse();
}

pub trait SaveJSONConfiguration: LoadJSONConfiguration {
    fn save(&self)
    where
        Self: Sized + Default + Serialize + for<'de> Deserialize<'de>,
    {
        CHANGES.fetch_add(1, Ordering::AcqRel);
        let exe_dir = env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let data_dir = exe_dir.join(DATA_FOLDER);
        if !data_dir.exists() {
            debug!("creating new data root folder");
            let _ = fs::create_dir(&data_dir);
        }
        let path = data_dir.join(Self::get_path());

        let content = match serde_json::to_string_pretty(self) {
            Ok(content) => content,
            Err(err) => {
                warn!(
                    "Couldn't serialize operator data config to {}. Reason: {err}",
                    path.display()
                );
                return;
            }
        };

        // A full disk must not leave half a list, a server doesn't start with one.
        // The rename keeps a link to a shared list, but a file that is mounted can't be replaced.
        let path = fs::canonicalize(&path).unwrap_or(path);
        let temporary = path.with_extension("json.tmp");
        if let Err(err) = fs::write(&temporary, content).and_then(|()| {
            fs::rename(&temporary, &path).or_else(|_| fs::copy(&temporary, &path).map(drop))
        }) {
            warn!(
                "Couldn't write operator config to {}. Reason: {err}",
                path.display()
            );
        }
    }
}
