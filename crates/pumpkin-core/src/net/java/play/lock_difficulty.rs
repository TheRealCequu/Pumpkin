#[allow(clippy::wildcard_imports)]
use super::*;
use pumpkin_protocol::java::server::play::SLockDifficulty;

impl JavaClient {
    pub fn handle_lock_difficulty(
        &self,
        server: &Server,
        player: &Arc<Player>,
        packet: &SLockDifficulty,
    ) {
        if Self::may_use_command(server, player, "difficulty") {
            server.set_difficulty_locked(packet.locked);
            info!(
                "Player {} locked difficulty: {}",
                player.gameprofile.name, packet.locked
            );
        } else {
            warn!(
                "Player {} tried to lock difficulty without required permissions",
                player.gameprofile.name
            );
        }
    }
}
