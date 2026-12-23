use std::time::Duration;

use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::{TextComponent, color::NamedColor};
use rustc_hash::FxHashMap;

use super::tps::{region_line, stats_text};
use crate::command::argument_builder::{ArgumentBuilder, command, literal};
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::EntityBase;
use crate::server::status::{VALUE, label, load_color, value};
use crate::world::region::Phase;

const DESCRIPTION: &str = "Shows what the region you are in spends its time on.";
const PERMISSION: &str = "pumpkin:command.regionprofile";
const WINDOW: Duration = Duration::from_secs(5);
const TOP_ENTRIES: usize = 10;
const MAX_REGIONS: usize = 20;

struct CurrentExecutor;

impl CommandExecutor for CurrentExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let player = context.source.player_or_err()?;
        let server = context.source.server();
        let world = player.world();
        let region = world.region_at(player.get_entity().chunk_pos.load());
        let target = f64::from(server.tick_rate_manager.tickrate());
        let budget = 1000.0 / target;

        let mut message = label("Region ")
            .add_child(value(region.id.to_string(), VALUE))
            .add_child(label(" in "))
            .add_child(value(world.get_world_name(), VALUE))
            .add_child(TextComponent::text("\n  "))
            .add_child(stats_text(
                &server.tick_stats(&world, &region, WINDOW),
                target,
            ));
        let active_chunks = world.active_chunks_of(&region);
        let entities = world.entities_of(&region);
        message = message.add_child(
            TextComponent::text(format!(
                "\n  {} chunks, {} players, {} entities",
                active_chunks.len(),
                world.players_of(&region).len(),
                entities.len()
            ))
            .color_named(NamedColor::Gray),
        );

        message = message.add_child(label("\nTime per tick"));
        for phase in Phase::ALL {
            let millis = region.phase_time(phase).as_secs_f64() * 1000.0;
            message = message
                .add_child(
                    TextComponent::text(format!("\n  {}: ", phase.name()))
                        .color_named(NamedColor::Gray),
                )
                .add_child(value(format!("{millis:.3}ms"), load_color(millis / budget)));
        }

        let entity_types = entities
            .iter()
            .map(|entity| entity.get_entity().entity_type.resource_name.to_owned());
        message = add_top(message, "\nEntities", entity_types);
        let block_entities = world.block_entities_to_tick(&active_chunks);
        let block_entity_types = block_entities.iter().map(|entity| {
            let name = entity.resource_location();
            name.strip_prefix("minecraft:").unwrap_or(name).to_owned()
        });
        message = add_top(message, "\nTicking block entities", block_entity_types);

        context.source.send_message(message);
        Ok(1)
    }
}

fn add_top(
    message: TextComponent,
    title: &'static str,
    names: impl Iterator<Item = String>,
) -> TextComponent {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut message = message.add_child(label(title));
    if counts.is_empty() {
        message = message.add_child(TextComponent::text("\n  none").color_named(NamedColor::Gray));
    }
    for (name, count) in counts.into_iter().take(TOP_ENTRIES) {
        message = message
            .add_child(TextComponent::text(format!("\n  {name}: ")).color_named(NamedColor::Gray))
            .add_child(value(count.to_string(), VALUE));
    }
    message
}

struct AllExecutor;

impl CommandExecutor for AllExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.source.server();
        let Some(threads) = server.region_threads() else {
            context
                .source
                .send_message(TextComponent::text("Region threading is off."));
            return Ok(0);
        };
        let target = f64::from(server.tick_rate_manager.tickrate());
        let mut regions = threads.reports(WINDOW);
        regions.sort_by(|a, b| b.stats.utilisation.total_cmp(&a.stats.utilisation));
        context
            .source
            .send_message(label("Regions: ").add_child(value(regions.len().to_string(), VALUE)));
        for region in regions.iter().take(MAX_REGIONS) {
            context.source.send_message(region_line(region, target));
        }
        Ok(regions.len() as i32)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));
    dispatcher.register(
        command("regionprofile", DESCRIPTION)
            .requires(PERMISSION)
            .executes(CurrentExecutor)
            .then(literal("all").executes(AllExecutor)),
    );
}
