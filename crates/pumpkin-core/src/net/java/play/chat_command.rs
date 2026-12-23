#[allow(clippy::wildcard_imports)]
use super::*;
use crate::command::context::command_source::Origin;

impl JavaClient {
    pub async fn handle_chat_command(
        &self,
        player: &Arc<Player>,
        server: &Arc<Server>,
        command: &SChatCommand<'_>,
    ) {
        player.update_last_action_time();
        if player.check_chat_spam(server, crate::entity::player::SpamType::Command) {
            return;
        }
        // Keep a leading slash: a client typing `//wand` (WorldEdit style) sends `/wand`, and the
        // dispatcher decides itself whether that slash belongs to the command name or is a prefix.
        let command_str = command.command;
        send_cancellable! {{
            server;
            PlayerCommandPreprocessEvent {
                player: player.clone(),
                command: command_str.to_string(),
                cancelled: false
            };

            'after: {
                let command = event.command;
                let origin = if command == command_str {
                    Origin::Typed
                } else {
                    // A plugin has made something else of it.
                    Origin::Program
                };
                let dispatcher = server.command_dispatcher.load();
                dispatcher.handle_command(
                    &player
                        .get_command_source(server)
                        .with_origin(origin),
                    &command,
                );

                if server.advanced_config.commands.log_console {
                    info!(
                        "Player ({}): executed command /{}",
                        player.gameprofile.name,
                        crate::command::commands::phynix::hide_secret(server, &command)
                    );
                }
            }
        }}
    }
}
