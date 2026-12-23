//! `/phynix regions`: the regions, how fast they run and where they are.

use pumpkin_util::math::{vector2::Vector2, vector3::Vector3};
use pumpkin_util::text::TextComponent;

use super::page::{Page, close, fail, tell, value};
use super::{WINDOW, action, part};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, argument};
use crate::command::argument_types::core::integer::IntegerArgumentType;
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

pub fn build() -> LiteralArgumentBuilder {
    part(PART, show).then(
        action(PART, "teleport")
            .then(argument(ID, IntegerArgumentType::with_min(0)).executes(teleport)),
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

fn show(context: &CommandContext) -> CommandExecutorResult {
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
        page = page.line(region_line(region, target));
    }
    for region in regions.iter().take(MAX_REGIONS) {
        page = page.button(
            format!("Teleport to region {}", region.id),
            "",
            format!("regions teleport {}", region.id),
        );
    }
    page.button(
        "Settings",
        "Number of threads, or no regions at all",
        "config list region_threading",
    )
    .back("")
    .show(&context.source);
    Ok(regions.len() as i32)
}

fn teleport(context: &CommandContext) -> CommandExecutorResult {
    let id = IntegerArgumentType::get(context, ID)?;
    let region = busiest(context.server())
        .into_iter()
        .find(|region| i64::try_from(region.id) == Ok(i64::from(id)));
    let Some(region) = region else {
        fail(&context.source, "There is no such region any more.", PART);
        return Ok(0);
    };
    let block = Vector2::new((region.center.x << 4) | 7, (region.center.y << 4) | 7);
    go(&context.source, &region.world, block, PART);
    Ok(1)
}

/// Teleports the player who asks onto the ground at a place.
pub fn go(source: &CommandSource, world: &Arc<World>, block: Vector2<i32>, back: &str) {
    /// Somewhere between the floor and the ceiling of the Nether.
    const FALLBACK_Y: i32 = 80;

    let Some(player) = source.as_player() else {
        fail(source, "Only a player can teleport.", back);
        return;
    };
    let y = world.spawn_y_at(block, FALLBACK_Y);
    let position = Vector3::new(
        f64::from(block.x) + 0.5,
        f64::from(y),
        f64::from(block.y) + 0.5,
    );
    let teleport = player.teleport_world(world.clone(), position, None, None);
    let name = world.get_world_name().to_string();
    let source = source.clone();
    source.server().clone().spawn_task(async move {
        if teleport.await {
            close(&source);
            source.send_message(
                TextComponent::text("Teleported to ")
                    .add_child(value(format!("{name} {}, {y}, {}", block.x, block.y))),
            );
        } else {
            tell(
                &source,
                TextComponent::text("A plugin has stopped the teleport."),
                "",
            );
        }
    });
}
