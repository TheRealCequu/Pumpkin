//! `/phynix worlds`: the loaded worlds, and the settings that name worlds.

use std::sync::Arc;

use pumpkin_config::settings::{Change, To};
use pumpkin_data::dimension::Dimension;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::text::TextComponent;

use super::config::actor;
use super::page::{Page, fail, tell, value};
use super::regions::{busiest, go};
use super::{named, part};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::server::Server;
use crate::server::extra_worlds::EXTRA_WORLDS;
use crate::world::World;
use crate::world::region::threads::{is_called, plain_name};

pub const PART: &str = "worlds";

const SPAWN_WORLD: &str = "world.spawn_world";
const WHOLE_WORLDS: &str = "region_threading.whole_worlds";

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
                    Ok(()) if server.wait_until_gone(&world).await => {}
                    Ok(()) => return fail(&source, format!("{name} isn't unloaded yet."), PART),
                    Err(error) => return fail(&source, format!("{error}."), PART),
                }
                let text = done("Saved and unloaded", &name);
                let Some(entry) = server.extra_world_entry(&world) else {
                    return tell(&source, text, PART);
                };
                Page::new("Unloaded")
                    .line(text)
                    .text("It comes back at the next start.")
                    .button(
                        "Don't load it any more",
                        "Takes it out of the settings. Its files stay",
                        format!("worlds forget {entry}"),
                    )
                    .back(PART)
                    .show(&source);
            });
            Ok(1)
        }))
        .then(named(
            PART,
            "load",
            Server::worlds_to_load,
            |context, name| Ok(open(context, name, false)),
        ))
        .then(named(
            PART,
            "create",
            |_| Vec::new(),
            |context, name| Ok(open(context, name, true)),
        ))
        .then(named(
            PART,
            "forget",
            |server| server.list_in_file(EXTRA_WORLDS),
            |context, name| {
                Ok(apart(context, name, |source, name| {
                    keep(source, EXTRA_WORLDS, To::Without(name.to_string()))?;
                    Ok(value(name).add_child(TextComponent::text(
                        " isn't loaded at the next start any more. Its files stay.",
                    )))
                }))
            },
        ))
        .then(named(PART, "whole", names, |context, name| {
            Ok(set_whole(context, name, true))
        }))
        .then(named(PART, "split", names, |context, name| {
            Ok(set_whole(context, name, false))
        }))
        .then(named(PART, "spawn", names, |context, name| {
            let Some(world) = find(context, name) else {
                return Ok(0);
            };
            Ok(apart(context, name, move |source, name| {
                let world = source.server().name_of_world(&world);
                keep(source, SPAWN_WORLD, To::Value(world))?;
                Ok(value(name).add_child(TextComponent::text(
                    " is where new players start now, and dead ones without a bed. /setworldspawn sets the place in it.",
                )))
            }))
        }))
}

fn done(what: &str, world: &str) -> TextComponent {
    TextComponent::text(format!("{what}: ")).add_child(value(world))
}

fn show(context: &CommandContext) -> i32 {
    let source = context.source.clone();
    context
        .server()
        .spawn_task(blocking(move || show_worlds(&source)));
    context.server().worlds.load().len() as i32
}

/// Looks for the files of worlds, which can take a while.
fn show_worlds(source: &CommandSource) {
    let server = source.server();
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
                "{lowest:.1} TPS, {} players, {} entities, {}",
                world.players.load().len(),
                world.entities.load().len(),
                if world.regions.is_whole() {
                    "in one piece".to_string()
                } else {
                    format!("{} regions", own.len())
                }
            ),
        );
    }
    let waiting = server.worlds_to_load();
    for name in &waiting {
        page = page.fact(name, "not loaded").button(
            format!("Load {name}"),
            "Now and at every start",
            format!("worlds load {name}"),
        );
    }
    let loaded: Vec<_> = worlds
        .iter()
        .filter_map(|world| server.extra_world_entry(world))
        .collect();
    for name in server.list_in_file(EXTRA_WORLDS) {
        if !loaded.contains(&name) && !waiting.iter().any(|other| other == name.trim()) {
            page = page.fact(&name, "its files are missing").button(
                format!("Forget {name}"),
                "Takes it out of the settings",
                format!("worlds forget {name}"),
            );
        }
    }
    for (number, world) in worlds.iter().enumerate() {
        let name = server.name_of_world(world);
        page = page
            .button(
                format!("Teleport to {name}"),
                "",
                format!("worlds teleport {name}"),
            )
            .button(format!("Save {name}"), "", format!("worlds save {name}"))
            .button(
                format!("Spawn in {name}"),
                "New players start there, and dead ones without a bed",
                format!("worlds spawn {name}"),
            );
        page = if world.regions.is_whole() {
            page.button(
                format!("Split {name}"),
                "Lets its regions run on their own again, after a restart",
                format!("worlds split {name}"),
            )
        } else {
            page.button(
                format!("Keep {name} whole"),
                "Runs it in one piece on a thread of its own, after a restart",
                format!("worlds whole {name}"),
            )
        };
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
        .show(source);
}

fn names(server: &Server) -> Vec<String> {
    let worlds = server.worlds.load();
    worlds
        .iter()
        .filter(|world| !world.is_unloading())
        .map(|world| server.name_of_world(world))
        .collect()
}

fn named_world(server: &Server, name: &str) -> Option<Arc<World>> {
    server
        .worlds
        .load()
        .iter()
        .find(|world| !world.is_unloading() && server.name_of_world(world) == name)
        .cloned()
        .or_else(|| server.get_world_by_name(name))
}

fn find(context: &CommandContext, name: &str) -> Option<Arc<World>> {
    let world = named_world(context.server(), name);
    if world.is_none() {
        fail(
            &context.source,
            format!("There is no world called {name}."),
            PART,
        );
    }
    world
}

/// Loads a world, or makes a new one, and has it loaded at every start. `text` is its name and
/// maybe the dimension.
fn open(context: &CommandContext, text: &str, new: bool) -> i32 {
    apart(context, text, move |source, text| {
        let server = source.server();
        let world = if new {
            create(server, text)?
        } else {
            server.load_saved_world(text)?
        };
        let name = server.name_of_world(&world);
        if world.is_in_main_folder() {
            return Ok(done("Loaded", &name));
        }
        let kept = if server.extra_world_entry(&world).is_some() {
            Ok(())
        } else {
            keep(source, EXTRA_WORLDS, To::With(text.to_string()))
        };
        Ok(
            done("Loaded", &name).add_child(TextComponent::text(match kept {
                Ok(()) => "\nIt is loaded at every start now.".to_string(),
                Err(error) => format!("\nIt won't be loaded at the next start: {error}"),
            })),
        )
    })
}

fn create(server: &Arc<Server>, text: &str) -> Result<Arc<World>, String> {
    let (name, dimension) = server.world_and_dimension(text);
    let dimension = dimension.unwrap_or(Dimension::OVERWORLD);
    if server.saved_dimensions(&name)?.contains(&dimension) {
        return Err(format!("There is a world called {name} already."));
    }
    server
        .check_seed_of(&name, &dimension)
        .and_then(|()| server.create_world(name.clone(), dimension))
        .map_err(|error| format!("{name} isn't loaded: {error}."))
}

/// Has a world run as one region, or split again.
fn set_whole(context: &CommandContext, name: &str, whole: bool) -> i32 {
    let Some(world) = find(context, name) else {
        return 0;
    };
    apart(context, name, move |source, name| {
        let to = if whole {
            To::With(world.own_name().to_string())
        } else {
            // It can be spelled in another way there.
            let entry = source
                .server()
                .list_in_file(WHOLE_WORLDS)
                .into_iter()
                .find(|entry| is_called(&world, &plain_name(entry)))
                .ok_or_else(|| format!("{WHOLE_WORLDS} doesn't have {name} in it."))?;
            To::Without(entry)
        };
        keep(source, WHOLE_WORLDS, to)?;
        // The setting counts for all dimensions of an extra world.
        Ok(
            value(world.own_name()).add_child(TextComponent::text(if whole {
                " runs in one piece on a thread of its own after the next restart."
            } else {
                " is split into regions after the next restart."
            })),
        )
    })
}

/// Changes a setting for a world.
fn keep(source: &CommandSource, setting: &str, to: To) -> Result<(), String> {
    source
        .server()
        .change_settings(&actor(source), &[Change::new(setting, to)])
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Does what reads or writes files away from the ticks, and tells the source how it went.
fn apart(
    context: &CommandContext,
    name: &str,
    work: impl FnOnce(&CommandSource, &str) -> Result<TextComponent, String> + Send + 'static,
) -> i32 {
    let source = context.source.clone();
    let name = name.to_string();
    context.server().spawn_task(async move {
        blocking(move || match work(&source, &name) {
            Ok(text) => tell(&source, text, PART),
            Err(problem) => fail(&source, problem, PART),
        })
        .await;
    });
    1
}

async fn blocking(work: impl FnOnce() + Send + 'static) {
    if let Err(error) = tokio::task::spawn_blocking(work).await {
        tracing::error!("Changing a world failed: {error}");
    }
}
