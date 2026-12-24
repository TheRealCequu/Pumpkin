//! Lists, explains and changes every setting while the server runs.
//!
//! Nothing here knows a single setting. Names, types and descriptions come from the
//! configuration types through [`Describe`], values from the running configuration, and defaults
//! from the `Default` implementations. A new setting shows up by itself.
//!
//! [`Settings`] ties it together. It doesn't check whether somebody is an operator, that is up to
//! whoever calls it.

mod describe;
mod file;
mod path;
#[cfg(test)]
mod tests;
mod tree;
mod value;

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use toml::{Table, Value};
use tracing::{info, warn};

use crate::{
    AdvancedConfiguration, BasicConfiguration, Live, LoadConfiguration, PumpkinConfig,
    TelemetryConfig,
};
use describe::Node;
pub use describe::{Choice, Describe, Effect, Field, Shape, choice};
use file::Edit;
pub use file::up_to_secret;
pub(crate) use file::{
    check_guards, fill_in, find_unknown, has, holds_secret, lacks, place, write,
};
pub(crate) use tree::of_config as tree_of;
pub use value::{Kind, Shown};

/// A sentence about each value that its setting doesn't take.
#[must_use]
pub fn out_of_range(config: &PumpkinConfig) -> Vec<String> {
    let values = tree_of(config).unwrap_or_default();
    Node::root()
        .settings(&[&values])
        .iter()
        .filter_map(|node| value::check(node, tree::get(&values, &node.path)?).err())
        .collect()
}

/// The setting that lets operators change from inside the game what only the console may change
/// otherwise. It has no power over itself.
const MACHINE_SETTINGS_SWITCH: &str = "commands.machine_settings_in_game";

/// Why something couldn't be done, in a sentence for the one who asked. It never holds a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsError(String);

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SettingsError {}

impl From<String> for SettingsError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// Who changes a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    /// The name for the log.
    pub name: String,
    /// Whether it is the console of the server itself. A player or RCON isn't.
    pub console: bool,
}

/// What is known about a setting without its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    /// Where it is, such as `networking.java.motd`.
    pub path: String,
    /// What it does.
    pub description: &'static str,
    /// What it takes.
    pub kind: Kind,
    /// Whether it may have no value. A reset takes the value away.
    pub optional: bool,
    /// Whether `\n` starts a new line in its text.
    pub multiline: bool,
    /// When a change takes effect.
    pub effect: Effect,
    /// Whether nobody may see the value. Whoever logs or repeats a command that sets it has to
    /// leave the value out.
    pub secret: bool,
    /// Whether it gives power over the machine and not only the game, see
    /// [`Settings::may_change`].
    pub console_only: bool,
}

impl Setting {
    fn of(node: &Node) -> Self {
        Self {
            path: node.path(),
            description: node.description,
            kind: node.kind(),
            optional: matches!(node.shape, Shape::Optional(_)),
            multiline: node.multiline,
            // The derive makes sure that every setting says it.
            effect: node.effect.unwrap_or(Effect::Restart),
            secret: node.secret,
            console_only: node.console,
        }
    }
}

/// A setting with its values.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The setting.
    pub setting: Setting,
    /// What the server uses right now.
    pub value: Shown,
    /// What it is without a change by the owner.
    pub default: Shown,
    /// Whether `value` is the default.
    pub is_default: bool,
    /// What the file says, if that isn't what the server uses.
    pub waiting: Option<Shown>,
    /// The option of the start command that decides instead of the file, if there is one.
    pub start_option: Option<&'static str>,
    /// Whether the value counts at all with the other settings as they are. The compression of
    /// world files doesn't in a format that has none.
    pub used: bool,
}

/// A group of settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Where it is, such as `networking.java`.
    pub path: String,
    /// What it is about.
    pub description: &'static str,
    /// Whether the names in it are up to the owner, such as the commands in `commands.overrides`.
    /// [`To::With`] adds one and [`To::Without`] removes one.
    pub open: bool,
    /// How many settings there are in it and the sections below.
    pub settings: usize,
}

/// One line of a list.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// A group to look into.
    Section(Section),
    /// A setting.
    Setting(View),
}

/// What to do with a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    /// Give it this value, as somebody types it. A list has commas between its values.
    Value(String),
    /// Give the list these values.
    Values(Vec<String>),
    /// Give it back its default.
    Default,
    /// Add this to the list, or this name to an open section.
    With(String),
    /// Take this out of the list, or this name out of an open section.
    Without(String),
}

/// One change. Several of them can go together, see [`Settings::change`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The path of the setting.
    pub path: String,
    /// What to do with it.
    pub to: To,
}

impl Change {
    /// Changes the setting with this path.
    #[must_use]
    pub fn new(path: impl Into<String>, to: To) -> Self {
        Self {
            path: path.into(),
            to,
        }
    }
}

/// What has become of a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    /// The path of the setting.
    pub path: String,
    /// When it takes effect.
    pub effect: Effect,
    /// The value before: in use, or in the file for a setting that waits for a restart.
    pub old: Shown,
    /// The value now.
    pub new: Shown,
    /// The option of the start command that decides instead of the file, if there is one.
    pub start_option: Option<&'static str>,
}

impl Changed {
    /// Whether the value is another one than before.
    #[must_use]
    pub fn is_change(&self) -> bool {
        // Two secrets look the same, even if they aren't.
        self.old != self.new || self.old == Shown::Hidden
    }
}

/// The file the settings of a running server are from.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    /// Settings that the start command decided, and the option that did it.
    start_options: Vec<(&'static str, &'static str)>,
    /// Whoever changes something holds this until the change is in the file, in use and in the log.
    changing: Mutex<()>,
    /// What the file said when it was read or written the last time. The disk can be slow, so
    /// nobody writes the file while they hold this.
    seen: Mutex<Table>,
}

impl SettingsFile {
    /// Uses this file from now on. `start_options` has the paths of the settings that got their
    /// value from an option of the start command, and the name of the option.
    #[must_use]
    pub fn open(path: PathBuf, start_options: Vec<(&'static str, &'static str)>) -> Self {
        let seen = fs::read_to_string(&path)
            .ok()
            .and_then(|source| written(&source).ok())
            .map(|(_, values)| values)
            .unwrap_or_default();
        Self {
            path,
            start_options,
            changing: Mutex::new(()),
            seen: Mutex::new(seen),
        }
    }

    fn begin_change(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seen(&self) -> MutexGuard<'_, Table> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    fn start_option(&self, path: &str) -> Option<&'static str> {
        self.start_options
            .iter()
            .find(|(setting, _)| *setting == path)
            .map(|(_, option)| *option)
    }

    /// Reads the file. A mistake in it is an error, because a change must not be based on
    /// something the owner didn't mean.
    fn read(&self) -> Result<(String, PumpkinConfig, Table), SettingsError> {
        let source = fs::read_to_string(&self.path)
            .map_err(|error| format!("{} can't be read: {error}.", self.name()))?;
        let (config, values) = written(&source).map_err(|mistake| {
            format!(
                "There is a mistake in {}, please correct it first. It is in {mistake}.",
                self.name()
            )
        })?;
        Ok((source, config, values))
    }
}

/// What the text of the file says, with the defaults for what is missing in it. Without a default
/// that is another one each time: the server has rolled one of its own, and nobody has said
/// anything else.
fn written(source: &str) -> Result<(PumpkinConfig, Table), String> {
    let config = file::read(source)?;
    let mut values = tree_of(&config).map_err(|error| error.to_string())?;
    for path in file::missing(source, &DEFAULTS.1)? {
        tree::set(&mut values, path, None);
    }
    Ok((config, values))
}

/// The settings of a running server.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    /// The basic part that is in use.
    pub basic: &'a Live<BasicConfiguration>,
    /// The advanced part that is in use.
    pub advanced: &'a Live<AdvancedConfiguration>,
    /// The telemetry part that is in use.
    pub telemetry: &'a Live<TelemetryConfig>,
    /// The file they are from. Without it they can only be looked at.
    pub file: Option<&'a SettingsFile>,
}

/// The defaults, and whether they are the same each time.
static DEFAULTS: LazyLock<(Table, Vec<Vec<String>>)> = LazyLock::new(|| {
    let defaults = || tree_of(&PumpkinConfig::default()).unwrap_or_default();
    let first = defaults();
    let random = tree::differences(&first, &defaults());
    (first, random)
});

impl Settings<'_> {
    /// Lists what is right below a section. The empty path is the whole configuration.
    ///
    /// # Errors
    /// If there is no such section.
    pub fn list(&self, path: &str) -> Result<Vec<Entry>, SettingsError> {
        let node = if path.is_empty() {
            Node::root()
        } else {
            find(path)?
        };
        let values = self.values();
        if node.is_setting() {
            return Ok(vec![Entry::Setting(values.view(&node))]);
        }
        Ok(node
            .children(&values.trees())
            .into_iter()
            .filter_map(|child| {
                if child.is_setting() {
                    let view = values.view(&child);
                    return view.used.then_some(Entry::Setting(view));
                }
                Some(Entry::Section(Section {
                    path: child.path(),
                    description: child.description,
                    open: matches!(child.shape, Shape::Map(_)),
                    settings: child
                        .settings(&values.trees())
                        .iter()
                        .filter(|node| values.is_used(node))
                        .count(),
                }))
            })
            .collect())
    }

    /// Looks at one setting.
    ///
    /// # Errors
    /// If there is no such setting.
    pub fn get(&self, path: &str) -> Result<View, SettingsError> {
        let node = find(path)?;
        if !node.is_setting() {
            return Err(format!("{} is a section with several settings.", node.path()).into());
        }
        Ok(self.values().view(&node))
    }

    /// Every setting there is.
    #[must_use]
    pub fn all(&self) -> Vec<View> {
        let values = self.values();
        Node::root()
            .settings(&values.trees())
            .iter()
            .map(|node| values.view(node))
            .filter(|view| view.used)
            .collect()
    }

    /// Finds the settings with all of these words in their path or description. Those with the
    /// words in their own name come first.
    #[must_use]
    pub fn search(&self, words: &str) -> Vec<View> {
        let words: Vec<_> = words
            .to_lowercase()
            .replace('_', " ")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let rank = |view: &View| {
            let path = view.setting.path.to_lowercase().replace('_', " ");
            let name = path.rsplit('.').next().unwrap_or_default();
            let description = view.setting.description.to_lowercase();
            words
                .iter()
                .map(|word| {
                    if name.contains(word) {
                        Some(0)
                    } else if path.contains(word) {
                        Some(1)
                    } else {
                        description.contains(word).then_some(2)
                    }
                })
                .sum::<Option<u32>>()
        };
        let mut found: Vec<_> = self
            .all()
            .into_iter()
            .filter_map(|view| Some((rank(&view)?, view)))
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, view)| view).collect()
    }

    /// The paths that go on from what somebody has typed so far, one name further. The path of a
    /// section ends with a dot.
    #[must_use]
    pub fn complete(&self, typed: &str) -> Vec<String> {
        let (section, start) = typed.rsplit_once('.').unwrap_or(("", typed));
        let node = if section.is_empty() {
            Some(Node::root())
        } else {
            Node::find(section)
        };
        let values = self.values();
        node.iter()
            .flat_map(|node| node.children(&values.trees()))
            .filter(|child| {
                (!child.is_setting() || values.is_used(child))
                    && child
                        .path
                        .last()
                        .is_some_and(|name| name.to_lowercase().starts_with(&start.to_lowercase()))
            })
            .map(|child| {
                let end = if child.is_setting() { "" } else { "." };
                child.path() + end
            })
            .collect()
    }

    /// Values to offer for a setting: all there are, or else the one in use and the default. A
    /// secret has none.
    #[must_use]
    pub fn suggest(&self, path: &str) -> Vec<String> {
        let Ok(view) = self.get(path) else {
            return Vec::new();
        };
        let kind = match &view.setting.kind {
            Kind::List(item) => &**item,
            kind => kind,
        };
        match kind {
            Kind::Switch => vec!["true".to_string(), "false".to_string()],
            Kind::Choice(choices) => choices
                .iter()
                .map(|choice| choice.name.to_string())
                .collect(),
            _ => {
                let mut values: Vec<_> = [&view.value, &view.default]
                    .into_iter()
                    .filter_map(|value| match value {
                        Shown::Text(text) if !text.is_empty() => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                values.dedup();
                values
            }
        }
    }

    /// Whether this somebody may change the setting, if they may change settings at all.
    #[must_use]
    pub fn may_change(&self, who: &Actor, setting: &Setting) -> bool {
        who.console
            || !setting.console_only
            || (self.advanced.commands.machine_settings_in_game
                && setting.path != MACHINE_SETTINGS_SWITCH)
    }

    /// Changes settings, in the file and where possible in the running server too. Either all
    /// changes happen or none.
    ///
    /// `react` gets the paths that were asked for once their new values are in use, even if a
    /// value is the old one. It is for the parts of the server that keep a copy. The next change
    /// waits until it is done, so it must not use [`Settings`] itself.
    ///
    /// # Errors
    /// If something isn't allowed, or the file can't be read or written. Nothing has changed then.
    pub fn change(
        &self,
        who: &Actor,
        changes: &[Change],
        react: impl FnOnce(&[String]),
    ) -> Result<Vec<Changed>, SettingsError> {
        let Some(file) = self.file else {
            return Err("This server runs without a settings file."
                .to_string()
                .into());
        };
        let nodes = changes
            .iter()
            .map(|change| self.allow(who, change))
            .collect::<Result<Vec<_>, _>>()?;

        let changing = file.begin_change();
        let (before, new) = loop {
            let (source, _, before) = file.read()?;
            let edits = plan(&before, changes, &nodes)?;
            let text = file::edit(&source, &edits)?;
            let new = check_result(&text, &before, &edits, &nodes, changes)?;
            // Everything that can be refused is refused before the file changes.
            self.merge(&new, &nodes)?;
            if fs::read_to_string(&file.path).is_ok_and(|now| now != source) {
                // Somebody has saved the file in an editor in the meantime.
                continue;
            }
            if text != source {
                file::write(&file.path, &text)
                    .map_err(|error| format!("{} can't be written: {error}.", file.name()))?;
            }
            break (before, new);
        };

        let running = self.running();
        self.store(self.merge(&new, &nodes)?);
        let changed: Vec<_> = nodes
            .iter()
            .map(|node| {
                let effect = node.effect.unwrap_or(Effect::Restart);
                let old = if effect.is_live() { &running } else { &before };
                result(file, node, old, &new)
            })
            .collect();
        *file.seen() = new;
        react(&paths(&nodes));
        log(who, &changed);
        drop(changing);
        Ok(changed)
    }

    /// Takes over what the owner has changed in the file. Returns what is different from the
    /// values in use; for a setting that waits for a restart the file alone has the new value.
    ///
    /// `react` is for the parts of the server that keep a copy, like in [`Self::change`].
    ///
    /// # Errors
    /// If there is a mistake in the file. Nothing has changed then.
    pub fn reload(
        &self,
        who: &Actor,
        react: impl FnOnce(&[String]),
    ) -> Result<Vec<Changed>, SettingsError> {
        let Some(file) = self.file else {
            return Err("This server runs without a settings file."
                .to_string()
                .into());
        };
        let changing = file.begin_change();
        let (source, mut config, mut new) = file.read()?;
        let as_written = tree_of(&config).map_err(|error| error.to_string())?;
        for correction in config.correct() {
            warn!("{}: {correction}", file.name());
        }
        let used = tree_of(&config).map_err(|error| error.to_string())?;
        for path in tree::differences(&as_written, &used) {
            let value = tree::get(&used, &path).cloned();
            tree::set(&mut new, &path, value);
        }
        config
            .check()
            .map_err(|problem| format!("{} can't be used: {problem}", file.name()))?;
        let running = self.running();
        if file::lacks(&source, "white_list")
            && running.get("white_list").and_then(Value::as_bool) == Some(true)
        {
            return Err(format!("{} can't be used: white_list is missing", file.name()).into());
        }
        let trees = [&running, &new];
        let nodes: Vec<_> = Node::root()
            .settings(&trees)
            .into_iter()
            .filter(|node| {
                let rolled = is_random(node) && tree::get(&new, &node.path).is_none();
                file.start_option(&node.path()).is_none()
                    && !rolled
                    && !same(tree::get(&running, &node.path), tree::get(&new, &node.path))
            })
            .collect();
        for node in &nodes {
            if let Some(value) = tree::get(&new, &node.path) {
                value::check(node, value)
                    .map_err(|problem| format!("{} can't be used: {problem}", file.name()))?;
            }
        }
        self.store(self.merge(&new, &nodes)?);
        let seen = std::mem::replace(&mut *file.seen(), new.clone());
        // What waits for a restart is only news once.
        let news: Vec<_> = nodes
            .iter()
            .map(|node| result(file, node, &running, &new))
            .zip(&nodes)
            .filter(|(changed, node)| {
                changed.effect.is_live()
                    || !same(tree::get(&seen, &node.path), tree::get(&new, &node.path))
            })
            .map(|(changed, _)| changed)
            .collect();
        react(&paths(&nodes));
        log(who, &news);
        drop(changing);
        Ok(news)
    }

    /// Finds the setting for a change and checks that this somebody may change it.
    fn allow(&self, who: &Actor, change: &Change) -> Result<Node, SettingsError> {
        let node = find(&change.path)?;
        if !node.is_setting() && !matches!(node.shape, Shape::Map(_)) {
            return Err(format!("{} is a section with several settings.", node.path()).into());
        }
        if !self.may_change(who, &Setting::of(&node)) {
            return Err(format!(
                "{} gives power over the machine, so only the console can change it.",
                node.path()
            )
            .into());
        }
        Ok(node)
    }

    /// The configuration in use with the values of `new` for those of the settings that don't wait
    /// for a restart.
    fn merge(&self, new: &Table, nodes: &[Node]) -> Result<PumpkinConfig, SettingsError> {
        let mut merged = self.running();
        for node in nodes {
            if node.effect.is_some_and(Effect::is_live) {
                // The entry of an open section comes and goes as a whole.
                let path = &node.path[..node.entry.unwrap_or(node.path.len())];
                tree::set(&mut merged, path, tree::get(new, path).cloned());
            }
        }
        let config: PumpkinConfig = Value::Table(merged)
            .try_into()
            .map_err(|error| format!("The settings don't fit together: {error}."))?;
        config
            .check()
            .map_err(|problem| format!("That doesn't work without a restart yet: {problem}"))?;
        Ok(config)
    }

    /// Puts the parts to use that are different.
    fn store(&self, config: PumpkinConfig) {
        fn put<T: Serialize>(live: &Live<T>, new: T) {
            let same = Table::try_from(&**live)
                .and_then(|old| Ok(tree::differences(&old, &Table::try_from(&new)?).is_empty()));
            if !same.unwrap_or(false) {
                live.store(new);
            }
        }
        put(self.basic, config.basic);
        put(self.advanced, config.advanced);
        put(self.telemetry, config.telemetry);
    }

    fn running(&self) -> Table {
        tree::of(self.basic, self.advanced, self.telemetry).unwrap_or_default()
    }

    fn values(&self) -> Values<'_> {
        Values {
            running: self.running(),
            written: self.file.map(|file| file.seen().clone()),
            file: self.file,
        }
    }
}

/// The values of all settings at one moment.
struct Values<'a> {
    running: Table,
    /// What the file says.
    written: Option<Table>,
    file: Option<&'a SettingsFile>,
}

impl Values<'_> {
    fn trees(&self) -> Vec<&Table> {
        std::iter::once(&self.running)
            .chain(&self.written)
            .collect()
    }

    fn is_used(&self, node: &Node) -> bool {
        matches!(node.shape, Shape::Optional(_))
            || self
                .trees()
                .iter()
                .any(|values| tree::get(values, &node.path).is_some())
    }

    fn view(&self, node: &Node) -> View {
        let running = tree::get(&self.running, &node.path);
        let default = default_of(node);
        let path = node.path();
        let start_option = self.file.and_then(|file| file.start_option(&path));
        let waiting = self
            .written
            .as_ref()
            // An empty one is from a file that couldn't be read.
            .filter(|values| !values.is_empty() && start_option.is_none())
            .map(|values| tree::get(values, &node.path))
            .filter(|written| {
                let rolled = is_random(node) && written.is_none();
                !rolled && !same(running, *written)
            })
            .map(|written| Shown::of(node, written));
        View {
            value: Shown::of(node, running),
            is_default: same(running, default.as_ref()),
            default: if is_random(node) {
                Shown::Random
            } else {
                Shown::of(node, default.as_ref())
            },
            waiting,
            start_option,
            used: self.is_used(node),
            setting: Setting::of(node),
        }
    }
}

fn same(left: Option<&Value>, right: Option<&Value>) -> bool {
    match (left, right) {
        (Some(Value::Table(left)), Some(Value::Table(right))) => {
            tree::differences(left, right).is_empty()
        }
        (Some(left), Some(right)) => tree::same(left, right),
        (left, right) => left.is_none() && right.is_none(),
    }
}

fn is_random(node: &Node) -> bool {
    DEFAULTS.1.contains(&node.path)
}

fn default_of(node: &Node) -> Option<Value> {
    if is_random(node) {
        return tree_of(&PumpkinConfig::default())
            .ok()
            .and_then(|values| tree::get(&values, &node.path).cloned());
    }
    if let Some(value) = tree::get(&DEFAULTS.0, &node.path) {
        return Some(value.clone());
    }
    // An entry of an open section has the defaults of its type.
    let entry = node.entry.filter(|entry| *entry < node.path.len())?;
    let mut values = DEFAULTS.0.clone();
    tree::set(
        &mut values,
        &node.path[..entry],
        Some(Value::Table(Table::new())),
    );
    let config: PumpkinConfig = Value::Table(values).try_into().ok()?;
    tree::get(&tree_of(&config).ok()?, &node.path).cloned()
}

/// Whether the value of this setting is a secret. None if there is no such setting.
#[must_use]
pub fn is_secret(path: &str) -> Option<bool> {
    Node::find(path)
        .filter(Node::is_setting)
        .map(|node| node.secret)
}

fn find(path: &str) -> Result<Node, SettingsError> {
    if let Some(node) = Node::find(path) {
        return Ok(node);
    }
    let name = path.rsplit('.').next().unwrap_or(path);
    let similar: Vec<_> = Node::root()
        .settings(&[&DEFAULTS.0])
        .iter()
        .filter(|node| node.path.last().is_some_and(|last| last == name))
        .take(3)
        .map(Node::path)
        .collect();
    let path = value::escape(up_to_secret(path).unwrap_or(path));
    Err(if similar.is_empty() {
        format!("There is no setting {path}. /phynix config search finds settings by a word.")
    } else {
        format!(
            "There is no setting {path}. Do you mean {}?",
            similar.join(" or ")
        )
    }
    .into())
}

/// Turns the changes into new values for the file. Each one builds on those before it.
fn plan(before: &Table, changes: &[Change], nodes: &[Node]) -> Result<Vec<Edit>, SettingsError> {
    let mut wanted = before.clone();
    let mut edits: Vec<Edit> = Vec::new();
    for (change, node) in changes.iter().zip(nodes) {
        let edit = new_value(&wanted, change, node)?;
        tree::set(&mut wanted, &edit.path, edit.value.clone());
        edits.retain(|earlier| earlier.path != edit.path);
        edits.push(edit);
    }
    // What stays the same isn't touched, it may be written in another way.
    edits.retain(|edit| !same(tree::get(before, &edit.path), edit.value.as_ref()));
    Ok(edits)
}

fn new_value(values: &Table, change: &Change, node: &Node) -> Result<Edit, SettingsError> {
    let mut path = node.path.clone();
    let list = || match tree::get(values, &node.path) {
        Some(Value::Array(list)) => list.clone(),
        _ => Vec::new(),
    };
    let missing = |name: &str| {
        let name = if node.secret { "This" } else { name };
        format!("{} isn't in {}.", value::escape(name), node.path())
    };
    let is_map = matches!(node.shape, Shape::Map(_));
    let value = match &change.to {
        To::Default => default_of(node),
        To::Value(_) | To::Values(_) if is_map => {
            return Err(format!("{} is a section with several settings.", node.path()).into());
        }
        To::Value(text) => Some(value::parse(node, text)?),
        To::Values(texts) => Some(value::parse_list(node, texts)?),
        To::With(name) if is_map => {
            if name.is_empty() || name.contains(['"', '\\']) || name.contains(char::is_control) {
                return Err("This name isn't possible.".to_string().into());
            }
            path.push(name.clone());
            let Some(Shape::Section(_)) = node.child(name).map(|entry| entry.shape) else {
                return Err(format!("{} needs a name and a value.", node.path()).into());
            };
            Some(
                tree::get(values, &path)
                    .cloned()
                    .unwrap_or_else(|| Value::Table(Table::new())),
            )
        }
        To::Without(name) if is_map => {
            path.push(name.clone());
            if tree::get(values, &path).is_none() {
                return Err(missing(name).into());
            }
            None
        }
        To::With(text) => {
            let mut list = list();
            let item = value::parse_item(node, text)?;
            if !list.contains(&item) {
                list.push(item);
            }
            Some(Value::Array(list))
        }
        To::Without(text) => {
            let mut list = list();
            let item = value::parse_item(node, text)?;
            let before = list.len();
            list.retain(|value| *value != item);
            if list.len() == before {
                return Err(missing(text).into());
            }
            Some(Value::Array(list))
        }
    };
    Ok(Edit { path, value })
}

/// Checks the configuration like the next start will, which corrects some values. One that is part
/// of the change has to be right by itself.
fn check_with(config: &PumpkinConfig, edits: &[Edit]) -> Result<(), String> {
    let Err(problem) = config.check() else {
        return Ok(());
    };
    let as_written = tree_of(config).map_err(|error| error.to_string())?;
    let mut corrected: PumpkinConfig = Value::Table(as_written.clone())
        .try_into()
        .map_err(|_| problem.clone())?;
    corrected.correct();
    let used = tree_of(&corrected).map_err(|error| error.to_string())?;
    let is_part = |path: Vec<String>| {
        edits
            .iter()
            .any(|edit| path.starts_with(&edit.path) || edit.path.starts_with(&path))
    };
    let is_fine = corrected.check().is_ok()
        && !tree::differences(&as_written, &used)
            .into_iter()
            .any(is_part);
    if is_fine { Ok(()) } else { Err(problem) }
}

/// Reads the changed text like the next start will, and makes sure that it says what was asked for
/// and nothing else has changed.
fn check_result(
    text: &str,
    before: &Table,
    edits: &[Edit],
    nodes: &[Node],
    changes: &[Change],
) -> Result<Table, SettingsError> {
    // The reader of the file words it for a whole file, `check` for the one setting.
    let mut wanted = before.clone();
    for edit in edits {
        tree::set(&mut wanted, &edit.path, edit.value.clone());
    }
    if let Ok(config) = Value::Table(wanted).try_into::<PumpkinConfig>() {
        check_with(&config, edits)?;
        let used = tree_of(&config).map_err(|error| error.to_string())?;
        let unused = |edit: &&Edit| edit.value.is_some() && tree::get(&used, &edit.path).is_none();
        if let Some(edit) = edits.iter().find(unused) {
            return Err(format!(
                "{} isn't used with the other settings as they are.",
                path::join(&edit.path)
            )
            .into());
        }
    }
    let (config, after) = written(text).map_err(|mistake| {
        // The value is the mistake, everything else was fine before.
        match (nodes, changes) {
            ([node], [change]) if matches!(node.kind(), Kind::Text(Some(_))) => value::refuse(
                node,
                match &change.to {
                    To::Value(text) => Some(text),
                    _ => None,
                },
            ),
            _ => format!("That can't be used: {mistake}."),
        }
    })?;
    check_with(&config, edits)?;
    let strange = tree::differences(before, &after).into_iter().find(|path| {
        !edits.iter().any(|edit| {
            // Another choice can bring settings along that stand beside it.
            path.starts_with(&edit.path)
                || edit.path.starts_with(path)
                || (path.split_last().map(|(_, section)| section)
                    == edit.path.split_last().map(|(_, section)| section)
                    && (tree::get(before, path).is_none() || tree::get(&after, path).is_none()))
        })
    });
    strange.map_or(Ok(after), |path| {
        Err(format!(
            "This would change {} too, because of how the file is written. Please change it there.",
            path::join(&path)
        )
        .into())
    })
}

fn result(file: &SettingsFile, node: &Node, old: &Table, new: &Table) -> Changed {
    let path = node.path();
    let show = |values: &Table| match tree::get(values, &node.path) {
        // For a name that was added to or removed from an open section.
        Some(Value::Table(entries)) => Shown::List(entries.keys().cloned().collect()),
        value => Shown::of(node, value),
    };
    Changed {
        effect: node.effect.unwrap_or(Effect::Restart),
        old: show(old),
        new: show(new),
        start_option: file.start_option(&path),
        path,
    }
}

fn paths(nodes: &[Node]) -> Vec<String> {
    nodes.iter().map(Node::path).collect()
}

fn log(who: &Actor, changes: &[Changed]) {
    for change in changes.iter().filter(|change| change.is_change()) {
        info!(
            "{} changed {} from {} to {} ({}).",
            value::escape(&who.name),
            change.path,
            change.old,
            change.new,
            change.effect
        );
    }
}
