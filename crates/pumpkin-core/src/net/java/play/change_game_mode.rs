#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_change_game_mode(
        &self,
        server: &Server,
        player: &Arc<Player>,
        change_game_mode: &SChangeGameMode,
    ) {
        if Self::may_use_command(server, player, "gamemode") {
            player.set_gamemode(change_game_mode.game_mode);
            let gamemode_string = format!("gameMode.{}", change_game_mode.game_mode.name());
            player.send_system_message(&TextComponent::translate_cross(
                translation::java::COMMANDS_GAMEMODE_SUCCESS_SELF,
                translation::bedrock::COMMANDS_GAMEMODE_SUCCESS_SELF,
                [TextComponent::translate_cross(
                    gamemode_string.clone(),
                    gamemode_string,
                    [],
                )],
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use pumpkin_config::CommandOverride;
    use pumpkin_data::dimension::Dimension;
    use pumpkin_util::GameMode;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_game_mode_key_obeys_the_settings_of_the_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let owners_only = CommandOverride {
            permission_level: Some(PermissionLvl::Four),
            ..Default::default()
        };
        let off = CommandOverride {
            enabled: false,
            ..Default::default()
        };
        for (setting, level, allowed) in [
            (None, PermissionLvl::Two, true),
            (Some(owners_only), PermissionLvl::Two, false),
            (Some(off), PermissionLvl::Four, false),
        ] {
            let folder = tempfile::tempdir()?;
            let server = test_support::server_with(&folder, |config| {
                config
                    .commands
                    .overrides
                    .extend(setting.map(|setting| ("gamemode".to_owned(), setting)));
            })
            .await?;
            let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
            let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Helper")?;
            player.permission_lvl.store(level);
            let before = player.gamemode.load();
            assert_ne!(before, GameMode::Spectator);

            let client = player.client.java().ok_or("no Java client")?;
            let game_mode = GameMode::Spectator;
            client.handle_change_game_mode(&server, &player, &SChangeGameMode { game_mode });
            let expected = if allowed { game_mode } else { before };
            assert_eq!(player.gamemode.load(), expected);
            server.shutdown().await;
        }
        Ok(())
    }
}
