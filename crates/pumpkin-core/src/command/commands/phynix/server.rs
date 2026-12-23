//! `/phynix server`: the server as a whole.

use super::page::Page;
use super::{action, ask, part, run, uptime, version};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, literal};
use crate::command::context::command_context::CommandContext;

pub const PART: &str = "server";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, |context: &CommandContext| {
        Page::new("Server")
            .line(version())
            .fact("Running for", uptime())
            .button("Save", "Saves all worlds and players", "server save")
            .button(
                "Reload datapacks",
                "Loads recipes, functions and so on again",
                "server reload",
            )
            .button(
                "Stop",
                "Saves everything and stops the server",
                "server stop",
            )
            .back("")
            .show(&context.source);
        Ok(1)
    })
    .then(action(PART, "save").executes(|context: &CommandContext| {
        run(&context.source, "save-all");
        Ok(1)
    }))
    .then(action(PART, "reload").executes(|context: &CommandContext| {
        run(&context.source, "reload");
        Ok(1)
    }))
    .then(
        action(PART, "stop")
            .executes(|context: &CommandContext| {
                let players = context.server().get_player_count();
                ask(
                    &context.source,
                    format!("The server saves everything and stops. Players online: {players}."),
                    "server stop",
                    PART,
                );
                Ok(1)
            })
            .then(
                literal(super::CONFIRM).executes(|context: &CommandContext| {
                    run(&context.source, "stop");
                    Ok(1)
                }),
            ),
    )
}
