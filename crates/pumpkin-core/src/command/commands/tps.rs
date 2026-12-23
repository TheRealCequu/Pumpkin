use std::time::Duration;

use pumpkin_region::TickStats;
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::click::ClickEvent;
use pumpkin_util::text::hover::HoverEvent;
use pumpkin_util::text::{TextComponent, flame::SPARK};

use crate::command::argument_builder::{ArgumentBuilder, argument, command};
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::server::Server;
use crate::server::status::{gigabytes, load_color, tps_color, value};
use crate::world::region::threads::RegionReport;

const DESCRIPTION: &str = "Displays the server TPS and MSPT.";
const PERMISSION: &str = "pumpkin:command.tps";
const ARG_REGIONS: &str = "regions";
const DEFAULT_REGIONS: usize = 3;
const WINDOW: Duration = Duration::from_secs(15);
/// Regions have no height. This is above the ground in most places.
const TELEPORT_Y: i32 = 80;

struct TpsExecutor {
    has_count: bool,
}

impl CommandExecutor for TpsExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.source.server();
        let limit = if self.has_count {
            IntegerArgumentType::get(context, ARG_REGIONS)? as usize
        } else {
            DEFAULT_REGIONS
        };
        let target = f64::from(server.tick_rate_manager.tickrate());
        let server_tps = server.get_tps().min(target);
        let Some(threads) = server.region_threads() else {
            context.source.send_message(
                TextComponent::text("TPS: ")
                    .add_child(value(
                        format!("{server_tps:.1}"),
                        tps_color(server_tps, target),
                    ))
                    .add_child(TextComponent::text(" MSPT: "))
                    .add_child(value(
                        format!("{:.2}ms", server.get_mspt()),
                        load_color(server.get_mspt() * target / 1000.0),
                    )),
            );
            return Ok(server_tps as i32);
        };

        let mut regions = threads.reports(WINDOW);
        regions.sort_by(|a, b| b.stats.utilisation.total_cmp(&a.stats.utilisation));
        context.source.send_message(summary(server, &regions));
        for region in regions.iter().take(limit) {
            context
                .source
                .send_message(region_line(server, region, target));
        }
        Ok(lowest_and_median_tps(server, &regions)[0] as i32)
    }
}

fn lowest_and_median_tps(server: &Server, regions: &[RegionReport]) -> [f64; 2] {
    let mut tps: Vec<_> = regions.iter().map(|region| region.stats.tps).collect();
    tps.sort_by(f64::total_cmp);
    let of_the_server = || {
        let target = f64::from(server.tick_rate_manager.tickrate());
        server.get_tps().min(target)
    };
    [0, tps.len() / 2].map(|index| tps.get(index).copied().unwrap_or_else(of_the_server))
}

pub(super) fn summary(server: &Server, regions: &[RegionReport]) -> TextComponent {
    let [lowest, median] = lowest_and_median_tps(server, regions);
    let target = f64::from(server.tick_rate_manager.tickrate());
    let load = server.region_load(WINDOW);
    let memory = server.status_bars.memory();
    let tps = |tps: f64| value(format!("{tps:.2}"), tps_color(tps, target));
    TextComponent::text("Regions: ")
        .add_child(value(regions.len().to_string(), SPARK))
        .add_child(TextComponent::text("  Players: "))
        .add_child(value(server.get_player_count().to_string(), SPARK))
        .add_child(TextComponent::text("\nTPS lowest: "))
        .add_child(tps(lowest))
        .add_child(TextComponent::text("  median: "))
        .add_child(tps(median))
        .add_child(TextComponent::text("\nUtilisation: "))
        .add_child(value(
            format!("{:.1}%", load.used * 100.0),
            load_color(load.used / load.threads.max(1) as f64),
        ))
        .add_child(TextComponent::text(" of "))
        .add_child(value(format!("{}%", load.threads * 100), SPARK))
        .add_child(TextComponent::text("  Server tick: "))
        .add_child(value(format!("{:.2}ms", server.get_mspt()), SPARK))
        .add_child(TextComponent::text("\nMemory: "))
        .add_child(value(gigabytes(memory.used), load_color(memory.ratio())))
        .add_child(TextComponent::text(" of "))
        .add_child(value(gigabytes(memory.limit), SPARK))
}

pub(super) fn stats_text(stats: &TickStats, target: f64) -> TextComponent {
    value(
        format!("{:.2} TPS", stats.tps),
        tps_color(stats.tps, target),
    )
    .add_child(TextComponent::text("  "))
    .add_child(value(
        format!("{:.2}ms", stats.mspt),
        load_color(stats.mspt * target / 1000.0),
    ))
    .add_child(TextComponent::text("  "))
    .add_child(value(
        format!("{:.1}%", stats.utilisation * 100.0),
        load_color(stats.utilisation),
    ))
}

pub(super) fn region_line(server: &Server, region: &RegionReport, target: f64) -> TextComponent {
    let (x, z) = ((region.center.x << 4) | 7, (region.center.y << 4) | 7);
    let world = &region.world;
    let teleport = format!(
        "/execute in {} run tp @s {x} {TELEPORT_Y} {z}",
        world.dimension.minecraft_name
    );
    TextComponent::text("Region ")
        .add_child(value(region.id.to_string(), SPARK))
        .add_child(TextComponent::text(" in "))
        .add_child(value(server.name_of_world(world), SPARK))
        .add_child(TextComponent::text(" at "))
        .add_child(value(format!("{x}, {z}"), SPARK))
        .add_child(TextComponent::text("\n  "))
        .add_child(stats_text(&region.stats, target))
        .add_child(TextComponent::text(format!(
            "\n  {} chunks, {} players, {} entities",
            region.chunks, region.players, region.entities
        )))
        .hover_event(HoverEvent::show_text(TextComponent::text(
            "Click to teleport",
        )))
        .click_event(ClickEvent::RunCommand {
            command: teleport.into(),
        })
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("tps", DESCRIPTION)
            .requires(PERMISSION)
            .executes(TpsExecutor { has_count: false })
            .then(
                argument(ARG_REGIONS, IntegerArgumentType::with_min(0))
                    .executes(TpsExecutor { has_count: true }),
            ),
    );
}
