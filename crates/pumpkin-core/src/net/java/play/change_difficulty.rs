#[allow(clippy::wildcard_imports)]
use super::*;
use pumpkin_protocol::java::server::play::SChangeDifficulty;

impl JavaClient {
    pub fn handle_change_difficulty(
        &self,
        server: &Server,
        player: &Arc<Player>,
        packet: &SChangeDifficulty,
    ) {
        if !Self::may_use_command(server, player, "difficulty") {
            warn!(
                "Player {} tried to change difficulty without required permissions",
                player.gameprofile.name
            );
            return;
        }

        let world = player.world();
        if world.level_info.load().difficulty_locked {
            warn!(
                "Player {} tried to change difficulty while difficulty is locked",
                player.gameprofile.name
            );
            return;
        }

        world.set_difficulty(packet.difficulty);

        info!(
            "Player {} changed difficulty to {:?}",
            player.gameprofile.name, packet.difficulty
        );
    }
}
