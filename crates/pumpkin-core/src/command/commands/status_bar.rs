use std::sync::Arc;

use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::player::Player;
use crate::server::status::{Placement, StatusBar};

pub(crate) const PERMISSION: &str = "pumpkin:command.statusbar";
const ARG_PLAYERS: &str = "players";

struct ToggleExecutor {
    bar: StatusBar,
    name: &'static str,
    has_players: bool,
    placement: Option<Placement>,
}

impl ToggleExecutor {
    fn toggle<'a>(
        &self,
        context: &CommandContext,
        players: impl IntoIterator<Item = &'a Player>,
    ) -> i32 {
        let mut count = 0;
        for player in players {
            count += 1;
            let own = context
                .source
                .player_or_err()
                .is_ok_and(|source| source.gameprofile.id == player.gameprofile.id);
            let on = player.toggle_status_bar(self.bar, self.placement, own);
            let state = if on { "on" } else { "off" };
            let name = player.gameprofile.name.clone();
            context.source.send_feedback(
                TextComponent::text(format!("Turned the {} {state} for {name}", self.name)),
                false,
            );
        }
        count
    }
}

impl CommandExecutor for ToggleExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        if self.has_players {
            let players = EntityArgumentType::get_players(context, ARG_PLAYERS)?;
            Ok(self.toggle(context, players.iter().map(Arc::as_ref)))
        } else {
            Ok(self.toggle(context, [context.source.player_or_err()?]))
        }
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        "Shows bars with the state of the server.",
        PermissionDefault::Op(PermissionLvl::Two),
    ));
    for (command_name, name, bar, description) in [
        (
            "tpsbar",
            "TPS bar",
            StatusBar::Tps,
            "Shows how fast your region ticks.",
        ),
        (
            "rambar",
            "RAM bar",
            StatusBar::Memory,
            "Shows the memory use of the server.",
        ),
        (
            "regionbar",
            "region bar",
            StatusBar::Regions,
            "Shows how busy the region threads are.",
        ),
    ] {
        let toggle = |has_players, placement| ToggleExecutor {
            bar,
            name,
            has_players,
            placement,
        };
        dispatcher.register(
            command(command_name, description)
                .requires(PERMISSION)
                .executes(toggle(false, None))
                .then(
                    argument(ARG_PLAYERS, EntityArgumentType::Players)
                        .executes(toggle(true, None))
                        .then(literal("boss_bar").executes(toggle(true, Some(Placement::BossBar))))
                        .then(
                            literal("action_bar")
                                .executes(toggle(true, Some(Placement::ActionBar))),
                        ),
                ),
        );
    }
}
