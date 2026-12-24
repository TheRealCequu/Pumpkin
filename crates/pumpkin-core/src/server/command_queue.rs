//! Commands that nobody in a world sent. They wait for the server tick.

use std::{pin::pin, sync::Arc, time::Duration};

use crossbeam::queue::SegQueue;
use pumpkin_region::gate::PAUSE_LIMIT;
use pumpkin_util::text::TextComponent;
use tokio::{sync::oneshot, time::timeout};
use tracing::warn;

use super::Server;
use crate::{
    command::{
        CommandSender,
        commands::phynix::{hide_secret, works_without_pause},
        context::command_source::{CommandSource, Origin},
    },
    console::is_stop,
    plugin::{PluginManager, server::server_command::ServerCommandEvent},
};

struct QueuedCommand {
    source: CommandSource,
    command: String,
    /// Dropped once the command ran.
    _ran: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct CommandQueue(SegQueue<QueuedCommand>);

/// Commands that change no world. They need no pause and also work while a tick hangs.
const WITHOUT_PAUSE: [&str; 25] = [
    "ban",
    "ban-ip",
    "banlist",
    "deop",
    "help",
    "kick",
    "list",
    "me",
    "msg",
    "op",
    "pardon",
    "pardon-ip",
    "plugins",
    "regionprofile",
    "save-all",
    "save-off",
    "save-on",
    "say",
    "seed",
    "stop",
    "tell",
    "tellraw",
    "tps",
    "w",
    "whitelist",
];

fn needs_pause(command: &str) -> bool {
    let command = command.trim().trim_start_matches('/');
    let command = command.strip_prefix("minecraft:").unwrap_or(command);
    let name = command.split_whitespace().next().unwrap_or_default();
    // A text can show the NBT of blocks and entities.
    let reads_world = name == "tellraw" && (command.contains("nbt") || command.contains('\\'));
    reads_world || !WITHOUT_PAUSE.contains(&name) && !works_without_pause(command)
}

impl Server {
    /// Runs a command at the start of the next server tick, while no region ticks. The receiver
    /// ends once it ran. Don't wait for it in a tick.
    pub fn queue_command(&self, source: CommandSource, command: String) -> oneshot::Receiver<()> {
        let (ran, wait) = oneshot::channel();
        self.command_queue.0.push(QueuedCommand {
            source,
            command,
            _ran: ran,
        });
        wait
    }

    /// After the last tick nobody runs them any more.
    pub(super) fn drop_queued_commands(&self) {
        let left_out = std::iter::from_fn(|| self.command_queue.0.pop()).count();
        if left_out > 0 {
            warn!("Commands that did not run, because the server stops: {left_out}");
        }
    }

    pub(super) fn run_queued_commands(self: &Arc<Self>) {
        let commands: Vec<_> = (0..self.command_queue.0.len())
            .map_while(|_| self.command_queue.0.pop())
            .collect();
        if commands.is_empty() {
            return;
        }
        let _pause = match self.pause_regions() {
            Ok(pause) => pause,
            Err(err) => {
                for queued in commands {
                    let command = hide_secret(&queued.command);
                    let error = format!("Did not run \"{command}\", {err}");
                    queued.source.send_error(TextComponent::text(error));
                }
                return;
            }
        };
        PluginManager::block_on_dispatch(
            self,
            pin!(async {
                for queued in commands {
                    self.command_dispatcher
                        .load()
                        .handle_command(&queued.source, &queued.command);
                }
            }),
        );
    }
}

/// Hands the commands of the console to the server tick.
pub struct ConsoleCommands {
    server: Arc<Server>,
    last: Option<oneshot::Receiver<()>>,
}

impl ConsoleCommands {
    /// How long the console waits for a tick. One that hangs must not keep `stop` from running.
    const PATIENCE: Duration = Duration::from_secs(2);
    /// The same for other commands, which keep their order. By then the ones before have given up.
    const LONG_PATIENCE: Duration = Duration::from_secs(PAUSE_LIMIT.as_secs() + 1);

    pub const fn new(server: Arc<Server>) -> Self {
        Self { server, last: None }
    }

    pub async fn run(&mut self, command: String) {
        let shown = hide_secret(&command);
        let event = ServerCommandEvent::new(shown.clone());
        let event = self.server.plugin_manager.fire(&self.server, event).await;
        let dispatcher = self.server.command_dispatcher.load_full();
        // Plugins have no say in a command that they can't replace.
        let name = command.trim_start_matches('/').split_whitespace().next();
        let (command, origin) = if name.is_some_and(|name| dispatcher.is_protected(name)) {
            (command, Origin::Typed)
        } else if event.cancelled {
            return;
        } else if event.command == shown {
            (command, Origin::Typed)
        } else {
            // A plugin has made something else of it.
            (event.command, Origin::Program)
        };
        let source = CommandSender::Console
            .into_source(&self.server)
            .with_origin(origin);
        if needs_pause(&command) {
            self.last = Some(self.server.queue_command(source, command));
        } else {
            self.wait_for(if is_stop(&command) {
                Self::PATIENCE
            } else {
                Self::LONG_PATIENCE
            })
            .await;
            self.server
                .command_dispatcher
                .load()
                .handle_command(&source, &command);
        }
    }

    /// Waits until the commands so far ran.
    pub async fn wait(&mut self) {
        self.wait_for(Self::PATIENCE).await;
    }

    async fn wait_for(&mut self, limit: Duration) {
        if let Some(last) = self.last.take() {
            let _ = timeout(limit, last).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ConsoleCommands;
    use crate::entity::ai::test_support;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_does_not_need_a_server_tick() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let mut commands = ConsoleCommands::new(server.clone());
        commands.run("time set day".into()).await;
        assert_eq!(server.command_queue.0.len(), 1);
        for looks in ["list", "/phynix regions", "phynix config list"] {
            commands.run(looks.into()).await;
        }
        assert_eq!(server.command_queue.0.len(), 1);
        commands.run("/stop".into()).await;
        assert!(server.stop_token.is_cancelled());
        Ok(())
    }
}
