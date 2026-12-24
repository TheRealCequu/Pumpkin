//! Reads and changes the text of the file. What the owner wrote stays: comments, blank lines and
//! the order.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use toml::Value;
use toml_spanner::{Arena, Array, Formatting, Item, Key, Table, TableStyle};

use super::describe::{Describe, Node, Shape};
use super::tree;
use super::value::escape;
use crate::{LoadConfiguration, PumpkinConfig};

const BYTE_ORDER_MARK: char = '\u{feff}';

/// Reads the text like the start of the server does, but any mistake in it is an error.
pub fn read(source: &str) -> Result<PumpkinConfig, String> {
    let arena = Arena::new();
    let mut document = toml_spanner::parse_recoverable(source, &arena);
    let (config, errors) = match document.to_allowing_errors::<PumpkinConfig>() {
        Ok((config, errors)) => (Some(config), errors),
        Err(errors) => (None, errors),
    };
    match (config, errors.errors.first()) {
        (Some(config), None) => check_guards(source).map(|()| config),
        (_, Some(error)) => Err(explain(source, error)),
        (None, None) => Err("it can't be read".to_string()),
    }
}

/// Settings that nobody may miss if they are spelled wrong or stand in the wrong section.
const GUARDS: [&str; 3] = ["white_list", "enforce_whitelist", "op_permission_level"];

/// Fails if one of the [`GUARDS`] is in the text, but where nothing reads it.
pub fn check_guards(source: &str) -> Result<(), String> {
    // `place` is missing where the server reads nothing.
    fn find<'a>(table: &'a Table<'a>, place: Option<&Node>) -> Option<(&'a Key<'a>, &'static str)> {
        let plain = |name: &str| name.replace(['-', '_'], "").to_ascii_lowercase();
        table.iter().find_map(|(key, value)| {
            let setting = place.and_then(|place| place.child(key.name));
            GUARDS
                .into_iter()
                .find(|guard| setting.is_none() && plain(key.name) == plain(guard))
                .map(|guard| (key, guard))
                .or_else(|| find(value.as_table()?, setting.as_ref()))
        })
    }
    let arena = Arena::new();
    let document = toml_spanner::parse_recoverable(source, &arena);
    find(document.table(), Some(&Node::root())).map_or(Ok(()), |(key, guard)| {
        let start = source.floor_char_boundary((key.span.start as usize).min(source.len()));
        let line = source[..start].matches('\n').count() + 1;
        Err(format!(
            "line {line} ({}): this has no effect, the setting is {guard} at the top of the file",
            key.name
        ))
    })
}

/// A sentence about each name in the text that nothing reads.
pub fn find_unknown(source: &str) -> Vec<String> {
    fn walk(
        source: &str,
        node: &Node,
        table: &Table<'_>,
        known: &[Node],
        found: &mut Vec<(usize, String)>,
    ) {
        for (key, value) in table {
            if let Some(child) = node.child(key.name) {
                if let (false, Some(table)) = (child.is_setting(), value.as_table()) {
                    walk(source, &child, table, known, found);
                }
                continue;
            }
            let start = source.floor_char_boundary((key.span.start as usize).min(source.len()));
            let line = source[..start].matches('\n').count() + 1;
            // Next to a secret the name can be a password that stands in the wrong place.
            if SECRETS.iter().any(|secret| node.child(secret).is_some()) {
                let section = node.path();
                let text = format!("line {line}: there is no such setting in {section}");
                found.push((line, text));
                continue;
            }
            let mut path = node.path.clone();
            path.push(key.name.to_owned());
            let hint = match nearest(&path, known).join(" or ") {
                names if names.is_empty() => names,
                names => format!(". Did you mean {names}?"),
            };
            let text = format!(
                "line {line}: there is no setting {}, so it has no effect{hint}",
                escape(&path.join("."))
            );
            found.push((line, text));
        }
    }
    fn collect(node: &Node, known: &mut Vec<Node>) {
        for child in node.children(&[]) {
            collect(&child, known);
            known.push(child);
        }
    }
    let arena = Arena::new();
    let document = toml_spanner::parse_recoverable(source, &arena);
    let (mut known, mut found) = (Vec::new(), Vec::new());
    collect(&Node::root(), &mut known);
    walk(source, &Node::root(), document.table(), &known, &mut found);
    found.sort();
    found.into_iter().map(|(_, text)| text).collect()
}

/// The known places whose last name is the most like this one, or the one in the same section.
fn nearest(path: &[String], known: &[Node]) -> Vec<String> {
    let Some((name, section)) = path.split_last() else {
        return Vec::new();
    };
    let name = name.replace('-', "_").to_ascii_lowercase();
    let suffix = format!("_{name}");
    let found: Vec<_> = known
        .iter()
        .filter_map(|node| {
            let (last, parent) = node.path.split_last()?;
            let distance = if last.ends_with(&suffix) {
                1
            } else {
                distance(&name, last)
            };
            let is_near = distance <= name.len() / 3;
            is_near.then(|| ((distance, parent != section), node.path()))
        })
        .collect();
    let best = found.iter().map(|(distance, _)| *distance).min();
    let mut names: Vec<_> = found
        .into_iter()
        .filter(|(distance, _)| Some(*distance) == best)
        .map(|(_, name)| name)
        .collect();
    names.sort_unstable();
    // Many equal ones say nothing.
    if names.len() > 3 {
        names.clear();
    }
    names
}

/// How many letters have to be put in, taken out or changed to get from one name to the other.
fn distance(from: &str, to: &str) -> usize {
    let mut row: Vec<usize> = (0..=to.len()).collect();
    for (index, a) in from.bytes().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], index + 1);
        for (column, b) in to.bytes().enumerate() {
            let changed = diagonal + usize::from(a != b);
            diagonal = row[column + 1];
            row[column + 1] = changed.min(diagonal + 1).min(row[column] + 1);
        }
    }
    row[to.len()]
}

/// Whether a setting at the top of the file is missing.
pub fn lacks(source: &str, name: &str) -> bool {
    let arena = Arena::new();
    !toml_spanner::parse_recoverable(source, &arena)
        .table()
        .contains_key(name)
}

/// Whether the file has a value at `path`.
pub fn has(source: &str, path: &[&str]) -> bool {
    let arena = Arena::new();
    let document = toml_spanner::parse_recoverable(source, &arena);
    let path: Vec<_> = path.iter().map(ToString::to_string).collect();
    find(document.table(), &path).is_some()
}

/// The mistake in half a sentence, without any secret.
fn explain(source: &str, error: &toml_spanner::Error) -> String {
    let offset = source.floor_char_boundary(error.span().range().start.min(source.len()));
    let line = source[..offset].matches('\n').count() + 1;
    let setting = place(source, error).map_or_else(String::new, |path| format!(" ({path})"));
    if holds_secret(source, error) {
        return format!("line {line}{setting}: the value can't be read");
    }
    let message = escape(error.message(source).trim());
    format!("line {line}{setting}: {message}")
}

/// The names of all settings that are secret.
static SECRETS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    fn collect(shape: &Shape, names: &mut Vec<&'static str>) {
        match shape {
            Shape::Section(fields) => {
                for field in fields {
                    if field.secret {
                        names.push(field.name);
                    }
                    collect(&field.shape, names);
                }
            }
            Shape::Optional(value) | Shape::List(value) | Shape::Map(value) => {
                collect(value, names);
            }
            _ => {}
        }
    }
    let mut names = Vec::new();
    collect(&PumpkinConfig::shape(), &mut names);
    names
});

/// What somebody typed up to the name of the first secret in it, if something comes after that.
#[must_use]
pub fn up_to_secret(text: &str) -> Option<&str> {
    let lowercase = text.to_ascii_lowercase();
    let end = SECRETS
        .iter()
        .filter_map(|name| lowercase.find(name).map(|start| start + name.len()))
        .min()?;
    (!text[end..].trim().is_empty()).then(|| &text[..end])
}

/// The setting or section with the mistake. If a secret is near, names that are in no setting are
/// left out: they can be a password that stands in the wrong place.
pub fn place(source: &str, error: &toml_spanner::Error) -> Option<String> {
    let mut path = error.path()?.to_string();
    if !holds_secret(source, error) {
        return Some(path);
    }
    while Node::find(&path).is_none() {
        path.truncate(path.rfind(['.', '['])?);
    }
    (!path.is_empty()).then_some(path)
}

/// Whether the line with the mistake, or the message about it, could give a secret away.
///
/// A broken file doesn't always say which setting a line belongs to, so the name of a secret
/// anywhere near is enough.
pub fn holds_secret(source: &str, error: &toml_spanner::Error) -> bool {
    let secret = |text: &str| SECRETS.iter().any(|name| text.contains(name));

    if error.path().is_some_and(|path| secret(&path.to_string())) {
        return true;
    }
    let span = error.span().range();
    let start = source.floor_char_boundary(span.start.min(source.len()));
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |length| start + length);
    // Up to the line with the name of the setting, a text can have several lines, and on to the
    // head of its section.
    let mut before = source[..end].lines().rev();
    // A line that is no setting can be anything, also a password without its name.
    if source[..end]
        .lines()
        .next_back()
        .is_some_and(|line| !line.contains('=') && !is_head(line))
    {
        return true;
    }
    before
        .by_ref()
        .find(|line| secret(line) || line.contains('=') || is_head(line))
        .is_some_and(|line| {
            secret(line)
                || (!is_head(line) && before.find(|line| is_head(line)).is_some_and(secret))
        })
}

fn is_head(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// A new value for the setting at this path, or none to take the setting out of the file.
#[derive(Clone, Debug)]
pub struct Edit {
    pub path: Vec<String>,
    pub value: Option<Value>,
}

/// Returns the text with the changes, and everything else as it was.
pub fn edit(source: &str, edits: &[Edit]) -> Result<String, String> {
    // The mark that some editors put at the start would cost the first comment.
    if let Some(source) = source.strip_prefix(BYTE_ORDER_MARK) {
        return edit(source, edits).map(|text| format!("{BYTE_ORDER_MARK}{text}"));
    }
    let mut structural = Vec::new();
    let mut text = source.to_string();
    {
        let arena = Arena::new();
        let document =
            toml_spanner::parse(source, &arena).map_err(|error| explain(source, &error))?;
        let mut replaced = Vec::new();
        for edit in edits {
            if let Some(Value::Array(values)) = &edit.value
                && let Some(item) = find(document.table(), &edit.path)
                && let Some(change) = edit_lines(source, item, values)
            {
                replaced.push(change);
                continue;
            }
            let item = edit
                .value
                .as_ref()
                .filter(|value| !matches!(value, Value::Array(_) | Value::Table(_)))
                .zip(find(document.table(), &edit.path))
                .filter(|(_, item)| item.as_array().is_none() && item.as_table().is_none());
            match item {
                Some((value, item)) => replaced.push((item.span().range(), value.to_string())),
                None => structural.push(edit),
            }
        }
        // From the back to the front, so that the places before stay where they are.
        replaced.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, value) in replaced {
            text.replace_range(range, &value);
        }
    }
    if structural.is_empty() {
        return Ok(text);
    }

    let arena = Arena::new();
    let document = toml_spanner::parse(&text, &arena).map_err(|error| explain(&text, &error))?;
    let mut table = document.table().clone_in(&arena);
    for edit in structural {
        apply(&mut table, edit, &arena)?;
    }
    let changed = Formatting::preserved_from(&document).format_table_to_bytes(table, &arena);
    String::from_utf8(changed).map_err(|error| error.to_string())
}

/// The change of a list that has one value in each line, if it is one value more at the end or one
/// less. Every other line stays as it is, with its comment.
fn edit_lines(source: &str, list: &Item<'_>, new: &[Value]) -> Option<(Range<usize>, String)> {
    let spans: Vec<_> = list
        .as_array()?
        .iter()
        .map(|item| item.span().range())
        .collect();
    let old = spans
        .iter()
        .map(|span| {
            let value =
                toml::from_str::<toml::Table>(&format!("value = {}", &source[span.clone()]));
            value.ok()?.remove("value")
        })
        .collect::<Option<Vec<_>>>()?;
    // The text around a value in its line, and the line with its end.
    let line = |span: &Range<usize>| {
        let start = source[..span.start].rfind('\n')? + 1;
        let end = span.end + source[span.end..].find('\n')? + 1;
        let (indent, rest) = (&source[start..span.start], source[span.end..end].trim());
        let after = rest.strip_prefix(',').unwrap_or(rest).trim_start();
        let alone = indent.trim().is_empty() && (after.is_empty() || after.starts_with('#'));
        alone.then_some((start..end, indent, rest))
    };
    if let Some((added, before)) = new.split_last()
        && before == old
    {
        let last = spans.last()?;
        let (range, indent, rest) = line(last)?;
        let comma = if rest.starts_with(',') { "" } else { "," };
        let rest = &source[last.end..range.end];
        return Some((
            last.end..range.end,
            format!("{comma}{rest}{indent}{added},\n"),
        ));
    }
    let removed = (0..old.len()).find(|index| {
        old.len() == new.len() + 1
            && old[..*index] == new[..*index]
            && old[index + 1..] == new[*index..]
    })?;
    line(&spans[removed]).map(|(range, ..)| (range, String::new()))
}

/// Those of the settings that the text doesn't have.
pub fn missing<'p>(source: &str, paths: &'p [Vec<String>]) -> Result<Vec<&'p Vec<String>>, String> {
    let arena = Arena::new();
    let document = toml_spanner::parse(source, &arena).map_err(|error| explain(source, &error))?;
    Ok(paths
        .iter()
        .filter(|path| find(document.table(), path).is_none())
        .collect())
}

fn find<'a>(table: &'a Table<'a>, path: &[String]) -> Option<&'a Item<'a>> {
    let mut table = Some(table);
    let mut found = None;
    for names in Node::names_in_file(path) {
        let here = table?;
        found = names.into_iter().find_map(|name| here.get(name));
        table = found?.as_table();
    }
    found
}

fn apply<'a>(root: &mut Table<'a>, edit: &'a Edit, arena: &'a Arena) -> Result<(), String> {
    let mut names = Node::names_in_file(&edit.path);
    let Some(last) = names.pop() else {
        return Ok(());
    };
    let present = |table: &Table<'_>, names: &[&'a str]| {
        names.iter().copied().find(|name| table.contains_key(name))
    };
    let mut table = root;
    for section in names {
        let name = match present(table, &section) {
            Some(name) => name,
            None if edit.value.is_none() => return Ok(()),
            None => {
                let mut new = Table::new();
                new.set_style(TableStyle::Header);
                table.insert(Key::new(section[0]), new.into_item(), arena);
                section[0]
            }
        };
        table = table
            .get_mut(name)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("{name} is no section in the file"))?;
    }
    let name = present(table, &last).unwrap_or(last[0]);
    match &edit.value {
        Some(value) => table.insert(Key::new(name), item(value, arena), arena),
        None => {
            table.remove_entry(name);
        }
    }
    Ok(())
}

fn item<'a>(value: &'a Value, arena: &'a Arena) -> Item<'a> {
    match value {
        Value::String(text) => Item::string(text),
        Value::Integer(number) => Item::from(*number),
        Value::Float(number) => Item::from(*number),
        Value::Boolean(value) => Item::from(*value),
        Value::Array(values) => {
            let mut array = Array::new();
            for value in values {
                array.push(item(value, arena), arena);
            }
            array.into_item()
        }
        Value::Table(values) => {
            let mut table = Table::new();
            table.set_style(TableStyle::Header);
            for (name, value) in values {
                table.insert(Key::new(name), item(value, arena), arena);
            }
            table.into_item()
        }
        // No setting is a date.
        Value::Datetime(_) => Table::new().into_item(),
    }
}

/// Adds the settings that aren't in the text, with their values from `config`. Returns `None` if
/// nothing is missing.
pub fn fill_in(source: &str, config: &PumpkinConfig) -> Result<Option<String>, String> {
    let config = &tree::of_config(config).map_err(|error| error.to_string())?;
    let arena = Arena::new();
    let document = toml_spanner::parse(source, &arena).map_err(|error| explain(source, &error))?;
    let missing: Vec<_> = Node::root()
        .settings(&[config])
        .into_iter()
        .filter(|node| find(document.table(), &node.path).is_none())
        .filter_map(|node| {
            let value = tree::get(config, &node.path)?.clone();
            Some(Edit {
                path: node.path,
                value: Some(value),
            })
        })
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    let text = edit(source, &missing)?;
    let mut read = read(&text)?;
    read.correct();
    let read = tree::of_config(&read).map_err(|error| error.to_string())?;
    if tree::differences(config, &read).is_empty() {
        Ok(Some(text))
    } else {
        Err("another value would change too".to_string())
    }
}

/// Replaces what is in the file. It never holds a part of the new text only: if something goes
/// wrong, the old text is still there.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    // A link stays a link.
    let path = fs::canonicalize(path)?;
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".new");
    let temporary = path.with_file_name(name);

    let result = write_beside(&path, &temporary, text);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    match result {
        // The folder is read-only, or the file alone is mounted into a container and can't be
        // replaced.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied
                    | io::ErrorKind::ReadOnlyFilesystem
                    | io::ErrorKind::ResourceBusy
                    | io::ErrorKind::CrossesDevices
            ) =>
        {
            write_in_place(&path, text)
        }
        result => result,
    }
}

fn write_beside(path: &Path, temporary: &Path, text: &str) -> io::Result<()> {
    // A file that a crash left behind may have other permissions.
    match fs::remove_file(temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        // It holds passwords, nobody else may read it before it has the permissions of the old one.
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600)
    };
    let mut file = options.open(temporary)?;
    file.write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        // A server that runs as root must not take the file away from its owner. Others can't.
        use std::os::unix::fs::MetadataExt;
        let old = fs::metadata(path)?;
        let _ = std::os::unix::fs::fchown(&file, Some(old.uid()), Some(old.gid()));
    }
    file.set_permissions(fs::metadata(path)?.permissions())?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)?;
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        // The change is there without it too, it only survives a power cut with it.
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

fn write_in_place(path: &Path, text: &str) -> io::Result<()> {
    let old = fs::read(path)?;
    let overwrite = |bytes: &[u8]| {
        // Not truncated first: the space the file has is enough to write the old text back.
        let mut file = OpenOptions::new().write(true).open(path)?;
        file.write_all(bytes)?;
        file.set_len(bytes.len() as u64)?;
        file.sync_all()
    };
    overwrite(text.as_bytes()).inspect_err(|_| {
        let _ = overwrite(&old);
    })
}
