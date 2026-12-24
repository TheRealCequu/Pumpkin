//! `/phynix plugins`: what `/plugin` can do.

use super::page::Page;
use super::{action, ask, confirmed, named, part, run};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, literal};
use crate::command::context::command_context::CommandContext;
use crate::server::Server;

pub const PART: &str = "plugins";

pub fn build() -> LiteralArgumentBuilder {
    let hot_reload = |name, line: &'static str| {
        literal(name).executes(move |context: &CommandContext| {
            run(&context.source, line);
            Ok(1)
        })
    };
    part(PART, |context: &CommandContext| {
        let plugins = context.server().active_plugins();
        let mut page = Page::new("Plugins").fact("Loaded", plugins.len().to_string());
        for plugin in &plugins {
            let version = plugin.version.strip_prefix('v').unwrap_or(&plugin.version);
            page = page.fact(&format!("{} {version}", plugin.name), &*plugin.description);
        }
        for name in names(context.server()) {
            page = page.button(
                format!("Unload {name}"),
                "",
                format!("plugins unload {name}"),
            );
        }
        page.argument("File of a plugin")
            .submit("Load", "Loads a plugin from its file", "plugins load")
            .button(
                "Hot reload on",
                "Loads a plugin again when its file changes. Only for developing plugins",
                "plugins hotreload on",
            )
            .button("Hot reload off", "", "plugins hotreload off")
            .button(
                "Settings",
                "Permissions, signatures and memory of plugins",
                "config list plugins",
            )
            .back("")
            .show(&context.source);
        plugins.len() as i32
    })
    .then(named(
        PART,
        "load",
        |_| Vec::new(),
        |context, file| {
            run(&context.source, &format!("plugin load {file}"));
            Ok(1)
        },
    ))
    .then(named(PART, "unload", names, |context, name| {
        let (name, sure) = confirmed(name);
        if sure {
            run(&context.source, &format!("plugin unload {name}"));
        } else {
            ask(
                &context.source,
                format!("{name} stops and what it does is gone until it is loaded again."),
                &format!("plugins unload {name}"),
                PART,
            );
        }
        Ok(1)
    }))
    .then(
        action(PART, "hotreload")
            .then(hot_reload("on", "plugin hotreload enable"))
            .then(hot_reload("off", "plugin hotreload disable")),
    )
}

/// Those that the server can unload.
fn names(server: &Server) -> Vec<String> {
    let plugins = server.plugin_manager.active_plugins();
    plugins.into_iter().map(|plugin| plugin.name).collect()
}
