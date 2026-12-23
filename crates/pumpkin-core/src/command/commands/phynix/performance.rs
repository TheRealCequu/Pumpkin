//! `/phynix performance`: what the server is busy with, and what keeps it fast.

use std::sync::{Arc, atomic::Ordering::Relaxed};

use rustc_hash::FxHashMap;

use super::page::Page;
use super::regions::busiest;
use super::{CONFIRM, action, ask, part, run};
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, literal};
use crate::command::commands::tps::summary;
use crate::command::context::command_context::CommandContext;
use crate::world::World;

pub const PART: &str = "performance";
const TOP: usize = 10;
const TOP_REGIONS: usize = 5;

/// What can be cleared, how it is called, and its entity type.
const CLEARABLE: [(&str, &str, &str); 4] = [
    ("items", "dropped items", "minecraft:item"),
    ("experience", "experience orbs", "minecraft:experience_orb"),
    ("arrows", "arrows", "minecraft:arrow"),
    ("tnt", "ignited TNT", "minecraft:tnt"),
];

pub fn build() -> LiteralArgumentBuilder {
    let mut clear = action(PART, "clear");
    for (name, what, entity_type) in CLEARABLE {
        clear = clear.then(
            literal(name)
                .executes(move |context: &CommandContext| {
                    let count = count_types(context).get(entity_type).copied().unwrap_or(0);
                    ask(
                        &context.source,
                        format!("{count} {what} in all worlds disappear for good."),
                        &format!("performance clear {name}"),
                        PART,
                    );
                    Ok(1)
                })
                .then(literal(CONFIRM).executes(move |context: &CommandContext| {
                    run(&context.source, &format!("kill @e[type={entity_type}]"));
                    Ok(1)
                })),
        );
    }
    part(PART, show).then(clear)
}

/// How many entities of each type there are in all worlds.
fn count_types(context: &CommandContext) -> FxHashMap<String, usize> {
    let mut counts = FxHashMap::default();
    for world in context.server().worlds.load().iter() {
        for entity in world.entities.load().iter() {
            let name = entity.get_entity().entity_type.resource_name;
            *counts.entry(format!("minecraft:{name}")).or_default() += 1;
        }
    }
    counts
}

fn show(context: &CommandContext) -> i32 {
    let server = context.server();
    let mut regions = busiest(server);
    let mut page = Page::new("Performance").line(summary(server, &regions));

    let mut types: Vec<_> = count_types(context).into_iter().collect();
    types.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let entities: usize = types.iter().map(|(_, count)| count).sum();
    let most: Vec<_> = types
        .iter()
        .take(TOP)
        .map(|(name, count)| format!("{count} {}", name.trim_start_matches("minecraft:")))
        .collect();
    page = page.fact("Entities", entities.to_string());
    // Without a thread of its own, a world has no report.
    let has_report = |world: &Arc<World>| {
        let mut worlds = regions.iter().map(|region| &region.world);
        worlds.any(|other| Arc::ptr_eq(other, world))
    };
    let worlds = server.worlds.load();
    let resting = regions
        .iter()
        .map(|region| region.resting_entities)
        .chain(
            worlds
                .iter()
                .filter(|world| !has_report(world))
                .map(|world| world.regions.root.resting_entities.load(Relaxed)),
        )
        .sum::<usize>();
    page = page.fact("Resting, far from players", resting.to_string());
    if !most.is_empty() {
        page = page.fact("Most common", most.join(", "));
    }
    regions.sort_by_key(|region| std::cmp::Reverse(region.entities));
    for region in regions.iter().take(TOP_REGIONS) {
        page = page.fact(
            &format!(
                "Region {} in {}",
                region.id,
                server.name_of_world(&region.world)
            ),
            format!(
                "{} entities, {} rest",
                region.entities, region.resting_entities
            ),
        );
    }

    let settings = &server.advanced_config.performance;
    let switches = [
        (
            "Entity limits",
            settings.entities.limits.enabled,
            "entities.limits",
        ),
        (
            "Fewer entity ticks under load",
            settings.entities.tick_throttling.enabled,
            "entities.tick_throttling",
        ),
        (
            "Entities far from players rest",
            settings.entities.activation_range.enabled,
            "entities.activation_range",
        ),
        (
            "Fewer block entity ticks under load",
            settings.block_entities.tick_throttling.enabled,
            "block_entities.tick_throttling",
        ),
        (
            "Fewer redstone updates under load",
            settings.redstone.update_throttling.enabled,
            "redstone.update_throttling",
        ),
        (
            "Limit for redstone clocks",
            settings.redstone.activation_limit.enabled,
            "redstone.activation_limit",
        ),
        (
            "Lazy dropped items",
            settings.items.lazy_ticking.enabled,
            "items.lazy_ticking",
        ),
    ];
    for (name, on, section) in switches {
        let state = if on { "on" } else { "off" };
        page = page.button(
            format!("{name}: {state}"),
            "",
            format!("config list performance.{section}"),
        );
    }
    for (name, what, _) in CLEARABLE {
        page = page.button(
            format!("Clear {what}"),
            "",
            format!("performance clear {name}"),
        );
    }
    page.back("").show(&context.source);
    entities as i32
}
