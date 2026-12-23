//! Makes the commands of the plugins commands of the server.

use std::sync::Arc;

use jni::{
    jni_sig, jni_str,
    objects::{JObject, JString},
};
use pumpkin_core::{
    command::{
        CommandSender,
        argument_builder::{self, ArgumentBuilder, argument},
        argument_types::core::string::StringArgumentType,
        context::command_context::CommandContext,
        node::{CommandExecutor, CommandExecutorResult, detached::CommandDetachedNode},
    },
    server::Server,
};
use tracing::debug;

use crate::proto::patchbukkit::command::PluginCommand;

const ARGUMENTS: &str = "arguments";
/// The name of our commands in the command tree.
const SOURCE: &str = "Java plugins";

/// Runs the command with this name.
struct Executor(String);

impl CommandExecutor for Executor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let arguments = context.get_argument::<String>(ARGUMENTS);
        let line = arguments.map_or_else(
            |_| self.0.clone(),
            |arguments| format!("{} {arguments}", self.0),
        );
        let player = match &context.source.output {
            CommandSender::Player(player) => Some(player.gameprofile.id.to_string()),
            _ => None,
        };
        Ok(dispatch(player, line).into())
    }
}

/// Runs a command line in Java, as the console if there is no player. Returns whether a plugin
/// knew it.
fn dispatch(player: Option<String>, line: String) -> bool {
    let Ok(bridge) = crate::bridge() else {
        return false;
    };
    // The line may hold a password, so it stays out of the log.
    let answer = bridge.main.run_on_tick("a command", move |env| {
        let player: JObject<'_> = match player {
            Some(player) => env.new_string(player)?.into(),
            None => JObject::null(),
        };
        let line: JString<'_> = env.new_string(line)?;
        let known = env.call_static_method(
            jni_str!("org/patchbukkit/bootstrap/CommandBridge"),
            jni_str!("dispatch"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
            &[(&player).into(), (&line).into()],
        )?;
        Ok(known.z()?)
    });
    matches!(crate::wait(answer), Ok(Ok(true)))
}

/// Replaces the commands of the plugins. The commands of the server keep their names.
pub fn replace(server: &Server, commands: &[PluginCommand]) {
    server.command_dispatcher.rcu(|dispatcher| {
        let mut dispatcher = (**dispatcher).clone();
        dispatcher.deactivate_commands_from_source(SOURCE);
        for command in commands {
            let name = &command.name;
            let owner = dispatcher
                .tree
                .get(name)
                .map(|node| dispatcher.tree[node].meta.source.as_deref());
            if owner.is_some_and(|owner| owner != Some(SOURCE)) {
                debug!("/{name} stays with the server");
                continue;
            }
            dispatcher.register(node(command));
        }
        Arc::new(dispatcher)
    });
}

/// Bukkit reads the line itself, so a command is its name and the rest of the line.
fn node(command: &PluginCommand) -> CommandDetachedNode {
    let executor = || Executor(command.name.clone());
    let mut node = argument_builder::command(command.name.clone(), command.description.clone())
        .executes(executor())
        .then(argument(ARGUMENTS, StringArgumentType::GreedyPhrase).executes(executor()))
        .build();
    node.meta.source = Some(SOURCE.into());
    node
}
