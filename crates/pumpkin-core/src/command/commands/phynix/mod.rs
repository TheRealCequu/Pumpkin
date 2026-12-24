//! `/phynix`: shows and changes everything about the server.
//!
//! A part of it is a module that builds a [`Page`]. Java players get it as a dialog, the console
//! and Bedrock players as text. Buttons run the same commands somebody can type, and what an older
//! command does already is left to that command.

use std::borrow::Cow;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::{TextComponent, click::ClickEvent, hover::HoverEvent};

use crate::command::argument_builder::{
    ArgumentBuilder, LiteralArgumentBuilder, argument, command, literal,
};
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::{CommandSource, Origin};
use crate::command::node::CommandExecutorResult;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::server::Server;

use access::{Need, may};
use page::{Page, close, value};

mod access;
mod benchmark;
mod config;
pub mod menu;
mod page;
mod performance;
mod players;
mod plugins;
mod regions;
mod server;
#[cfg(test)]
mod tests;
mod worlds;

pub use access::may_change_plugins;
pub use config::{hide_secret, works_without_pause};

const DESCRIPTION: &str = "Shows and changes everything about the server.";
const PERMISSION: &str = "pumpkin:command.phynix";
pub const NAME: &str = "phynix";
pub const ALIASES: &[&str] = &["version", "ver", "about", "pumpkin"];
const PARTS: [&str; 8] = [
    config::PART,
    regions::PART,
    worlds::PART,
    plugins::PART,
    performance::PART,
    players::PART,
    server::PART,
    benchmark::PART,
];

const VERSION: &str = env!("CARGO_PKG_VERSION");
const GIT_HASH: &str = env!("GIT_HASH");
const GIT_HASH_FULL: &str = env!("GIT_HASH_FULL");

/// How far back the numbers about ticks go.
const WINDOW: Duration = Duration::from_secs(15);
const CONFIRM: &str = "confirm";
const TARGET: &str = "name";

static STARTED: OnceLock<Instant> = OnceLock::new();

fn overview(context: &CommandContext) -> i32 {
    let server = context.server();
    Page::new("Phynix")
        .line(version())
        .line(super::tps::summary(
            server,
            &server
                .region_threads()
                .map(|threads| threads.reports(WINDOW))
                .unwrap_or_default(),
        ))
        .button(
            "Settings",
            "Everything the server can be told",
            config::PART,
        )
        .button(
            "Players",
            "Teleport, kick, ban, operators, whitelist",
            players::PART,
        )
        .button("Worlds", "Load, unload, save, teleport", worlds::PART)
        .button("Regions", "What runs where, and how fast", regions::PART)
        .button(
            "Performance",
            "What the server is busy with",
            performance::PART,
        )
        .button("Plugins", "Load and unload", plugins::PART)
        .button("Server", "Save, reload, stop", server::PART)
        .button("Benchmark", "Measures the server", benchmark::PART)
        .show(&context.source);
    1
}

fn version() -> TextComponent {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let version = format!("{VERSION} ({GIT_HASH}, {profile})");
    let copied = format!("Phynix {VERSION} ({GIT_HASH_FULL}, {profile})");
    TextComponent::text("Phynix ")
        .add_child(
            value(version)
                .hover_event(HoverEvent::show_text(TextComponent::text(format!(
                    "Commit {GIT_HASH_FULL}\nClick to copy"
                ))))
                .click_event(ClickEvent::CopyToClipboard {
                    value: copied.into(),
                }),
        )
        .add_child(TextComponent::text("\nMinecraft "))
        .add_child(value(CURRENT_MC_VERSION.to_string()))
        .add_child(TextComponent::text(", protocol "))
        .add_child(value(CURRENT_MC_VERSION.protocol_version().to_string()))
        .add_child(TextComponent::text("\nBased on Pumpkin (GPL-3.0)\n"))
        .add_child(link("[GitHub]", "https://github.com/TheRealCequu/PhynixMC"))
        .add_child(TextComponent::text("  "))
        .add_child(link("[Pumpkin]", "https://github.com/Pumpkin-MC/Pumpkin"))
}

fn link(text: &'static str, url: &'static str) -> TextComponent {
    TextComponent::text(text)
        .underlined()
        .click_event(ClickEvent::OpenUrl {
            url: Cow::Borrowed(url),
        })
        .hover_event(HoverEvent::show_text(TextComponent::text(url)))
}

/// How long the server has been running.
fn uptime() -> String {
    let minutes = STARTED.get_or_init(Instant::now).elapsed().as_secs() / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h {minutes} min"),
    }
}

/// A part that any operator may look at.
fn part(
    name: &'static str,
    page: impl Fn(&CommandContext) -> i32 + Send + Sync + 'static,
) -> LiteralArgumentBuilder {
    literal(name)
        .requires(move |source: &CommandSource| may(source, name, Need::Look))
        .executes(move |context: &CommandContext| Ok(page(context)))
}

/// Something below a part that changes the server or moves the player.
fn action(part: &'static str, name: &'static str) -> LiteralArgumentBuilder {
    literal(name).requires(move |source: &CommandSource| may(source, part, Need::Change))
}

/// An action for one of the names that `names` lists. The name can contain spaces.
fn named(
    part: &'static str,
    name: &'static str,
    names: fn(&Server) -> Vec<String>,
    run: impl Fn(&CommandContext, &str) -> CommandExecutorResult + Send + Sync + 'static,
) -> LiteralArgumentBuilder {
    action(part, name).then(
        argument(TARGET, StringArgumentType::GreedyPhrase)
            .suggests(Names(names))
            .executes(move |context: &CommandContext| {
                let name = StringArgumentType::get(context, TARGET)?;
                run(context, name.trim())
            }),
    )
}

struct Names(fn(&Server) -> Vec<String>);

impl SuggestionProvider for Names {
    fn suggest(
        &self,
        context: &CommandContext,
        builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        builder
            .filter_and_suggest_iter((self.0)(context.server()))
            .build()
    }
}

/// Leaves something to the command that does it already, with the rights of the source. A plugin
/// can't take its place. Its answer is in the chat, so a menu makes room for it.
fn run(source: &CommandSource, line: &str) {
    close(source);
    source
        .server()
        .command_dispatcher
        .load()
        .handle_command(&source.clone().with_origin(Origin::Menu), line);
}

/// Like [`run`], for commands that ask Mojang about a name or write a list. Neither a region nor the
/// console waits for them.
fn run_apart(source: &CommandSource, line: String) {
    let source = source.clone();
    source.server().clone().spawn_task(async move {
        let running = tokio::task::spawn_blocking(move || run(&source, &line));
        if let Err(error) = running.await {
            tracing::error!("A command of the menu failed: {error}");
        }
    });
}

/// Asks before something that can't be undone. `command` is what does it.
fn ask(source: &CommandSource, question: impl Into<String>, command: &str, back: &str) {
    Page::new("Are you sure?")
        .text(question)
        .button("Yes", "Yes, do it", format!("{command} {CONFIRM}"))
        .back(back)
        .show(source);
}

/// The name in front of `confirm`, and whether that was there.
fn confirmed(name: &str) -> (&str, bool) {
    name.strip_suffix(CONFIRM)
        .filter(|name| name.ends_with(' '))
        .map_or((name, false), |name| (name.trim_end(), true))
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    STARTED.get_or_init(Instant::now);
    // `access::may` asks for much more than these, a permission is only there to be denied.
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::One),
    ));
    for part in PARTS {
        registry.register_permission_or_panic(Permission::new(
            &access::node(part),
            "A part of /phynix. Denying it takes the part away from an operator.",
            PermissionDefault::Op(PermissionLvl::One),
        ));
    }

    dispatcher.register_with_aliases(
        command(NAME, DESCRIPTION)
            .requires(|source: &CommandSource| may(source, "", Need::Look))
            .executes(|context: &CommandContext| Ok(overview(context)))
            .then(config::build())
            .then(regions::build())
            .then(worlds::build())
            .then(plugins::build())
            .then(performance::build())
            .then(players::build())
            .then(server::build())
            .then(benchmark::build()),
        ALIASES,
    );
}
