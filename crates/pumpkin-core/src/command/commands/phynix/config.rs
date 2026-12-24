//! `/phynix config`: every setting, from the configuration types.

use std::sync::Arc;

use pumpkin_config::settings::{
    Actor, Change, Changed, Effect, Entry, Kind, Section, Settings, SettingsError, Shown, To, View,
    is_secret, up_to_secret,
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::text::TextComponent;

use super::access::{Need, may};
use super::page::{Field, Input, Page, close, fact, fail, is_menu, quiet, tell, value};
use super::{ALIASES, NAME, menu};
use crate::command::CommandSender;
use crate::command::argument_builder::{
    ArgumentBuilder, LiteralArgumentBuilder, argument, literal,
};
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::command::node::CommandExecutorResult;
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::server::Server;

pub const PART: &str = "config";
/// The command of the button that sends the form of a section. The section comes after it.
pub const SAVE: &str = "config save ";

/// The page for the settings that are in no section.
const GENERAL: &str = "general";

const PATH: &str = "path";
const CHANGE: &str = "path value";
const WORDS: &str = "words";
const MAX_RESULTS: usize = 20;
const MAX_VALUE_LENGTH: usize = 60;

pub fn build() -> LiteralArgumentBuilder {
    let path = |finder| argument(PATH, StringArgumentType::GreedyPhrase).suggests(Paths(finder));
    let change = |to: fn(String) -> To| {
        argument(CHANGE, StringArgumentType::GreedyPhrase)
            .suggests(Values)
            .executes(move |context: &CommandContext| set(context, to))
    };
    let may_change = |source: &CommandSource| may(source, PART, Need::Change);
    let look = |context: &CommandContext| {
        let path = StringArgumentType::get(context, PATH)?;
        Ok(show(&context.source, path))
    };
    literal(PART)
        .requires(|source: &CommandSource| may(source, PART, Need::Look))
        .executes(|context: &CommandContext| Ok(show(&context.source, "")))
        .then(literal("list").then(path(true).executes(look)))
        .then(literal("get").then(path(true).executes(look)))
        .then(
            literal("search")
                .then(argument(WORDS, StringArgumentType::GreedyPhrase).executes(search)),
        )
        .then(literal("set").requires(may_change).then(change(To::Value)))
        .then(literal("add").requires(may_change).then(change(To::With)))
        .then(
            literal("remove")
                .requires(may_change)
                .then(change(To::Without)),
        )
        .then(
            literal("reset")
                .requires(may_change)
                .then(path(false).executes(|context: &CommandContext| {
                    let path = StringArgumentType::get(context, PATH)?.trim();
                    apply(&context.source, vec![Change::new(path, To::Default)], None);
                    Ok(1)
                })),
        )
        .then(
            literal("reload")
                .requires(may_change)
                .executes(|context: &CommandContext| {
                    reload(context);
                    Ok(1)
                }),
        )
}

/// Offers sections and settings.
struct Paths(bool);

impl SuggestionProvider for Paths {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        let typed = builder.remaining().to_string();
        let mut paths = context.server().settings().complete(&typed);
        if self.0 {
            // A section can be looked at too, not only what is in it.
            let sections: Vec<_> = paths
                .iter()
                .filter_map(|path| path.strip_suffix('.').map(str::to_string))
                .collect();
            paths.extend(sections);
            if GENERAL.starts_with(&typed) {
                paths.push(GENERAL.to_string());
            }
        }
        for path in paths {
            builder = builder.suggest(path);
        }
        builder.build()
    }
}

/// Offers a setting and then its values.
struct Values;

impl SuggestionProvider for Values {
    fn suggest(
        &self,
        context: &CommandContext,
        builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        let typed = builder.remaining().to_string();
        let Some((path, _)) = split(&typed) else {
            return Paths(false).suggest(context, builder);
        };
        // The values are ASCII or the client's own text, so this is where the value starts.
        let start = context.input.len() - typed.len() + path.len() + 1;
        let mut values = builder.create_offset(start);
        let typed = values.remaining_lowercase().to_string();
        for suggestion in context.server().settings().suggest(path) {
            if suggestion.to_lowercase().starts_with(&typed) {
                values = values.suggest(suggestion);
            }
        }
        values.build()
    }
}

/// Splits `path value`. A name in quotes can contain spaces.
fn split(text: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    let end = text.find(|letter: char| {
        quoted ^= letter == '"';
        letter.is_whitespace() && !quoted
    })?;
    Some((&text[..end], text[end..].trim()))
}

pub(super) fn actor(source: &CommandSource) -> Actor {
    Actor {
        name: match &source.output {
            CommandSender::Player(player) => player.gameprofile.name.clone(),
            _ => "Console".to_string(),
        },
        console: matches!(source.output, CommandSender::Console),
    }
}

/// Shows a section or a setting.
fn show(source: &CommandSource, path: &str) -> i32 {
    match page(source, path.trim(), None) {
        Ok(page) => {
            page.show(source);
            1
        }
        Err(error) => {
            fail(source, error.to_string(), PART);
            0
        }
    }
}

/// What is on the page of a section. The start page only has the sections.
fn entries(settings: &Settings<'_>, path: &str) -> Result<Vec<Entry>, SettingsError> {
    let mut entries = settings.list(if path == GENERAL { "" } else { path })?;
    if path.is_empty() {
        entries.retain(|entry| matches!(entry, Entry::Section(_)));
    } else if path == GENERAL {
        entries.retain(|entry| matches!(entry, Entry::Setting(_)));
    }
    Ok(entries)
}

/// A form that was sent and how that went.
struct Sent<'a> {
    result: Vec<TextComponent>,
    /// What was in the fields, to correct it.
    values: &'a [Change],
}

fn page(source: &CommandSource, path: &str, sent: Option<Sent<'_>>) -> Result<Page, SettingsError> {
    let server = source.server();
    let settings = server.settings();
    let entries = entries(&settings, path)?;
    let one = matches!(&entries[..], [Entry::Setting(view)] if view.setting.path == path);
    let mut page = Page::new(if path.is_empty() { "Settings" } else { path });
    let sent = sent.unwrap_or(Sent {
        result: Vec::new(),
        values: &[],
    });
    for line in sent.result {
        page = page.line(line);
    }
    if path.is_empty() {
        page = page
            .text("The settings are in phynix.toml. What you change here is written there.")
            .button(
                "General",
                "Game mode, whitelist, dimensions, ticks and more",
                format!("{PART} list {GENERAL}"),
            );
    }

    let mut is_form = false;
    let mut sections = Vec::new();
    for entry in entries {
        match entry {
            Entry::Section(section) => sections.push(section),
            Entry::Setting(view) => {
                page = page.line(describe(server, &view, !one, is_menu(source)));
                if may_edit(source, &settings, &view) {
                    let typed = sent
                        .values
                        .iter()
                        .find(|change| change.path == view.setting.path);
                    page = page.input(input(&view, typed));
                    is_form = true;
                }
            }
        }
    }
    if is_form {
        page = page.save(format!("{SAVE}{path}"));
    }
    for Section {
        path,
        description,
        open,
        settings,
    } in sections
    {
        if open && settings == 0 {
            page = page
                .line(value(format!("{path}: none")).add_child(quiet(format!("\n{description}"))));
            continue;
        }
        page = page.button(
            readable(name(&path)),
            description,
            format!("{PART} list {path}"),
        );
    }
    if is_form && one {
        page = page
            .hint("Changes it", format!("{PART} set {path} <value>"))
            .button(
                "Reset",
                "Back to the default",
                format!("{PART} reset {path}"),
            );
    }
    if path.is_empty() {
        page = page
            .argument("Search")
            .submit(
                "Search",
                "Finds settings by name and description",
                format!("{PART} search"),
            )
            .button(
                "Reload",
                "Takes over what you changed in phynix.toml",
                format!("{PART} reload"),
            )
            .back("");
    } else {
        page = page.back(parent(&settings, path));
    }
    Ok(page)
}

/// The command for the section around a path.
fn parent(settings: &Settings<'_>, path: &str) -> String {
    match cut(path).0 {
        "" if settings.get(path).is_ok() => format!("{PART} list {GENERAL}"),
        "" => PART.to_string(),
        section => format!("{PART} list {section}"),
    }
}

fn name(path: &str) -> &str {
    cut(path).1
}

/// The section and the name in a path. A name in quotes can contain dots.
fn cut(path: &str) -> (&str, &str) {
    let mut quoted = false;
    path.char_indices()
        .filter(|(_, letter)| {
            quoted ^= *letter == '"';
            *letter == '.' && !quoted
        })
        .last()
        .map_or(("", path), |(dot, _)| (&path[..dot], &path[dot + 1..]))
}

fn readable(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut letters = name.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Whether the source gets a field for the setting.
fn may_edit(source: &CommandSource, settings: &Settings<'_>, view: &View) -> bool {
    view.setting.kind != Kind::Records
        && view.start_option.is_none()
        && may(source, PART, Need::Change)
        && settings.may_change(&actor(source), &view.setting)
}

/// A setting with what there is to know about it. In a list it is short: the page of a menu says
/// which section it is, and that a change is active at once is only worth saying if it isn't.
fn describe(server: &Server, view: &View, in_list: bool, in_menu: bool) -> TextComponent {
    let setting = &view.setting;
    let name = if in_menu {
        name(&setting.path)
    } else {
        &setting.path
    };
    let mut text = fact(name, view.value.to_string());
    let mut notes = Vec::new();
    if !view.is_default {
        notes.push(format!("default: {}", view.default));
    }
    if let Some(waiting) = &view.waiting {
        notes.push(if setting.effect.is_live() {
            format!("{waiting} in the file, not in use")
        } else {
            format!("{waiting} after a restart")
        });
    }
    if let Some(now) = server.setting_until_restart(&setting.path) {
        notes.push(format!("a command has set it to {now} until the restart"));
    }
    if let Some(option) = view.start_option {
        notes.push(format!("set by the start option {option}"));
    }
    if setting.console_only {
        notes.push("console only".to_string());
    }
    if !notes.is_empty() {
        text = text.add_child(quiet(format!("  ({})", notes.join(", "))));
    }
    let mut details = format!("\n{}.", setting.description.trim_end_matches('.'));
    if !matches!(setting.kind, Kind::Switch | Kind::Text(None)) {
        details = format!("{details} Takes {}.", setting.kind);
    }
    if !in_list || setting.effect != Effect::Now {
        details = format!("{details} A change is {}.", setting.effect);
    }
    text.add_child(quiet(details))
}

/// What stands in the field of a setting, and what the form compares the answer with.
fn initial(shown: &Shown) -> String {
    match shown {
        Shown::Text(text) => text.clone(),
        Shown::List(values) => values.join("\n"),
        Shown::Unset | Shown::Hidden | Shown::Random => String::new(),
    }
}

/// The value the file has, since that is what a form changes.
const fn written(view: &View) -> &Shown {
    match &view.waiting {
        Some(waiting) => waiting,
        None => &view.value,
    }
}

fn input(view: &View, typed: Option<&Change>) -> Input {
    let setting = &view.setting;
    let shown = initial(written(view));
    let value = match typed.map(|change| &change.to) {
        Some(To::Value(typed)) if !setting.secret => typed.clone(),
        Some(To::Values(typed)) => typed.join("\n"),
        _ => shown.clone(),
    };
    let name = name(&setting.path);
    let label = match (&setting.kind, setting.secret) {
        (_, true) => format!("{name} (hidden, empty leaves it)"),
        (Kind::List(_), _) => format!("{name} (one per line)"),
        _ => name.to_string(),
    };
    Input {
        name: setting.path.clone(),
        label,
        shown,
        field: match &setting.kind {
            Kind::Switch if !setting.optional => Field::Switch(value == "true"),
            Kind::Switch => Field::Choice {
                names: vec!["true".to_string(), "false".to_string()],
                value,
            },
            Kind::Choice(choices) => Field::Choice {
                names: choices
                    .iter()
                    .map(|choice| choice.name.to_string())
                    .collect(),
                value,
            },
            kind => Field::Text {
                multiline: setting.multiline
                    || matches!(kind, Kind::List(_))
                    || value.contains('\n'),
                value,
            },
        },
    }
}

/// Changes what is different in the form of a section or a setting.
pub fn save_form(source: &Arc<CommandSource>, section: &str, form: &NbtCompound) {
    if !may(source, PART, Need::Change) {
        return close(source);
    }
    let settings = source.server().settings();
    let mut changes = Vec::new();
    if let Some(fields) = form.get_compound(menu::FIELDS) {
        for (key, field) in &fields.child_tags {
            let NbtTag::Compound(field) = field else {
                continue;
            };
            let view = field
                .get_string(menu::NAME)
                .and_then(|path| settings.get(path).ok());
            if let Some(view) = view.filter(|view| may_edit(source, &settings, view)) {
                let shown = field.get_string(menu::VALUE).unwrap_or_default();
                changes.extend(from_form(form, key, shown, &view));
            }
        }
    }
    if changes.is_empty() {
        let nothing = vec![TextComponent::text("Nothing was changed.")];
        return show_sent(source, section, nothing, &[]);
    }
    apply(source, changes, Some(section.to_string()));
}

/// The change a field asks for, if its value is another one than the form came with.
fn from_form(form: &NbtCompound, key: &str, shown: &str, view: &View) -> Option<Change> {
    let value = form
        .get_string(key)
        .map(|text| text.replace('\r', ""))
        .or_else(|| form.get_bool(key).map(|on| on.to_string()))?;
    if value == shown.replace('\r', "") {
        return None;
    }
    let to = if matches!(view.setting.kind, Kind::List(_)) {
        let lines = value.lines().map(str::trim).filter(|line| !line.is_empty());
        To::Values(lines.map(str::to_string).collect())
    } else if value.is_empty() && view.setting.optional {
        To::Default
    } else {
        To::Value(value)
    };
    Some(Change::new(view.setting.path.clone(), to))
}

fn show_sent(source: &CommandSource, section: &str, result: Vec<TextComponent>, values: &[Change]) {
    match page(source, section, Some(Sent { result, values })) {
        Ok(page) => page.show(source),
        Err(error) => fail(source, error.to_string(), PART),
    }
}

fn set(context: &CommandContext, to: fn(String) -> To) -> CommandExecutorResult {
    let text = StringArgumentType::get(context, CHANGE)?.trim();
    let Some((path, value)) = split(text) else {
        // Without a value it is the question what the value can be.
        return Ok(show(&context.source, text));
    };
    let value = if context
        .server()
        .settings()
        .get(path)
        .is_ok_and(|view| view.setting.multiline)
    {
        value.replace("\\n", "\n")
    } else {
        value.to_string()
    };
    apply(&context.source, vec![Change::new(path, to(value))], None);
    Ok(1)
}

/// Changes settings and says how it went, in the form of `section` if they come from there.
fn apply(source: &Arc<CommandSource>, changes: Vec<Change>, section: Option<String>) {
    write(source, move |source, server| {
        let result = server.change_settings(&actor(source), &changes);
        if let Some(section) = section {
            let (lines, values) = match &result {
                Ok(changed) => (report(changed), &[][..]),
                Err(error) => (
                    vec![TextComponent::text(error.to_string()).embers()],
                    &changes[..],
                ),
            };
            return show_sent(source, &section, lines, values);
        }
        let back = changes.first().map_or_else(
            || PART.to_string(),
            |change| parent(&server.settings(), &change.path),
        );
        match result {
            Ok(changed) => tell(source, join(report(&changed)), &back),
            Err(error) => fail(source, error.to_string(), &back),
        }
    });
}

fn reload(context: &CommandContext) {
    write(&context.source, |source, server| {
        match server.reload_settings(&actor(source)) {
            Ok(changed) if changed.is_empty() => tell(
                source,
                TextComponent::text("Nothing in phynix.toml has changed."),
                PART,
            ),
            Ok(changed) => tell(source, join(report(&changed)), PART),
            Err(error) => fail(source, error.to_string(), PART),
        }
    });
}

/// Does what writes the file away from the ticks and the network, if the source may still do it.
fn write(
    source: &Arc<CommandSource>,
    work: impl FnOnce(&Arc<CommandSource>, &Arc<Server>) + Send + 'static,
) {
    let source = source.clone();
    let server = source.server().clone();
    server.clone().spawn_task(async move {
        let done = tokio::task::spawn_blocking(move || {
            if may(&source, PART, Need::Change) {
                work(&source, &server);
            } else {
                close(&source);
            }
        });
        if let Err(error) = done.await {
            tracing::error!("Changing the settings failed: {error}");
        }
    });
}

fn report(changed: &[Changed]) -> Vec<TextComponent> {
    changed
        .iter()
        .map(|changed| {
            let line = fact(&changed.path, short(&changed.new));
            if !changed.is_change() {
                return line.add_child(quiet("  (as before)"));
            }
            let notes = changed.start_option.map_or_else(
                || format!("  (was {}, {})", short(&changed.old), changed.effect),
                |option| format!("  (in the file, but the start option comes first: {option})"),
            );
            line.add_child(quiet(notes))
        })
        .collect()
}

fn join(lines: Vec<TextComponent>) -> TextComponent {
    let mut text = TextComponent::empty();
    for (number, line) in lines.into_iter().enumerate() {
        if number > 0 {
            text = text.add_text("\n");
        }
        text = text.add_child(line);
    }
    text
}

fn short(shown: &Shown) -> String {
    let text = shown.to_string().replace('\n', " ");
    if text.chars().count() <= MAX_VALUE_LENGTH {
        return text;
    }
    text.chars()
        .take(MAX_VALUE_LENGTH)
        .chain("...".chars())
        .collect()
}

fn search(context: &CommandContext) -> CommandExecutorResult {
    let words = StringArgumentType::get(context, WORDS)?;
    let found = context.server().settings().search(words);
    let mut page = Page::new(format!("Settings with \"{words}\": {}", found.len()));
    if found.len() > MAX_RESULTS {
        page = page.text(format!(
            "The first {MAX_RESULTS} are here. One more word finds fewer."
        ));
    }
    for view in found.iter().take(MAX_RESULTS) {
        let path = &view.setting.path;
        page = page.button(
            format!("{path}: {}", short(&view.value)),
            view.setting.description,
            format!("{PART} get {path}"),
        );
    }
    page.back(PART).show(&context.source);
    Ok(found.len() as i32)
}

/// A command line for the log and for plugins, without a secret that `/phynix config` could have
/// got. It is also hidden if the command is misspelled, since the secret is there all the same.
pub fn hide_secret(line: &str) -> String {
    let is_config = |word: &&str| word.eq_ignore_ascii_case(PART);
    if !line
        .split_whitespace()
        .any(|word| is_name(word) || is_config(&word))
    {
        return line.to_string();
    }
    if let Some(shown) = up_to_secret(line) {
        return format!("{shown} <hidden>");
    }
    // A setting that doesn't exist can be a misspelled secret.
    let mut after_config = false;
    let mut after_verb = false;
    for word in line.split_whitespace() {
        if after_verb || (after_config && word.contains('.')) {
            if is_secret(word) == Some(false) {
                break;
            }
            let start = word.as_ptr() as usize - line.as_ptr() as usize;
            return format!("{}<hidden>", &line[..start]);
        }
        after_config |= is_config(&word);
        after_verb = after_config && ["set", "add", "remove"].contains(&word);
    }
    line.to_string()
}

/// Whether the line is a `/phynix` that only shows something, or saves or stops the server.
pub fn works_without_pause(line: &str) -> bool {
    let words: Vec<_> = line.split_whitespace().collect();
    match words[..] {
        [name] | [name, _] => is_name(name),
        [name, PART, action, ..] => is_name(name) && matches!(action, "list" | "get" | "search"),
        [name, super::server::PART, action, ..] => {
            is_name(name) && matches!(action, "save" | "stop")
        }
        _ => false,
    }
}

fn is_name(word: &str) -> bool {
    let word = word.trim_start_matches('/');
    std::iter::once(&NAME)
        .chain(ALIASES)
        .any(|name| word.eq_ignore_ascii_case(name))
}
