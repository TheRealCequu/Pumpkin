#[allow(clippy::wildcard_imports)]
use super::*;
use crate::command::context::command_source::Origin;

impl JavaClient {
    pub async fn handle_chat_command(
        &self,
        player: &Arc<Player>,
        server: &Arc<Server>,
        command: &SChatCommand<'_>,
        sent_by: Origin,
    ) {
        player.update_last_action_time();
        if player.check_chat_spam(server, crate::entity::player::SpamType::Command) {
            return;
        }
        // Keep a leading slash: a client typing `//wand` (WorldEdit style) sends `/wand`, and the
        // dispatcher decides itself whether that slash belongs to the command name or is a prefix.
        let command_str = command.command;
        // Plugins and the log get this one.
        let shown = crate::command::commands::phynix::hide_secret(command_str);
        send_cancellable! {{
            server;
            PlayerCommandPreprocessEvent {
                player: player.clone(),
                command: shown.clone(),
                cancelled: false
            };

            'after: {
                let shown_command = event.command;
                let (command, origin) = if shown_command == shown {
                    (command_str, sent_by)
                } else {
                    // A plugin has made something else of it.
                    (shown_command.as_str(), Origin::Program)
                };
                let dispatcher = server.command_dispatcher.load();
                dispatcher.handle_command(
                    &player
                        .get_command_source(server)
                        .with_origin(origin),
                    command,
                );

                if server.advanced_config.commands.log_console {
                    info!(
                        "Player ({}): executed command /{}",
                        player.gameprofile.name,
                        crate::net::hide_addresses(&shown_command)
                    );
                }
            }
        }}
    }
}
