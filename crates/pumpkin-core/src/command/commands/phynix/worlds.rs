//! `/phynix worlds`: the loaded worlds.
//!
//! `region_threading.whole_worlds`, which worlds run as one region, gets its place here.

use std::sync::Arc;

use pumpkin_data::dimension::Dimension;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::text::TextComponent;

use super::page::{Page, fail, tell, value};
use super::regions::{busiest, go};
use super::{named, part};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder};
use crate::command::context::command_context::CommandContext;
use crate::command::node::CommandExecutorResult;
use crate::server::Server;
use crate::world::World;

pub const PART: &str = "worlds";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, show)
        .then(named(PART, "teleport", names, |context, name| {
            if let Some(world) = find(context, name) {
                let info = world.level_info.load();
                let spawn = Vector2::new(info.spawn_x, info.spawn_z);
                drop(info);
                go(&context.source, &world, spawn, PART);
            }
            Ok(1)
        }))
        .then(named(PART, "save", names, |context, name| {
            if let Some(world) = find(context, name) {
                let source = context.source.clone();
                context.server().spawn_task(async move {
                    let name = world.get_world_name();
                    match world.save().await {
                        Ok(()) => tell(&source, done("Saved", name), PART),
                        Err(error) => fail(&source, format!("{name} isn't saved: {error}"), PART),
                    }
                });
            }
            Ok(1)
        }))
        .then(named(PART, "unload", names, |context, name| {
            let (source, server) = (context.source.clone(), context.server().clone());
            let name = name.to_string();
            context.server().spawn_task(async move {
                match server.unload_world(&name).await {
                    Ok(()) => tell(&source, done("Saved and unloaded", &name), PART),
                    Err(error) => fail(&source, format!("{error}."), PART),
                }
            });
            Ok(1)
        }))
        .then(named(
            PART,
            "load",
            |_| Vec::new(),
            |context, name| open(context, name, false),
        ))
        .then(named(
            PART,
            "create",
            |_| Vec::new(),
            |context, name| open(context, name, true),
        ))
}

fn done(what: &str, world: &str) -> TextComponent {
    TextComponent::text(format!("{what}: ")).add_child(value(world))
}

fn show(context: &CommandContext) -> CommandExecutorResult {
    let server = context.server();
    let regions = busiest(server);
    let target = f64::from(server.tick_rate_manager.tickrate());
    let worlds = server.worlds.load();
    let mut page = Page::new("Worlds");
    for world in worlds.iter() {
        let own: Vec<_> = regions
            .iter()
            .filter(|region| Arc::ptr_eq(&region.world, world))
            .collect();
        let lowest = own
            .iter()
            .map(|region| region.stats.tps)
            .min_by(f64::total_cmp)
            .unwrap_or_else(|| server.get_tps().min(target));
        page = page.fact(
            &key(server, world),
            format!(
                "{lowest:.1} TPS, {} players, {} entities, {} regions",
                world.players.load().len(),
                world.entities.load().len(),
                own.len()
            ),
        );
    }
    for (number, world) in worlds.iter().enumerate() {
        let name = key(server, world);
        page = page
            .button(
                format!("Teleport to {name}"),
                "",
                format!("worlds teleport {name}"),
            )
            .button(format!("Save {name}"), "", format!("worlds save {name}"));
        if number > 0 {
            page = page.button(
                format!("Unload {name}"),
                "Saves it and takes it off the server. Nobody may be in it",
                format!("worlds unload {name}"),
            );
        }
    }
    page.argument("World")
        .submit("Load", "Loads a world that is there already", "worlds load")
        .submit(
            "Create",
            "Makes a new world. Add the_nether or the_end after the name for one of these",
            "worlds create",
        )
        .back("")
        .show(&context.source);
    Ok(worlds.len() as i32)
}

/// The shortest name that finds this world.
fn key(server: &Server, world: &Arc<World>) -> String {
    let short = world.get_world_name();
    let found = server.get_world_by_name(short);
    if found.is_some_and(|found| Arc::ptr_eq(&found, world)) {
        short.to_string()
    } else {
        world.dimension.minecraft_name.to_string()
    }
}

fn names(server: &Server) -> Vec<String> {
    let worlds = server.worlds.load();
    worlds.iter().map(|world| key(server, world)).collect()
}

fn find(context: &CommandContext, name: &str) -> Option<Arc<World>> {
    let world = context.server().get_world_by_name(name);
    if world.is_none() {
        fail(
            &context.source,
            format!("There is no world called {name}."),
            PART,
        );
    }
    world
}

/// Loads a world, or makes a new one. `text` is its name and maybe the dimension.
fn open(context: &CommandContext, text: &str, new: bool) -> CommandExecutorResult {
    let (name, dimension) = [
        (" the_nether", Dimension::THE_NETHER),
        (" the_end", Dimension::THE_END),
        (" overworld", Dimension::OVERWORLD),
    ]
    .into_iter()
    .find_map(|(ending, dimension)| Some((text.strip_suffix(ending)?, dimension)))
    .unwrap_or((text, Dimension::OVERWORLD));
    let name = name.trim().to_string();
    let source = &context.source;
    let server = context.server().clone();
    match server.has_world_files(&name) {
        None => {
            fail(source, "A world can't be called that.", PART);
            return Ok(0);
        }
        Some(false) if !new => {
            fail(
                source,
                format!("There are no files of a world called {name}."),
                PART,
            );
            return Ok(0);
        }
        Some(true) if new => {
            fail(
                source,
                format!("There is a world called {name} already."),
                PART,
            );
            return Ok(0);
        }
        Some(_) => {}
    }
    let source = source.clone();
    context.server().spawn_task(async move {
        let result = tokio::task::spawn_blocking({
            let name = name.clone();
            move || server.create_world(name, dimension)
        });
        match result.await {
            Ok(Ok(_)) => tell(&source, done("Loaded", &name), PART),
            Ok(Err(error)) => fail(&source, format!("{name} isn't loaded: {error}."), PART),
            Err(error) => {
                tracing::error!("Loading the world {name} failed: {error}");
                fail(&source, format!("{name} isn't loaded, see the log."), PART);
            }
        }
    });
    Ok(1)
}
