//! Reads and changes the text of the file. What the owner wrote stays: comments, blank lines and
//! the order.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use toml::Value;
use toml_spanner::{Arena, Array, Formatting, Item, Key, Table, TableStyle};

use super::describe::{Describe, Node, Shape};
use super::tree;
use super::value::escape;
use crate::PumpkinConfig;

/// Reads the text like the start of the server does, but any mistake in it is an error.
pub fn read(source: &str) -> Result<PumpkinConfig, String> {
    let arena = Arena::new();
    let mut document = toml_spanner::parse_recoverable(source, &arena);
    let (config, errors) = match document.to_allowing_errors::<PumpkinConfig>() {
        Ok((config, errors)) => (Some(config), errors),
        Err(errors) => (None, errors),
    };
    match (config, errors.errors.first()) {
        (Some(config), None) => Ok(config),
        (_, Some(error)) => Err(explain(source, error)),
        (None, None) => Err("it can't be read".to_string()),
    }
}

/// The mistake in half a sentence, without any secret.
fn explain(source: &str, error: &toml_spanner::Error) -> String {
    let offset = source.floor_char_boundary(error.span().range().start.min(source.len()));
    let line = source[..offset].matches('\n').count() + 1;
    let setting = error
        .path()
        .map_or_else(String::new, |path| format!(" ({path})"));
    if holds_secret(source, error) {
        return format!("line {line}{setting}: the value can't be read");
    }
    let message = escape(error.message(source).trim());
    format!("line {line}{setting}: {message}")
}

/// Whether the line with the mistake, or the message about it, could give a secret away.
///
/// A broken file doesn't always say which setting a line belongs to, so the name of a secret
/// anywhere near is enough.
pub fn holds_secret(source: &str, error: &toml_spanner::Error) -> bool {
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
    let secret = |text: &str| names.iter().any(|name| text.contains(name));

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
    let mut structural = Vec::new();
    let mut text = source.to_string();
    {
        let arena = Arena::new();
        let document =
            toml_spanner::parse(source, &arena).map_err(|error| explain(source, &error))?;
        let mut replaced = Vec::new();
        for edit in edits {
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
    let read = tree::of_config(&read(&text)?).map_err(|error| error.to_string())?;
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
        options.mode(0o600);
    }
    let mut file = options.open(temporary)?;
    file.write_all(text.as_bytes())?;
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
