use crate::containment::IgnorePoison;
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command};
use crate::command::argument_types::game_profile::{GameProfileArgumentType, Search};
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::data::SaveJSONConfiguration;

const DESCRIPTION: &str = "Revokes operator status from a player.";
const PERMISSION: &str = "minecraft:command.deop";

const ERROR_DEOP_FAILED: CommandErrorType<0> = CommandErrorType::new(
    pumpkin_data::translation::java::COMMANDS_DEOP_FAILED,
    pumpkin_data::translation::bedrock::COMMANDS_DEOP_FAILED,
);

struct DeopExecutor;

impl CommandExecutor for DeopExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        GameProfileArgumentType::with_profiles(
            context,
            "targets",
            Search::Operators,
            move |source, targets| {
                let server = source.server();
                let mut config = server.data.operator_config.write().ignore_poison().unwrap();

                let mut removed = Vec::new();
                for profile in targets {
                    if let Some(op_index) = config.ops.iter().position(|o| o.uuid == profile.id) {
                        config.ops.remove(op_index);
                        removed.push(profile);
                    }
                }

                if removed.is_empty() {
                    return Err(ERROR_DEOP_FAILED.create_without_context());
                }
                config.save();
                drop(config);

                for profile in &removed {
                    // The new command tree depends on ops.json, so the lock has to be free here.
                    if let Some(player) = server.get_player_by_uuid(profile.id) {
                        let command_dispatcher = server.command_dispatcher.load();
                        player.set_permission_lvl(server, PermissionLvl::Zero, &command_dispatcher);
                    }

                    let msg = TextComponent::translate_cross(
                        pumpkin_data::translation::java::COMMANDS_DEOP_SUCCESS,
                        pumpkin_data::translation::bedrock::COMMANDS_DEOP_SUCCESS,
                        [TextComponent::text(profile.name.clone())],
                    );
                    source.send_feedback(msg, true);
                }

                crate::command::commands::whitelist::kick_non_whitelisted_players(server);

                Ok(removed.len() as i32)
            },
        )
    }
}

struct DeopSuggestionProvider;

impl SuggestionProvider for DeopSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        let ops = context
            .server()
            .data
            .operator_config
            .read()
            .ignore_poison()
            .unwrap();
        for op in &ops.ops {
            builder = builder.suggest(op.name.clone());
        }
        builder.build()
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Three),
    ));

    dispatcher.register(
        command("deop", DESCRIPTION).requires(PERMISSION).then(
            argument("targets", GameProfileArgumentType)
                .suggests(DeopSuggestionProvider)
                .executes(DeopExecutor),
        ),
    );
}
