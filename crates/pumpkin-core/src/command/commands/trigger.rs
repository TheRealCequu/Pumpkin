use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::argument_types::objective::ObjectiveArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::world::scoreboard::ScoreboardScore;
use pumpkin_data::translation;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

const DESCRIPTION: &str = "Modifies a trigger scoreboard objective.";
const PERMISSION: &str = "minecraft:command.trigger";

const ARG_OBJECTIVE: &str = "objective";
const ARG_VALUE: &str = "value";

const INVALID_TRIGGER_ERROR: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_TRIGGER_FAILED_INVALID,
    translation::java::COMMANDS_TRIGGER_FAILED_INVALID,
);

const UNPRIMED_TRIGGER_ERROR: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_TRIGGER_FAILED_UNPRIMED,
    translation::java::COMMANDS_TRIGGER_FAILED_UNPRIMED,
);

/// Only names what the player can trigger. Other objectives are none of their business.
struct TriggerSuggestionProvider;

impl SuggestionProvider for TriggerSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        let Ok(player) = context.source.player_or_err() else {
            return builder.build();
        };
        let scoreboard = context
            .world()
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (name, objective) in scoreboard.get_objectives() {
            let is_unlocked = scoreboard
                .get_scores_for_objective(name)
                .and_then(|scores| scores.get(&player.gameprofile.name))
                .is_some_and(|score| !score.locked);
            if objective.criterion == "trigger" && is_unlocked {
                builder = builder.filter_and_suggest_one(name.as_str());
            }
        }
        builder.build()
    }
}

struct SimpleTriggerExecutor;

impl CommandExecutor for SimpleTriggerExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let player = context.source.player_or_err()?;
        let player_name = player.gameprofile.name.clone();
        let objective_name = ObjectiveArgumentType::get(context, ARG_OBJECTIVE)?.to_string();

        let world = context.world().clone();

        let mut scoreboard = world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let Some(objective) = scoreboard.get_objectives().get(&objective_name) else {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        };

        if objective.criterion != "trigger" {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        }

        let objective_display_name = objective.display_name.clone();

        let is_locked = scoreboard
            .get_scores()
            .get(&objective_name)
            .and_then(|m| m.get(&player_name))
            .is_none_or(|s| s.locked);

        if is_locked {
            return Err(UNPRIMED_TRIGGER_ERROR.create_without_context());
        }

        let current_value = scoreboard
            .get_scores()
            .get(&objective_name)
            .and_then(|m| m.get(&player_name))
            .map_or(0, |s| s.value.0);

        let new_value = current_value + 1;

        let updated_score = ScoreboardScore {
            entity_name: player_name,
            objective_name: objective_name.clone(),
            value: VarInt(new_value),
            display_name: None,
            number_format: None,
            locked: true,
        };

        scoreboard.update_score(&world, updated_score);

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_TRIGGER_SIMPLE_SUCCESS,
                translation::java::COMMANDS_TRIGGER_SIMPLE_SUCCESS,
                [objective_display_name],
            ),
            true,
        );

        Ok(new_value)
    }
}

struct AddTriggerExecutor;

impl CommandExecutor for AddTriggerExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let player = context.source.player_or_err()?;
        let player_name = player.gameprofile.name.clone();
        let objective_name = ObjectiveArgumentType::get(context, ARG_OBJECTIVE)?.to_string();
        let value = IntegerArgumentType::get(context, ARG_VALUE)?;

        let world = context.world().clone();

        let mut scoreboard = world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let Some(objective) = scoreboard.get_objectives().get(&objective_name) else {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        };

        if objective.criterion != "trigger" {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        }

        let objective_display_name = objective.display_name.clone();

        let is_locked = scoreboard
            .get_scores()
            .get(&objective_name)
            .and_then(|m| m.get(&player_name))
            .is_none_or(|s| s.locked);

        if is_locked {
            return Err(UNPRIMED_TRIGGER_ERROR.create_without_context());
        }

        let current_value = scoreboard
            .get_scores()
            .get(&objective_name)
            .and_then(|m| m.get(&player_name))
            .map_or(0, |s| s.value.0);

        let new_value = current_value + value;

        let updated_score = ScoreboardScore {
            entity_name: player_name,
            objective_name: objective_name.clone(),
            value: VarInt(new_value),
            display_name: None,
            number_format: None,
            locked: true,
        };

        scoreboard.update_score(&world, updated_score);

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_TRIGGER_ADD_SUCCESS,
                translation::java::COMMANDS_TRIGGER_ADD_SUCCESS,
                [
                    objective_display_name,
                    TextComponent::text(value.to_string()),
                ],
            ),
            true,
        );

        Ok(new_value)
    }
}

struct SetTriggerExecutor;

impl CommandExecutor for SetTriggerExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let player = context.source.player_or_err()?;
        let player_name = player.gameprofile.name.clone();
        let objective_name = ObjectiveArgumentType::get(context, ARG_OBJECTIVE)?.to_string();
        let value = IntegerArgumentType::get(context, ARG_VALUE)?;

        let world = context.world().clone();

        let mut scoreboard = world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let Some(objective) = scoreboard.get_objectives().get(&objective_name) else {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        };

        if objective.criterion != "trigger" {
            return Err(INVALID_TRIGGER_ERROR.create_without_context());
        }

        let objective_display_name = objective.display_name.clone();

        let is_locked = scoreboard
            .get_scores()
            .get(&objective_name)
            .and_then(|m| m.get(&player_name))
            .is_none_or(|s| s.locked);

        if is_locked {
            return Err(UNPRIMED_TRIGGER_ERROR.create_without_context());
        }

        let updated_score = ScoreboardScore {
            entity_name: player_name,
            objective_name: objective_name.clone(),
            value: VarInt(value),
            display_name: None,
            number_format: None,
            locked: true,
        };

        scoreboard.update_score(&world, updated_score);

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_TRIGGER_SET_SUCCESS,
                translation::java::COMMANDS_TRIGGER_SET_SUCCESS,
                [
                    objective_display_name,
                    TextComponent::text(value.to_string()),
                ],
            ),
            true,
        );

        Ok(value)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Allow,
    ));

    dispatcher.register(
        command("trigger", DESCRIPTION).requires(PERMISSION).then(
            argument(ARG_OBJECTIVE, ObjectiveArgumentType)
                .suggests(TriggerSuggestionProvider)
                .executes(SimpleTriggerExecutor)
                .then(literal("add").then(
                    argument(ARG_VALUE, IntegerArgumentType::any()).executes(AddTriggerExecutor),
                ))
                .then(literal("set").then(
                    argument(ARG_VALUE, IntegerArgumentType::any()).executes(SetTriggerExecutor),
                )),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        command::CommandSender, entity::ai::test_support, world::scoreboard::ScoreboardObjective,
    };
    use pumpkin_data::dimension::Dimension;
    use pumpkin_protocol::java::client::play::RenderType;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_unlocked_triggers_are_suggested() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Curious")?;
        {
            let mut scoreboard = world.scoreboard.lock().unwrap();
            for (name, criterion, locked) in [
                ("open", "trigger", false),
                ("locked", "trigger", true),
                ("suspects", "dummy", false),
            ] {
                let title = TextComponent::text(name);
                let objective =
                    ScoreboardObjective::new(name, title, RenderType::Integer, None, criterion);
                scoreboard.add_objective(&*world, objective);
                let score = ScoreboardScore {
                    entity_name: player.gameprofile.name.clone(),
                    objective_name: name.into(),
                    value: VarInt(0),
                    display_name: None,
                    number_format: None,
                    locked,
                };
                scoreboard.update_score(&*world, score);
            }
        }
        let source = CommandSender::Player(player).into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        let parsed = dispatcher.parse_input("trigger ", &source);
        let names: Vec<_> = dispatcher
            .get_completion_suggestions_at_end(parsed)
            .suggestions
            .iter()
            .map(|suggestion| suggestion.text.cached_text().to_owned())
            .collect();
        assert_eq!(names, ["open"]);
        server.shutdown().await;
        Ok(())
    }
}
