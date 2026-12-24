//! The commands and permissions of the plugins. `CommandBridge.java` and `CommandTreeBridge.java`
//! are the other half.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use jni::{
    Env, jni_sig, jni_str,
    objects::{JByteArray, JObject},
    strings::JNIStr,
};
use prost::Message;
use pumpkin_core::{
    command::{
        CommandSender, CommandSource,
        argument_builder::{self, ArgumentBuilder, argument},
        argument_types::core::string::StringArgumentType,
        context::command_context::CommandContext,
        context::command_source::Origin,
        context::string_range::StringRange,
        errors::command_syntax_error::CommandSyntaxError,
        node::{
            CommandExecutor, CommandExecutorResult, detached::CommandDetachedNode,
            dispatcher::CommandDispatcher,
        },
        plugin_runtime::{PluginNode, PluginRuntime, PluginTree},
        suggestion::{
            Suggestion,
            provider::{SuggestionProvider, SuggestionProviderResult},
            suggestions::{Suggestions, SuggestionsBuilder},
        },
    },
    entity::player::Player,
    plugin::{
        BoxFuture, EventPriority, EventRwHandler, PluginMetadata,
        player::player_permission_check::PlayerPermissionCheckEvent,
    },
    server::Server,
};
use pumpkin_util::permission::{PermissionDefault, PermissionLvl};
use tracing::warn;

use crate::{
    calls::message,
    host::{JobError, lock, server_thread},
    proto::patchbukkit::{
        command::{
            self, CommandRequest, CommandResult, CommandTree, PermissionRequest, PluginCommand,
            PluginList, SuggestionList, SuggestionRequest, command_sender::Kind,
        },
        common,
    },
};

const ARGUMENTS: &str = "arguments";
/// The name of our commands in the command tree.
const SOURCE: &str = "Java plugins";
/// How long plugins may look for suggestions. The player has typed on by then.
const SUGGESTION_TIME: Duration = Duration::from_secs(10);

/// Connects the server with the commands of the plugins.
pub fn connect(server: &Arc<Server>) {
    if server.plugin_runtime.set(Arc::new(Bukkit)).is_err() {
        return;
    }
    server
        .plugin_manager
        .register_blocking::<PlayerPermissionCheckEvent, _>(
            Arc::new(Permissions),
            EventPriority::Normal,
            Some(SOURCE.to_owned()),
        );
}

/// Replaces the commands of the plugins. Returns the names they can't have.
pub fn replace(server: &Arc<Server>, commands: &[PluginCommand]) -> Vec<String> {
    static NAMESPACES: LazyLock<Mutex<bool>> = LazyLock::new(Mutex::default);

    let mut namespaces = lock(&NAMESPACES);
    let mut refused = Vec::new();
    server.command_dispatcher.rcu(|dispatcher| {
        let mut dispatcher = (**dispatcher).clone();
        if !*namespaces {
            add_namespaces(server, &mut dispatcher);
        }
        let names: HashSet<&str> = commands.iter().map(|command| &*command.name).collect();
        let gone: Vec<String> = dispatcher
            .taken_over()
            .filter(|name| !names.contains(name))
            .map(str::to_owned)
            .collect();
        for name in gone {
            dispatcher.give_back(&name);
        }
        refused.clear();
        for command in commands {
            let there = dispatcher.is_taken_over(&command.name)
                && dispatcher.tree.get(&command.name).is_some_and(|node| {
                    dispatcher.tree[node].meta.description == command.description
                });
            if !there && !dispatcher.take_over(node(command)) {
                refused.push(command.name.clone());
            }
        }
        Arc::new(dispatcher)
    });
    *namespaces = true;
    drop(namespaces);
    for name in &refused {
        warn!("A Java plugin wants to have /{name}, which belongs to the server");
    }
    for player in server.get_all_players() {
        send_commands(server, &player);
    }
    refused
}

pub fn send_commands(server: &Arc<Server>, player: &Arc<Player>) {
    pumpkin_core::command::client_suggestions::send_commands(
        player,
        server,
        &server.command_dispatcher.load(),
    );
}

/// Bukkit has every command of the server a second time, like `minecraft:give`. It is still
/// there when a plugin takes the plain name.
fn add_namespaces(server: &Server, dispatcher: &mut CommandDispatcher) {
    for id in dispatcher.tree.get_root_children() {
        let meta = &dispatcher.tree[id].meta;
        let name = meta.literal_lowercase.clone();
        if meta.source.is_some() || name.contains([':', '/']) {
            continue;
        }
        let own = format!("pumpkin:command.{}", dispatcher.primary_command_name(&name));
        let namespace = if server.permission_manager.get_permission(&own).is_some() {
            "phynix"
        } else {
            "minecraft"
        };
        let full = format!("{namespace}:{name}");
        if dispatcher.is_disabled(&name) {
            dispatcher.disable_command(full.clone());
        }
        dispatcher.alias(full, id);
        if dispatcher.is_protected(&name) {
            dispatcher.protect(&name);
        }
    }
}

/// Bukkit reads the line itself, so a command is its name and the rest of the line.
fn node(command: &PluginCommand) -> CommandDetachedNode {
    let java = || JavaCommand(command.name.clone());
    let mut node = argument_builder::command(command.name.clone(), command.description.clone())
        .executes(java())
        .then(
            argument(ARGUMENTS, StringArgumentType::GreedyPhrase)
                .suggests(java())
                .executes(java()),
        )
        .build();
    node.meta.source = Some(SOURCE.into());
    node
}

/// The command with this name.
struct JavaCommand(String);

impl JavaCommand {
    /// Where the command starts in the input, and its line.
    fn line(&self, mut context: &CommandContext) -> (usize, String) {
        // The part after the last redirect, like that of `/execute run`.
        while let Some(child) = &context.child {
            context = child;
        }
        let start = context.nodes.first().map_or(0, |node| node.range.start);
        let input = context.input.get(start..).unwrap_or_default();
        let arguments = input.find(' ').map_or("", |space| &input[space..]);
        (start, format!("{}{arguments}", self.0))
    }
}

impl CommandExecutor for JavaCommand {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let source = &context.source;
        let request = CommandRequest {
            sender: Some(sender(source)),
            line: self.line(context).1,
        };
        let Ok(bridge) = crate::bridge() else {
            return Err(CommandSyntaxError::reported());
        };
        // The line may hold a password, so it stays out of the log.
        let answer = bridge.main.run_on_tick("a command", move |env| {
            let answer = call(env, jni_str!("CommandBridge"), jni_str!("run"), &request)?;
            CommandResult::decode(answer.as_slice()).map_err(|error| unreadable(&error))
        });
        let Ok(Ok(result)) = crate::wait(answer) else {
            return Err(CommandSyntaxError::reported());
        };
        for text in &result.messages {
            if let Ok(text) = message::text(text) {
                source.send_feedback(text, false);
            }
        }
        if result.success {
            Ok(result.value)
        } else {
            Err(CommandSyntaxError::reported())
        }
    }
}

/// The answers that [`JavaCommand`] waits for.
static SUGGESTIONS: LazyLock<Mutex<HashMap<u64, mpsc::Sender<SuggestionList>>>> =
    LazyLock::new(Mutex::default);

pub fn finish_suggestions(list: SuggestionList) {
    let waiting = lock(&SUGGESTIONS).remove(&list.id);
    if let Some(waiting) = waiting {
        // Nobody listens after SUGGESTION_TIME.
        let _ = waiting.send(list);
    }
}

impl SuggestionProvider for JavaCommand {
    fn suggest(
        &self,
        context: &CommandContext,
        builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        static NEXT: AtomicU64 = AtomicU64::new(0);

        // A plugin may need the Java main thread for its answer.
        let Some(bridge) = crate::bridge()
            .ok()
            .filter(|_| !server_thread::is_current())
        else {
            return builder.build();
        };
        let (start, line) = self.line(context);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let request = SuggestionRequest {
            id,
            command: Some(CommandRequest {
                sender: Some(sender(&context.source)),
                line: line.clone(),
            }),
        };
        let (answer, answered) = mpsc::channel();
        lock(&SUGGESTIONS).insert(id, answer);
        let asked = crate::wait(bridge.main.run("suggestions for a command", move |env| {
            let request = env.byte_array_from_slice(&request.encode_to_vec())?;
            env.call_static_method(
                jni_str!("org/patchbukkit/bootstrap/CommandTreeBridge"),
                jni_str!("suggest"),
                jni_sig!("([B)V"),
                &[(&request).into()],
            )?;
            Ok(())
        }));
        let list = match asked {
            Ok(Ok(())) => answered.recv_timeout(SUGGESTION_TIME).ok(),
            _ => None,
        };
        lock(&SUGGESTIONS).remove(&id);
        let Some(list) = list else {
            return builder.build();
        };
        let range = StringRange::between(
            start + byte_index(&line, list.start),
            start + byte_index(&line, list.end),
        );
        let suggestions = list.suggestions.into_iter().map(|suggestion| {
            match message::text(&suggestion.tooltip) {
                Ok(tooltip) if !suggestion.tooltip.is_empty() => {
                    Suggestion::with_tooltip(range, suggestion.text, tooltip)
                }
                _ => Suggestion::without_tooltip(range, suggestion.text),
            }
        });
        Suggestions::create(&context.input, suggestions)
    }
}

/// Java counts UTF-16 units.
fn byte_index(line: &str, units: i32) -> usize {
    let mut left = usize::try_from(units).unwrap_or(0);
    line.char_indices()
        .find(|(_, char)| {
            let found = left == 0;
            left = left.saturating_sub(char.len_utf16());
            found
        })
        .map_or(line.len(), |(index, _)| index)
}

fn sender(source: &CommandSource) -> command::CommandSender {
    let kind = match &source.output {
        // Plugins trust the console with everything, a function only has the rights of its level.
        CommandSender::Console if source.origin == Origin::Function => Kind::Nobody(()),
        CommandSender::Console => Kind::Console(()),
        CommandSender::Player(player) => Kind::Player(player.gameprofile.id.into()),
        CommandSender::CommandBlock(..) => Kind::Block(()),
        CommandSender::Plugin(..) => Kind::Other(()),
        CommandSender::Dummy => Kind::Nobody(()),
    };
    let executor = source
        .entity
        .as_ref()
        .and_then(|entity| entity.get_player());
    // Only the rotation of an entity has its yaw first.
    let (yaw, pitch) = if source.entity.is_some() {
        (source.rotation.x, source.rotation.y)
    } else {
        (source.rotation.y, source.rotation.x)
    };
    command::CommandSender {
        kind: Some(kind),
        permission_level: source.permission_lvl() as i32,
        name: source.name.clone(),
        location: Some(common::Location {
            world: source.world.as_ref().map(|world| common::World {
                uuid: Some(world.uuid.into()),
            }),
            position: Some(common::Vec3 {
                x: source.position.x,
                y: source.position.y,
                z: source.position.z,
            }),
            yaw,
            pitch,
        }),
        executor: executor.map(|player| player.gameprofile.id.into()),
    }
}

struct Bukkit;

impl PluginRuntime for Bukkit {
    fn run(&self, work: Box<dyn FnOnce() + Send>) {
        let Ok(bridge) = crate::bridge() else {
            return;
        };
        let job = bridge.main.run("the commands of a player", |_| {
            work();
            Ok(())
        });
        if server_thread::is_current() {
            // It runs at once.
            let _ = crate::wait(job);
        } else {
            bridge.server.spawn_task(async move {
                let _ = job.await;
            });
        }
    }

    fn command_tree(&self, player: &Player) -> Option<PluginTree> {
        let player: common::Uuid = player.gameprofile.id.into();
        let job = crate::bridge()
            .ok()?
            .main
            .run("the commands of a player", move |env| {
                let tree = jni_str!("CommandTreeBridge");
                let answer = call(env, tree, jni_str!("tree"), &player)?;
                CommandTree::decode(answer.as_slice()).map_err(|error| unreadable(&error))
            });
        crate::wait(job).ok()?.ok().map(tree)
    }

    fn plugins(&self) -> Vec<PluginMetadata> {
        let Ok(bridge) = crate::bridge() else {
            return Vec::new();
        };
        let job = bridge.main.run("the list of the plugins", |env| {
            let list: JObject<'_> = env
                .call_static_method(
                    jni_str!("org/patchbukkit/bootstrap/CommandTreeBridge"),
                    jni_str!("plugins"),
                    jni_sig!("()[B"),
                    &[],
                )?
                .l()?;
            let list = JByteArray::cast_local(env, list)?;
            PluginList::decode(env.convert_byte_array(list)?.as_slice())
                .map_err(|error| unreadable(&error))
        });
        let Ok(Ok(list)) = crate::wait(job) else {
            return Vec::new();
        };
        list.plugins
            .into_iter()
            .map(|plugin| PluginMetadata {
                name: plugin.name,
                version: plugin.version,
                authors: plugin.authors,
                description: plugin.description,
                dependencies: Vec::new(),
                permissions: Vec::new(),
            })
            .collect()
    }
}

fn tree(tree: CommandTree) -> PluginTree {
    let index = |id: &u32| *id as usize;
    let mut nodes = tree.nodes.into_iter();
    let root = nodes.next().unwrap_or_default();
    let nodes: Vec<PluginNode> = nodes
        .map(|node| PluginNode {
            name: node.name,
            parser: (!node.parser.is_empty()).then_some(node.parser),
            has_suggestions: node.has_suggestions,
            is_executable: node.is_executable,
            restricted: node.is_restricted,
            redirect: node.redirect.as_ref().map(index),
            children: node.children.iter().map(index).collect(),
        })
        .collect();
    PluginTree {
        roots: root
            .children
            .iter()
            .map(index)
            .filter_map(|id| Some((nodes.get(id.checked_sub(1)?)?.name.clone(), id)))
            .collect(),
        nodes,
        hidden: tree.hidden,
    }
}

/// Lets the permissions of the plugins open the commands of the server, and close those that
/// everybody has. They can't close a command to an operator who has the level for it, except the
/// protected ones, which they can't open either.
struct Permissions;

impl EventRwHandler<PlayerPermissionCheckEvent> for Permissions {
    fn handle<'a>(
        &'a self,
        server: &'a Arc<Server>,
        event: &'a mut PlayerPermissionCheckEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let is_for_everybody = || {
                let permission = server.permission_manager.get_permission(&event.permission);
                event.permission.contains(":command.")
                    && permission.is_some_and(|permission| {
                        matches!(
                            permission.default,
                            PermissionDefault::Allow | PermissionDefault::Op(PermissionLvl::Zero)
                        )
                    })
            };
            let dispatcher = server.command_dispatcher.load_full();
            let is_protected = belongs_to(&event.permission, |name| dispatcher.is_protected(name));
            let counts = if event.result {
                is_protected || is_for_everybody()
            } else {
                !is_protected
            };
            if !counts {
                return;
            }
            let Some(permission) = bukkit_permission(&event.permission) else {
                return;
            };
            let Ok(bridge) = crate::bridge() else {
                return;
            };
            if !bridge.active.load(Ordering::Acquire) {
                return;
            }
            let request = PermissionRequest {
                player: Some(event.player.gameprofile.id.into()),
                permission,
            };
            let decision = bridge
                .main
                .run("a permission", move |env| {
                    let request = env.byte_array_from_slice(&request.encode_to_vec())?;
                    let decision = env.call_static_method(
                        jni_str!("org/patchbukkit/bootstrap/CommandTreeBridge"),
                        jni_str!("decides"),
                        jni_sig!("([B)I"),
                        &[(&request).into()],
                    )?;
                    Ok(decision.i()?)
                })
                .await;
            match decision {
                Ok(1) if !is_protected => event.result = true,
                Ok(-1) => event.result = false,
                _ => {}
            }
        })
    }
}

/// Whether a permission is the one of a command that `is_command` knows, or of a part of it.
fn belongs_to(node: &str, is_command: impl Fn(&str) -> bool) -> bool {
    node.split_once(":command.")
        .and_then(|(_, command)| command.split('.').next())
        .is_some_and(is_command)
}

/// The name of a permission for Bukkit, like `minecraft.command.give`.
fn bukkit_permission(node: &str) -> Option<String> {
    let (namespace, name) = node.split_once(':')?;
    let namespace = if namespace == "pumpkin" {
        "phynix"
    } else {
        namespace
    };
    Some(format!("{namespace}.{name}"))
}

/// Calls a function of `class` that takes a message and returns one.
fn call(
    env: &mut Env<'_>,
    class: &JNIStr,
    method: &JNIStr,
    request: &impl Message,
) -> Result<Vec<u8>, JobError> {
    let class = jni::strings::JNIString::from(format!("org/patchbukkit/bootstrap/{class}"));
    let request = env.byte_array_from_slice(&request.encode_to_vec())?;
    let answer: JObject<'_> = env
        .call_static_method(class, method, jni_sig!("([B)[B"), &[(&request).into()])?
        .l()?;
    let answer = JByteArray::cast_local(env, answer)?;
    Ok(env.convert_byte_array(answer)?)
}

fn unreadable(error: &prost::DecodeError) -> JobError {
    JobError::Java(format!("the answer can't be read: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_have_names_for_plugins() {
        for (node, name, is_protected) in [
            ("minecraft:command.give", "minecraft.command.give", false),
            ("pumpkin:command.tps", "phynix.command.tps", false),
            ("pumpkin:command.phynix", "phynix.command.phynix", true),
            (
                "pumpkin:command.phynix.reload",
                "phynix.command.phynix.reload",
                true,
            ),
        ] {
            assert_eq!(bukkit_permission(node).as_deref(), Some(name));
            assert_eq!(belongs_to(node, |name| name == "phynix"), is_protected);
        }
    }

    #[test]
    fn utf16_units_become_bytes() {
        let line = "say äö🔥 x";
        assert_eq!(byte_index(line, 4), 4);
        assert_eq!(byte_index(line, 6), 8);
        assert_eq!(byte_index(line, 9), 13);
        assert_eq!(byte_index(line, 99), line.len());
    }
}
