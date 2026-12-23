//! Commands that nobody in a world sent. They wait for the server tick.

use std::{pin::pin, sync::Arc, time::Duration};

use crossbeam::queue::SegQueue;
use tokio::{sync::oneshot, time::timeout};

use super::Server;
use crate::{
    command::{
        CommandSender,
        commands::phynix::hide_secret,
        context::command_source::{CommandSource, Origin},
    },
    plugin::{PluginManager, server::server_command::ServerCommandEvent},
};

/// Built-in commands that change no world. All but `stop` can wait for a web request that looks
/// up a player, and `stop` must also work while a tick hangs.
const COMMANDS_OUTSIDE_TICKS: [&str; 6] = ["stop", "ban", "pardon", "op", "deop", "whitelist"];

struct QueuedCommand {
    source: CommandSource,
    command: String,
    /// Dropped once the command ran.
    _ran: oneshot::Sender<()>,
}

#[derive(Default)]
pub(super) struct CommandQueue(SegQueue<QueuedCommand>);

/// Whether the command must not run in a tick.
pub(super) fn runs_outside_ticks(command: &str) -> bool {
    let command = command.strip_prefix('/').unwrap_or(command);
    let name = command.split_whitespace().next().unwrap_or_default();
    COMMANDS_OUTSIDE_TICKS.contains(&name)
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

    pub(super) fn run_queued_commands(self: &Arc<Self>) {
        let commands: Vec<_> = (0..self.command_queue.0.len())
            .map_while(|_| self.command_queue.0.pop())
            .collect();
        if commands.is_empty() {
            return;
        }
        let _pause = self.pause_regions();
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
pub(crate) struct ConsoleCommands {
    server: Arc<Server>,
    last: Option<oneshot::Receiver<()>>,
}

impl ConsoleCommands {
    /// How long the console waits for a tick. One that hangs must not keep `stop` from running.
    const PATIENCE: Duration = Duration::from_secs(2);

    pub const fn new(server: Arc<Server>) -> Self {
        Self { server, last: None }
    }

    pub async fn run(&mut self, command: String) {
        let event = ServerCommandEvent::new(hide_secret(&command));
        if self
            .server
            .plugin_manager
            .fire(&self.server, event)
            .await
            .cancelled
        {
            return;
        }
        let source = CommandSender::Console
            .into_source(&self.server)
            .with_origin(Origin::Typed);
        if runs_outside_ticks(&command) {
            self.wait().await;
            self.server
                .command_dispatcher
                .load()
                .handle_command(&source, &command);
        } else {
            self.last = Some(self.server.queue_command(source, command));
        }
    }

    /// Waits until the commands so far ran.
    pub async fn wait(&mut self) {
        if let Some(last) = self.last.take() {
            let _ = timeout(Self::PATIENCE, last).await;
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
        commands.run("say hi".into()).await;
        assert!(!server.stop_token.is_cancelled());
        commands.run("/stop".into()).await;
        assert!(server.stop_token.is_cancelled());
        Ok(())
    }
}
