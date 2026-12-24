use std::sync::Arc;

use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::translation;
use pumpkin_inventory::{
    player::player_screen_handler::PlayerScreenHandler, screen_handler::ScreenHandler,
};
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command};
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::argument_types::item_predicate::{ItemPredicate, ItemPredicateArgumentType};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::player::{Player, TICK_WAIT};

const DESCRIPTION: &str = "Clear your inventory or that of target(s).";
const PERMISSION: &str = "minecraft:command.clear";

const ERROR_SINGLE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::CLEAR_FAILED_SINGLE,
    translation::java::CLEAR_FAILED_SINGLE,
);

const ERROR_MULTIPLE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::CLEAR_FAILED_MULTIPLE,
    translation::java::CLEAR_FAILED_MULTIPLE,
);

const ERROR_NOT_PLAYER: CommandErrorType<0> = CommandErrorType::new(
    translation::java::PERMISSIONS_REQUIRES_PLAYER,
    translation::java::PERMISSIONS_REQUIRES_PLAYER,
);

const MAX_NO_UPPER_LIMIT: i32 = -1;
const MAX_NO_CLEAR_BUT_SIMULATE: i32 = 0;

fn clear_player(target: &Player, item: &ItemPredicate, max: i32) -> i32 {
    // After what earlier commands gave them.
    let _claim = target.wait_for_tick(TICK_WAIT);
    let inventory = target.inventory();
    let mut count: i32 = 0;
    let mut max: i32 = max;
    let mut is_done: bool = false;

    {
        let mut main_inv = inventory
            .main_inventory
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for slot in main_inv.iter_mut() {
            test_and_clear(&mut count, &mut max, item, slot, &mut is_done);
            if is_done {
                break;
            }
        }
    }

    if !is_done {
        let mut entity_equipment_lock = inventory
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for slot in entity_equipment_lock.equipment.values_mut() {
            test_and_clear(&mut count, &mut max, item, slot, &mut is_done);
            if is_done {
                break;
            }
        }
    }

    {
        let mut menu = target
            .player_screen_handler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for index in PlayerScreenHandler::CRAFTING_GRID {
            if is_done {
                break;
            }
            let slot = menu.get_behaviour().slots[index].clone();
            slot.update_stack(&mut |stack| {
                test_and_clear(&mut count, &mut max, item, stack, &mut is_done);
                true
            });
        }
        menu.inputs_changed(target);
    };

    if !is_done {
        let menu = target
            .current_screen_handler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let cursor = menu
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_behaviour()
            .cursor_stack
            .clone();
        let mut cursor = cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        test_and_clear(&mut count, &mut max, item, &mut cursor, &mut is_done);
    }

    count
}

fn test_and_clear(
    count: &mut i32,
    max: &mut i32,
    item: &ItemPredicate,
    slot_lock: &mut ItemStack,
    is_done: &mut bool,
) {
    if item.test(slot_lock) {
        let item_count = slot_lock.item_count as i32;
        if *max == MAX_NO_CLEAR_BUT_SIMULATE {
            *count += item_count;
        } else if *max == MAX_NO_UPPER_LIMIT {
            *count += item_count;
            *slot_lock = ItemStack::EMPTY.clone();
        } else {
            let taken = i32::min(*max, item_count);
            *count += taken;
            if taken == item_count {
                *slot_lock = ItemStack::EMPTY.clone();
            } else {
                slot_lock.decrement(taken as u8);
            }
            *max -= taken;
            *is_done = *max == 0;
        }
    }
}

fn clear_inventory(
    source: &CommandSource,
    players: &[Arc<Player>],
    predicate: &ItemPredicate,
    max_count: i32,
) -> Result<i32, CommandSyntaxError> {
    let mut total_count = 0;

    for player in players {
        total_count += clear_player(player, predicate, max_count);
    }

    if total_count == 0 {
        if players.len() == 1 {
            let player_name = players[0].gameprofile.name.clone();
            Err(ERROR_SINGLE.create_without_context(TextComponent::text(player_name)))
        } else {
            Err(ERROR_MULTIPLE
                .create_without_context(TextComponent::text(players.len().to_string())))
        }
    } else {
        if max_count == 0 {
            if players.len() == 1 {
                let player_name = players[0].gameprofile.name.clone();
                source.send_feedback(
                    TextComponent::translate_cross(
                        translation::java::COMMANDS_CLEAR_TEST_SINGLE,
                        translation::java::COMMANDS_CLEAR_TEST_SINGLE,
                        [
                            TextComponent::text(total_count.to_string()),
                            TextComponent::text(player_name),
                        ],
                    ),
                    true,
                );
            } else {
                source.send_feedback(
                    TextComponent::translate_cross(
                        translation::java::COMMANDS_CLEAR_TEST_MULTIPLE,
                        translation::java::COMMANDS_CLEAR_TEST_MULTIPLE,
                        [
                            TextComponent::text(total_count.to_string()),
                            TextComponent::text(players.len().to_string()),
                        ],
                    ),
                    true,
                );
            }
        } else if players.len() == 1 {
            let player_name = players[0].gameprofile.name.clone();
            source.send_feedback(
                TextComponent::translate_cross(
                    translation::java::COMMANDS_CLEAR_SUCCESS_SINGLE,
                    translation::java::COMMANDS_CLEAR_SUCCESS_SINGLE,
                    [
                        TextComponent::text(total_count.to_string()),
                        TextComponent::text(player_name),
                    ],
                ),
                true,
            );
        } else {
            source.send_feedback(
                TextComponent::translate_cross(
                    translation::java::COMMANDS_CLEAR_SUCCESS_MULTIPLE,
                    translation::java::COMMANDS_CLEAR_SUCCESS_MULTIPLE,
                    [
                        TextComponent::text(total_count.to_string()),
                        TextComponent::text(players.len().to_string()),
                    ],
                ),
                true,
            );
        }

        Ok(total_count)
    }
}

#[derive(Clone, Copy)]
enum ClearStep {
    CallerOnly,
    TargetsOnly,
    WithItem,
    WithMaxCount,
}

struct ClearExecutor {
    step: ClearStep,
}

impl CommandExecutor for ClearExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        match self.step {
            ClearStep::CallerOnly => {
                let player = context
                    .source
                    .output
                    .as_player()
                    .ok_or_else(|| ERROR_NOT_PLAYER.create_without_context())?;
                clear_inventory(
                    &context.source,
                    std::slice::from_ref(&player),
                    &ItemPredicate::Any,
                    -1,
                )
            }
            ClearStep::TargetsOnly => {
                let targets = EntityArgumentType::get_players(context, "targets")?;
                clear_inventory(&context.source, &targets, &ItemPredicate::Any, -1)
            }
            ClearStep::WithItem => {
                let targets = EntityArgumentType::get_players(context, "targets")?;
                let item = ItemPredicateArgumentType::get(context, "item")?;
                clear_inventory(&context.source, &targets, &item, -1)
            }
            ClearStep::WithMaxCount => {
                let targets = EntityArgumentType::get_players(context, "targets")?;
                let item = ItemPredicateArgumentType::get(context, "item")?;
                let max_count = IntegerArgumentType::get(context, "maxCount")?;
                clear_inventory(&context.source, &targets, &item, max_count)
            }
        }
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("clear", DESCRIPTION)
            .requires(PERMISSION)
            .executes(ClearExecutor {
                step: ClearStep::CallerOnly,
            })
            .then(
                argument("targets", EntityArgumentType::Players)
                    .executes(ClearExecutor {
                        step: ClearStep::TargetsOnly,
                    })
                    .then(
                        argument("item", ItemPredicateArgumentType)
                            .executes(ClearExecutor {
                                step: ClearStep::WithItem,
                            })
                            .then(
                                argument("maxCount", IntegerArgumentType::with_min(0)).executes(
                                    ClearExecutor {
                                        step: ClearStep::WithMaxCount,
                                    },
                                ),
                            ),
                    ),
            ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use pumpkin_data::{dimension::Dimension, item::Item};
    use pumpkin_inventory::Inventory;

    #[tokio::test(flavor = "multi_thread")]
    async fn the_grid_and_the_cursor_are_cleared_too() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "clear")?;
        let slot = |index: usize| {
            let menu = player.player_screen_handler.lock().unwrap();
            menu.get_behaviour().slots[index].clone()
        };
        let cursor = player
            .player_screen_handler
            .lock()
            .unwrap()
            .get_behaviour()
            .cursor_stack
            .clone();
        let dirt = |count| ItemStack::new(count, &Item::DIRT);
        player.inventory().set_stack(0, dirt(1));
        slot(1).set_stack(dirt(2));
        slot(4).set_stack(dirt(3));
        *cursor.lock().unwrap() = dirt(4);
        let left = || {
            (
                player.inventory().get_stack(0).item_count,
                slot(1).get_stack().item_count,
                slot(4).get_stack().item_count,
                cursor.lock().unwrap().item_count,
            )
        };

        assert_eq!(clear_player(&player, &ItemPredicate::Any, 0), 10);
        assert_eq!(left(), (1, 2, 3, 4));
        assert_eq!(clear_player(&player, &ItemPredicate::Any, 4), 4);
        assert_eq!(left(), (0, 0, 2, 4));
        assert_eq!(clear_player(&player, &ItemPredicate::Any, -1), 6);
        assert_eq!(left(), (0, 0, 0, 0));
        server.shutdown().await;
        Ok(())
    }
}
