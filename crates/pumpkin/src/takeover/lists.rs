use std::{collections::HashMap, net::IpAddr, path::Path};

use pumpkin_config::{op::Op, whitelist::WhitelistEntry};
use pumpkin_core::data::{
    banlist_serializer::{BannedIpEntry, BannedPlayerEntry},
    banned_ip::BannedIpList,
    banned_player::BannedPlayerList,
    op::OperatorConfig,
    whitelist::WhitelistConfig,
};
use pumpkin_util::permission::PermissionLvl;
use serde::Serialize;
use serde_json::{Map, Value};
use time::{
    OffsetDateTime,
    format_description::{BorrowedFormatItem, well_known::Rfc3339},
    macros::format_description,
};
use uuid::Uuid;

use super::{Report, read_text};

const OPS: &str = "ops.json";
const WHITELIST: &str = "whitelist.json";
const BANNED_PLAYERS: &str = "banned-players.json";
const BANNED_IPS: &str = "banned-ips.json";
const USER_CACHE: &str = "usercache.json";
pub const FILES: [&str; 5] = [OPS, WHITELIST, BANNED_PLAYERS, BANNED_IPS, USER_CACHE];

/// `BanListEntry.DATE_FORMAT`
const DATE_FORMAT: &[BorrowedFormatItem<'static>] = format_description!(
    "[year]-[month]-[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]"
);
/// The texts of a `BanListEntry` without them.
const UNKNOWN_SOURCE: &str = "(Unknown)";
const DEFAULT_REASON: &str = "Banned by an operator.";

type Entry = Map<String, Value>;

/// Reads the lists of `folder` and returns the content of our own ones.
///
/// Somebody who was locked out must stay so: an entry that lets a player in is left out if it can't
/// be read, but one that keeps a player out is an error.
pub fn read(folder: &Path, report: &mut Report) -> Result<Vec<(&'static str, String)>, String> {
    let names = known_names(folder);
    let mut left_out = 0;

    let ops = entries(folder, OPS)?;
    let ops: Vec<Op> = ops
        .iter()
        .filter_map(|entry| {
            let op = read_op(entry);
            left_out += usize::from(op.is_none());
            op
        })
        .collect();
    let whitelist = entries(folder, WHITELIST)?;
    let whitelist: Vec<WhitelistEntry> = whitelist
        .iter()
        .filter_map(|entry| {
            let player = uuid(entry).map(|uuid| WhitelistEntry::new(uuid, name(entry)));
            left_out += usize::from(player.is_none());
            player
        })
        .collect();
    if left_out > 0 {
        report.notes.push(format!(
            "{left_out} entries of {OPS} and {WHITELIST} have no valid uuid and were left out"
        ));
    }

    let now = OffsetDateTime::now_utc();
    let mut banned_players = Vec::new();
    for entry in entries(folder, BANNED_PLAYERS)? {
        let name = name(&entry);
        let uuid = uuid(&entry)
            .or_else(|| names.get(&name.to_lowercase()).copied())
            .ok_or_else(|| {
                format!("{BANNED_PLAYERS} has an entry without a valid uuid (name \"{name}\")")
            })?;
        let ban = Ban::read(&entry, now);
        if !ban.is_over(now) {
            banned_players.push(BannedPlayerEntry {
                uuid,
                name,
                created: ban.created,
                source: ban.source,
                expires: ban.expires,
                reason: ban.reason,
            });
        }
    }
    let mut banned_ips = Vec::new();
    for entry in entries(folder, BANNED_IPS)? {
        let address = text(&entry, "ip").unwrap_or_default();
        let ip: IpAddr = address
            .parse()
            .map_err(|_| format!("{BANNED_IPS} has \"{address}\", which is no address"))?;
        let ban = Ban::read(&entry, now);
        if !ban.is_over(now) {
            banned_ips.push(BannedIpEntry {
                ip,
                created: ban.created,
                source: ban.source,
                expires: ban.expires,
                reason: ban.reason,
            });
        }
    }

    report.taken.push(format!(
        "Operators: {}, whitelist: {}, banned players: {}, banned addresses: {}",
        ops.len(),
        whitelist.len(),
        banned_players.len(),
        banned_ips.len()
    ));
    Ok(vec![
        (OPS, json(&OperatorConfig { ops })?),
        (WHITELIST, json(&WhitelistConfig { whitelist })?),
        (BANNED_PLAYERS, json(&BannedPlayerList { banned_players })?),
        (BANNED_IPS, json(&BannedIpList { banned_ips })?),
        (USER_CACHE, user_cache(folder)?),
    ])
}

fn json(list: &impl Serialize) -> Result<String, String> {
    serde_json::to_string_pretty(list).map_err(|error| error.to_string())
}

/// An empty file is an error: a server writes `[]`, so something went wrong with it.
fn entries(folder: &Path, file: &str) -> Result<Vec<Entry>, String> {
    let Some(content) = read_text(&folder.join(file))? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("{file} is damaged ({error}). Repair it or delete it"))
}

fn text<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    entry.get(key).and_then(Value::as_str)
}

fn uuid(entry: &Entry) -> Option<Uuid> {
    text(entry, "uuid").and_then(|uuid| uuid.parse().ok())
}

fn name(entry: &Entry) -> String {
    text(entry, "name").unwrap_or_default().to_owned()
}

fn read_op(entry: &Entry) -> Option<Op> {
    let level = match entry.get("level") {
        None => PermissionLvl::Four,
        Some(level) => match level.as_i64()? {
            i64::MIN..=0 => PermissionLvl::Zero,
            1 => PermissionLvl::One,
            2 => PermissionLvl::Two,
            3 => PermissionLvl::Three,
            _ => PermissionLvl::Four,
        },
    };
    let bypasses_player_limit = entry
        .get("bypassesPlayerLimit")
        .and_then(Value::as_bool)
        .unwrap_or_default();
    Some(Op::new(
        uuid(entry)?,
        name(entry),
        level,
        bypasses_player_limit,
    ))
}

struct Ban {
    created: OffsetDateTime,
    source: String,
    expires: Option<OffsetDateTime>,
    reason: String,
}

impl Ban {
    fn read(entry: &Entry, now: OffsetDateTime) -> Self {
        let date =
            |key| text(entry, key).and_then(|date| OffsetDateTime::parse(date, DATE_FORMAT).ok());
        Self {
            created: date("created").unwrap_or(now),
            source: text(entry, "source").unwrap_or(UNKNOWN_SOURCE).to_owned(),
            // Like in vanilla, a ban with an unreadable end has none.
            expires: date("expires"),
            reason: text(entry, "reason").unwrap_or(DEFAULT_REASON).to_owned(),
        }
    }

    fn is_over(&self, now: OffsetDateTime) -> bool {
        self.expires.is_some_and(|expires| expires <= now)
    }
}

/// Only a help to find names, so a damaged one is left out.
fn cached(folder: &Path) -> Vec<Entry> {
    entries(folder, USER_CACHE).unwrap_or_default()
}

fn known_names(folder: &Path) -> HashMap<String, Uuid> {
    cached(folder)
        .iter()
        .filter_map(|entry| Some((name(entry).to_lowercase(), uuid(entry)?)))
        .collect()
}

fn user_cache(folder: &Path) -> Result<String, String> {
    let players: Vec<Value> = cached(folder)
        .iter()
        .filter_map(|entry| {
            let expires = OffsetDateTime::parse(text(entry, "expiresOn")?, DATE_FORMAT).ok()?;
            Some(serde_json::json!({
                "uuid": uuid(entry)?,
                "name": text(entry, "name")?,
                "expiresOn": expires.format(&Rfc3339).ok()?,
            }))
        })
        .collect();
    json(&players)
}
