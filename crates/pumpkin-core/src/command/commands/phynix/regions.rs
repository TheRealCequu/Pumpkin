//! `/phynix regions`: the regions, how fast they run and where they are.

use pumpkin_data::BlockState;
use pumpkin_data::dimension::Dimension;
use pumpkin_util::math::{vector2::Vector2, vector3::Vector3};
use pumpkin_util::text::TextComponent;
use pumpkin_world::chunk::ChunkData;

use super::access::{Need, may};
use super::page::{Page, close, fail, value};
use super::{WINDOW, action, part};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, argument};
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::commands::tps::region_line;
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::command::node::CommandExecutorResult;
use crate::server::Server;
use crate::world::World;
use crate::world::region::threads::RegionReport;
use std::sync::Arc;

pub const PART: &str = "regions";
const MAX_REGIONS: usize = 10;
const ID: &str = "id";
const WORLD: &str = "world";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, show).then(
        action(PART, "teleport").then(
            argument(ID, IntegerArgumentType::with_min(0))
                .executes(teleport)
                .then(argument(WORLD, StringArgumentType::GreedyPhrase).executes(teleport)),
        ),
    )
}

/// All regions, the busiest first.
pub fn busiest(server: &Server) -> Vec<RegionReport> {
    let mut regions = server
        .region_threads()
        .map(|threads| threads.reports(WINDOW))
        .unwrap_or_default();
    regions.sort_by(|a, b| b.stats.utilisation.total_cmp(&a.stats.utilisation));
    regions
}

fn show(context: &CommandContext) -> i32 {
    let server = context.server();
    let mut page = Page::new("Regions").line(TextComponent::text(
        "A region is an area with players that runs on its own, so a slow one doesn't slow down the others.",
    ));
    let regions = busiest(server);
    if let Some(threads) = server.region_threads() {
        page = page
            .fact("Threads", threads.thread_count().to_string())
            .fact("Regions", regions.len().to_string());
    } else {
        page = page.text("Region threading is off, everything runs together.");
    }
    let target = f64::from(server.tick_rate_manager.tickrate());
    for region in regions.iter().take(MAX_REGIONS) {
        page = page.line(region_line(server, region, target));
    }
    for region in regions.iter().take(MAX_REGIONS) {
        let name = server.name_of_world(&region.world);
        page = if region.world.regions.is_whole() {
            page.button(
                format!("Teleport to {name}"),
                "",
                format!("worlds teleport {name}"),
            )
        } else {
            page.button(
                format!("Teleport to region {} in {name}", region.id),
                "",
                format!("regions teleport {} {name}", region.id),
            )
        };
    }
    page.button(
        "Settings",
        "Number of threads, or no regions at all",
        "config list region_threading",
    )
    .back("")
    .show(&context.source);
    regions.len() as i32
}

fn teleport(context: &CommandContext) -> CommandExecutorResult {
    let id = IntegerArgumentType::get(context, ID)?;
    let server = context.server();
    let world = StringArgumentType::get(context, WORLD).ok().map(str::trim);
    // Every world counts its regions on its own.
    let mut regions = busiest(server).into_iter().filter(|region| {
        i64::try_from(region.id) == Ok(i64::from(id))
            && !region.world.regions.is_whole()
            && world.is_none_or(|name| server.name_of_world(&region.world) == name)
    });
    let Some(region) = regions.next() else {
        fail(&context.source, "There is no such region any more.", PART);
        return Ok(0);
    };
    if regions.next().is_some() {
        let problem = format!("Several worlds have a region {id}. Add the name of the world.");
        fail(&context.source, problem, PART);
        return Ok(0);
    }
    let block = Vector2::new((region.center.x << 4) | 7, (region.center.y << 4) | 7);
    go(&context.source, &region.world, block, PART);
    Ok(1)
}

/// Teleports the player who asks onto the ground at a place.
pub fn go(source: &CommandSource, world: &Arc<World>, block: Vector2<i32>, back: &'static str) {
    let Some(player) = source.as_player() else {
        fail(source, "Only a player can teleport.", back);
        return;
    };
    let world = world.clone();
    let source = source.clone();
    source.server().clone().spawn_task(async move {
        let chunk = Vector2::new(block.x >> 4, block.y >> 4);
        let ground = world.level.get_or_fetch_chunk(chunk, |chunk| {
            let mut columns: Vec<_> = (0..256)
                .map(|column| {
                    Vector2::new(block.x & !15 | column & 15, block.y & !15 | column >> 4)
                })
                .collect();
            columns.sort_by_key(|at| (at.x - block.x).pow(2) + (at.y - block.y).pow(2));
            columns
                .into_iter()
                .find_map(|at| Some((at, find_ground(chunk, at, &world.dimension)?)))
        });
        let Some((block, y)) = ground.await else {
            let problem = if world.is_unloading() {
                "This world is being unloaded."
            } else {
                "There is no ground to stand on."
            };
            fail(&source, problem, back);
            return;
        };
        let position = Vector3::new(
            f64::from(block.x) + 0.5,
            f64::from(y),
            f64::from(block.y) + 0.5,
        );
        // It can take a while until the chunk is there.
        if !may(&source, back, Need::Change) {
            return;
        }
        let name = source.server().name_of_world(&world);
        if player.teleport_world(world, position, None, None).await {
            close(&source);
            source.send_message(
                TextComponent::text("Teleported to ")
                    .add_child(value(format!("{name} {}, {y}, {}", block.x, block.y))),
            );
        } else {
            fail(&source, "Something has stopped the teleport.", back);
        }
    });
}

/// The height to stand at: above everything, or in the highest gap under a ceiling.
fn find_ground(chunk: &ChunkData, block: Vector2<i32>, dimension: &Dimension) -> Option<i32> {
    let state = |y| {
        let (x, z) = ((block.x & 15) as usize, (block.y & 15) as usize);
        let id = chunk.section.get_block_absolute_y(x, y, z);
        BlockState::from_id(id.unwrap_or_default())
    };
    let top = dimension.min_y + dimension.logical_height;
    let is_floor = |y: &i32| {
        if dimension.has_ceiling {
            state(*y).is_solid() && state(y + 1).is_air() && state(y + 2).is_air()
        } else {
            !state(*y).is_air()
        }
    };
    // The ceiling itself has air above it too.
    let highest = if dimension.has_ceiling { top - 8 } else { top };
    (dimension.min_y..highest)
        .rev()
        .find(is_floor)
        .map(|y| y + 1)
}
