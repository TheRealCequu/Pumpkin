use pumpkin_data::translation;
use pumpkin_util::PermissionLvl;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command};
use crate::command::argument_types::coordinates::block_pos::BlockPosArgumentType;
use crate::command::argument_types::coordinates::rotation::RotationArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Sets the world spawn point.";
const PERMISSION: &str = "minecraft:command.setworldspawn";

enum SetWorldSpawnMode {
    SelfPos,
    PosOnly,
    PosAndRotation,
}

struct SetWorldSpawnExecutor(SetWorldSpawnMode);

impl CommandExecutor for SetWorldSpawnExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let (pos, (pitch, yaw)) = match self.0 {
            SetWorldSpawnMode::SelfPos => {
                let block_pos = BlockPos::floored_v(context.source.position);
                (block_pos, (0.0, 0.0))
            }
            SetWorldSpawnMode::PosOnly => {
                let block_pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
                (block_pos, (0.0, 0.0))
            }
            SetWorldSpawnMode::PosAndRotation => {
                let block_pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
                let rot = RotationArgumentType::get(context, "rotation")?.rotation(&context.source);
                (block_pos, (rot.x, rot.y))
            }
        };

        let world = context.source.world();
        world.set_spawn_location(pos, yaw, pitch);

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_SETWORLDSPAWN_SUCCESS,
                translation::bedrock::COMMANDS_SETWORLDSPAWN_SUCCESS,
                [
                    TextComponent::text(pos.0.x.to_string()),
                    TextComponent::text(pos.0.y.to_string()),
                    TextComponent::text(pos.0.z.to_string()),
                    TextComponent::text(yaw.to_string()),
                    TextComponent::text(pitch.to_string()),
                    TextComponent::text(world.dimension.minecraft_name),
                ],
            ),
            true,
        );

        Ok(1)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("setworldspawn", DESCRIPTION)
            .requires(PERMISSION)
            .executes(SetWorldSpawnExecutor(SetWorldSpawnMode::SelfPos))
            .then(
                argument("pos", BlockPosArgumentType)
                    .executes(SetWorldSpawnExecutor(SetWorldSpawnMode::PosOnly))
                    .then(
                        argument("rotation", RotationArgumentType)
                            .executes(SetWorldSpawnExecutor(SetWorldSpawnMode::PosAndRotation)),
                    ),
            ),
    );
}

#[cfg(test)]
mod tests {
    use crate::plugin::world::SpawnChangeEvent;
    use std::sync::Arc;

    use pumpkin_data::game_rules::{GameRule, GameRuleValue};

    use super::*;
    use crate::{
        command::CommandSender,
        entity::ai::test_support,
        plugin::{BoxFuture, EventPriority, EventRwHandler},
        server::Server,
    };

    struct KeepsInventory;

    impl EventRwHandler<SpawnChangeEvent> for KeepsInventory {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<Server>,
            event: &'a mut SpawnChangeEvent,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async {
                let keep = GameRuleValue::Bool(true);
                event.world.set_game_rule(&GameRule::KeepInventory, keep);
            })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn changes_by_event_handlers_stay() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        server
            .plugin_manager
            .register_blocking::<SpawnChangeEvent, _>(
                Arc::new(KeepsInventory),
                EventPriority::Normal,
                None,
            );
        let source = CommandSender::Console.into_source(&server).with_silent();
        let dispatcher = server.command_dispatcher.load();
        dispatcher.handle_command(&source, "setworldspawn 12 70 -8");

        let info = server.level_info.load();
        assert_eq!((info.spawn_x, info.spawn_y, info.spawn_z), (12, 70, -8));
        assert!(info.game_rules.keep_inventory);
        Ok(())
    }
}
