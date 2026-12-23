use pumpkin_data::game_rules::{GameRule, GameRuleRegistry, GameRuleValue};
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

use crate::command::CommandSource;
use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::core::bool::BoolArgumentType;
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Sets or queries a game rule value.";
const PERMISSION: &str = "minecraft:command.gamerule";

struct QueryExecutor(GameRule);

impl CommandExecutor for QueryExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let key = TextComponent::text(self.0.to_string());
        let level_info = context.server().level_info.load();
        let game_rule = level_info.game_rules.get(&self.0);
        let game_rule_i32_value = match game_rule {
            GameRuleValue::Int(value) => (*value).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            GameRuleValue::Bool(value) => *value as i32,
        };
        let value = TextComponent::text(game_rule.to_string());
        drop(level_info);

        context.source.send_feedback(
            TextComponent::translate_cross(
                "commands.gamerule.query",
                "commands.gamerule.query",
                [key, value],
            ),
            false,
        );

        Ok(game_rule_i32_value)
    }
}

struct SetIntExecutor(GameRule);

impl CommandExecutor for SetIntExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let key = TextComponent::text(self.0.to_string());
        let arg_value = IntegerArgumentType::get(context, "value")? as i64;

        context.server().level_info.rcu(|current_info| {
            let mut new_info = (**current_info).clone();
            if let GameRuleValue::Int(raw_value) = new_info.game_rules.get_mut(&self.0) {
                *raw_value = arg_value;
            }
            new_info
        });

        let value_component = TextComponent::text(arg_value.to_string());
        context.source.send_feedback(
            TextComponent::translate_cross(
                "commands.gamerule.set",
                "commands.gamerule.set",
                [key, value_component],
            ),
            true,
        );

        Ok(arg_value.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
    }
}

struct SetBoolExecutor(GameRule);

impl CommandExecutor for SetBoolExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let key = TextComponent::text(self.0.to_string());
        let arg_value = BoolArgumentType::get(context, "value")?;

        context.server().level_info.rcu(|current_info| {
            let mut new_info = (**current_info).clone();
            if let GameRuleValue::Bool(raw_value) = new_info.game_rules.get_mut(&self.0) {
                *raw_value = arg_value;
            }
            new_info
        });

        if self.0 == GameRule::SpectatorsGenerateChunks {
            let server = context.server();
            for world in server.worlds.load().iter() {
                for player in world.players.load().iter() {
                    if player.is_spectator() {
                        player.update_chunk_tickets_for_gamemode();
                    }
                }
            }
        }

        let value_component = TextComponent::text(arg_value.to_string());
        context.source.send_feedback(
            TextComponent::translate_cross(
                "commands.gamerule.set",
                "commands.gamerule.set",
                [key, value_component],
            ),
            true,
        );

        Ok(arg_value as i32)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let mut cmd = command("gamerule", DESCRIPTION).requires(PERMISSION);
    let rule_registry = GameRuleRegistry::default();

    // Vanilla takes each rule by its name and by its namespaced id.
    for rule in GameRule::all() {
        for name in [rule.to_string(), format!("minecraft:{rule}")] {
            let enabled_rule = rule.clone();
            // Vanilla only registers the rules this world's features enable.
            let rule_literal = literal(name)
                .requires(move |source: &CommandSource| {
                    source.server.as_ref().is_none_or(|server| {
                        server.level_info.load().is_game_rule_enabled(&enabled_rule)
                    })
                })
                .executes(QueryExecutor(rule.clone()));
            let branch = match rule_registry.get(rule) {
                GameRuleValue::Int(_) => {
                    let arg = rule
                        .int_bounds()
                        .map_or_else(IntegerArgumentType::any, |(min, max)| {
                            IntegerArgumentType::new(min, max)
                        });
                    rule_literal.then(argument("value", arg).executes(SetIntExecutor(rule.clone())))
                }
                GameRuleValue::Bool(_) => rule_literal.then(
                    argument("value", BoolArgumentType).executes(SetBoolExecutor(rule.clone())),
                ),
            };
            cmd = cmd.then(branch);
        }
    }

    dispatcher.register(cmd);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pumpkin_data::dimension::Dimension;

    use super::*;
    use crate::{command::CommandSender, entity::ai::test_support};

    /// Command blocks of different regions run at the same time.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rules_that_change_at_the_same_time_all_stay() -> Result<(), Box<dyn std::error::Error>>
    {
        const ROUNDS: i64 = 1000;
        const RULES: [GameRule; 2] = [
            GameRule::RandomTickSpeed,
            GameRule::MaxSnowAccumulationHeight,
        ];

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        // The number of rounds after which one of the rules still had its old value.
        let lost = |set: &(dyn Fn(&GameRule, i64) + Sync)| {
            // Unlike a `Barrier` it releases both threads at once.
            let arrived = AtomicUsize::new(0);
            let meet = || {
                let both = arrived.fetch_add(1, Ordering::SeqCst) | 1;
                while arrived.load(Ordering::SeqCst) <= both {
                    std::thread::yield_now();
                }
            };
            let change = |rule: &GameRule| {
                (0..ROUNDS)
                    .filter(|round| {
                        let value = round % 8;
                        meet();
                        set(rule, value);
                        meet();
                        !matches!(world.get_game_rule(rule), GameRuleValue::Int(now) if now == value)
                    })
                    .count()
            };
            std::thread::scope(|scope| {
                let first = scope.spawn(|| change(&RULES[0]));
                change(&RULES[1]) + first.join().unwrap_or(1)
            })
        };

        let by_command = lost(&|rule, value| {
            let source = CommandSender::Console.into_source(&server).with_silent();
            let command = format!("gamerule {rule} {value}");
            let dispatcher = server.command_dispatcher.load();
            dispatcher.handle_command(&source, &command);
        });
        let directly = lost(&|rule, value| {
            world.set_game_rule(rule, GameRuleValue::Int(value));
        });
        assert_eq!((by_command, directly), (0, 0));
        Ok(())
    }
}
