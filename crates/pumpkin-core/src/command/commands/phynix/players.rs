//! `/phynix players`: who is online, and what can be done with them.

use std::sync::atomic::Ordering;

use super::page::{Page, fail};
use super::{action, ask, confirmed, named, part, run, run_apart};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::entity::EntityBase;
use crate::entity::player::Player;
use crate::server::Server;

pub const PART: &str = "players";

pub fn build() -> LiteralArgumentBuilder {
    /// One that goes on with the name of the player.
    fn simple(name: &'static str, line: &'static str) -> LiteralArgumentBuilder {
        named(PART, name, names, move |context, player| {
            run(&context.source, &format!("{line} {}", quoted(player)));
            Ok(1)
        })
    }
    /// The same for what changes a list. The player doesn't have to be online for these.
    fn listed(name: &'static str, line: &'static str) -> LiteralArgumentBuilder {
        named(PART, name, names, move |context, player| {
            run_apart(&context.source, format!("{line} {}", quoted(player)));
            Ok(1)
        })
    }
    part(PART, list)
        .then(named(PART, "show", names, |context, name| {
            Ok(show(&context.source, name))
        }))
        .then(simple("teleport", "tp"))
        .then(named(PART, "bring", names, |context, name| {
            run(&context.source, &format!("tp {} @s", quoted(name)));
            Ok(1)
        }))
        .then(simple("kick", "kick"))
        .then(named(PART, "ban", names, |context, name| {
            let (name, sure) = confirmed(name);
            if sure {
                run_apart(&context.source, format!("ban {}", quoted(name)));
            } else {
                ask(
                    &context.source,
                    format!("{name} has to leave and can't join any more."),
                    &format!("players ban {name}"),
                    &format!("players show {name}"),
                );
            }
            Ok(1)
        }))
        .then(listed("pardon", "pardon"))
        .then(listed("op", "op"))
        .then(listed("deop", "deop"))
        .then(
            action(PART, "whitelist")
                .then(listed("add", "whitelist add"))
                .then(listed("remove", "whitelist remove")),
        )
}

/// A name as other commands take it. Those of Bedrock players can contain spaces.
fn quoted(name: &str) -> String {
    let plain = |letter: char| letter.is_ascii_alphanumeric() || "_-.+".contains(letter);
    if name.chars().all(plain) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace(['"', '\\'], ""))
    }
}

fn names(server: &Server) -> Vec<String> {
    let players = server.get_all_players();
    players
        .iter()
        .map(|player| player.gameprofile.name.clone())
        .collect()
}

fn about(server: &Server, player: &Player) -> String {
    let world = player.world();
    let ping = player.ping.load(Ordering::Relaxed);
    let place = server.name_of_world(&world);
    if server.region_threads().is_none() {
        return format!("{ping} ms, in {place}");
    }
    let region = world.region_at(player.get_entity().chunk_pos.load());
    format!("{ping} ms, in {place}, region {}", region.id)
}

fn list(context: &CommandContext) -> i32 {
    let server = context.server();
    let players = server.get_all_players();
    let mut page = Page::new("Players").fact("Online", players.len().to_string());
    for player in &players {
        let name = &player.gameprofile.name;
        page = page.button(name, about(server, player), format!("players show {name}"));
    }
    page.button(
        "Whitelist and joining",
        "The settings white_list, enforce_whitelist and more",
        "config list general",
    )
    .back("")
    .show(&context.source);
    players.len() as i32
}

fn show(source: &CommandSource, name: &str) -> i32 {
    let server = source.server();
    let Some(player) = server.get_player_by_name(name) else {
        fail(source, format!("{name} is not online."), PART);
        return 0;
    };
    let name = &player.gameprofile.name;
    let operator = server
        .data
        .operator_config
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_entry(&player.gameprofile.id)
        .map(|entry| entry.level as u8);
    let whitelisted = server
        .data
        .whitelist_config
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_whitelisted(&player.gameprofile);
    let mut page = Page::new(name)
        .fact("Connection", about(server, &player))
        .fact(
            "Operator",
            operator.map_or_else(|| "no".to_string(), |level| format!("level {level}")),
        )
        .fact("On the whitelist", if whitelisted { "yes" } else { "no" })
        .button("Teleport to them", "", format!("players teleport {name}"))
        .button("Bring them here", "", format!("players bring {name}"))
        .button(
            "Kick",
            "They can join again",
            format!("players kick {name}"),
        )
        .button(
            "Ban",
            "They can't join any more",
            format!("players ban {name}"),
        );
    page = if operator.is_some() {
        page.button("Take operator away", "", format!("players deop {name}"))
    } else {
        page.button(
            "Make operator",
            "They can use all commands then",
            format!("players op {name}"),
        )
    };
    page = if whitelisted {
        page.button(
            "Off the whitelist",
            "",
            format!("players whitelist remove {name}"),
        )
    } else {
        page.button(
            "On the whitelist",
            "",
            format!("players whitelist add {name}"),
        )
    };
    page.back(PART).show(source);
    1
}
