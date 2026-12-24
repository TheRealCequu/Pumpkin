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
use crate::server::Server;
use crate::world::World;

pub const PART: &str = "worlds";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, show)
        .then(named(PART, "teleport", names, |context, name| {
            if let Some(world) = find(context, name) {
                let spawn = if world.dimension == Dimension::THE_END {
                    // The main island. The spawn point is far outside of it.
                    Vector2::new(0, 20)
                } else {
                    let info = world.folder_info.load();
                    Vector2::new(info.spawn_x, info.spawn_z)
                };
                go(&context.source, &world, spawn, PART);
            }
            Ok(1)
        }))
        .then(named(PART, "save", names, |context, name| {
            if let Some(world) = find(context, name) {
                let source = context.source.clone();
                context.server().spawn_task(async move {
                    let name = source.server().name_of_world(&world);
                    match world.save().await {
                        Ok(()) => tell(&source, done("Saved", &name), PART),
                        Err(error) => fail(&source, format!("{name} isn't saved: {error}"), PART),
                    }
                });
            }
            Ok(1)
        }))
        .then(named(PART, "unload", names, |context, name| {
            let Some(world) = find(context, name) else {
                return Ok(0);
            };
            let (source, server) = (context.source.clone(), context.server().clone());
            let name = name.to_string();
            context.server().spawn_task(async move {
                match server.unload(world.clone()).await {
                    Ok(()) if server.wait_until_gone(&world).await => {
                        tell(&source, done("Saved and unloaded", &name), PART);
                    }
                    Ok(()) => fail(&source, format!("{name} isn't unloaded yet."), PART),
                    Err(error) => fail(&source, format!("{error}."), PART),
                }
            });
            Ok(1)
        }))
        .then(named(
            PART,
            "load",
            |_| Vec::new(),
            |context, name| Ok(open(context, name, false)),
        ))
        .then(named(
            PART,
            "create",
            |_| Vec::new(),
            |context, name| Ok(open(context, name, true)),
        ))
}

fn done(what: &str, world: &str) -> TextComponent {
    TextComponent::text(format!("{what}: ")).add_child(value(world))
}

fn show(context: &CommandContext) -> i32 {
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
            &server.name_of_world(world),
            format!(
                "{lowest:.1} TPS, {} players, {} entities, {} regions",
                world.players.load().len(),
                world.entities.load().len(),
                own.len()
            ),
        );
    }
    for (number, world) in worlds.iter().enumerate() {
        let name = server.name_of_world(world);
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
    worlds.len() as i32
}

fn names(server: &Server) -> Vec<String> {
    let worlds = server.worlds.load();
    worlds
        .iter()
        .filter(|world| !world.is_unloading())
        .map(|world| server.name_of_world(world))
        .collect()
}

fn find(context: &CommandContext, name: &str) -> Option<Arc<World>> {
    let server = context.server();
    let worlds = server.worlds.load();
    let world = worlds
        .iter()
        .find(|world| !world.is_unloading() && server.name_of_world(world) == name)
        .cloned()
        .or_else(|| server.get_world_by_name(name));
    if world.is_none() {
        fail(
            &context.source,
            format!("There is no world called {name}."),
            PART,
        );
    }
    world
}

const DIMENSIONS: [Dimension; 3] = [
    Dimension::OVERWORLD,
    Dimension::THE_NETHER,
    Dimension::THE_END,
];

/// Splits the name of a world and the dimension after it. The dimensions of the main world are
/// called by the dimension alone.
fn name_and_dimension(server: &Server, text: &str) -> (String, Option<Dimension>) {
    for dimension in DIMENSIONS {
        let full = dimension.minecraft_name;
        let short = full.trim_start_matches("minecraft:");
        if text == full || text == short {
            return (
                server.basic_config.default_level_name.clone(),
                Some(dimension),
            );
        }
        let name = text.strip_suffix(full).or_else(|| text.strip_suffix(short));
        if let Some(name) = name.filter(|name| name.ends_with(' ')) {
            return (name.trim_end().to_string(), Some(dimension));
        }
    }
    (text.to_string(), None)
}

/// Loads a world, or makes a new one. `text` is its name and maybe the dimension.
fn open(context: &CommandContext, text: &str, new: bool) -> i32 {
    let server = context.server().clone();
    let source = context.source.clone();
    let (name, wanted) = name_and_dimension(&server, text);
    let text = text.to_string();
    context.server().spawn_task(async move {
        let creating = tokio::task::spawn_blocking({
            let (server, name) = (server.clone(), name.clone());
            move || {
                let saved = server.saved_dimensions(&name)?;
                let dimension = if new {
                    let dimension = wanted.unwrap_or(Dimension::OVERWORLD);
                    if saved.contains(&dimension) {
                        return Err(format!("There is a world called {name} already."));
                    }
                    dimension
                } else {
                    saved
                        .into_iter()
                        .find(|dimension| wanted.as_ref().is_none_or(|wanted| wanted == dimension))
                        .ok_or_else(|| format!("There are no files of a world called {text}."))?
                };
                server
                    .create_world(name.clone(), dimension)
                    .map_err(|error| format!("{name} isn't loaded: {error}."))
            }
        });
        match creating.await {
            Ok(Ok(world)) => tell(&source, done("Loaded", &server.name_of_world(&world)), PART),
            Ok(Err(problem)) => fail(&source, problem, PART),
            Err(error) => {
                tracing::error!("Loading the world {name} failed: {error}");
                fail(&source, format!("{name} isn't loaded, see the log."), PART);
            }
        }
    });
    1
}
