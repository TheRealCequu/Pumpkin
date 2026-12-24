#[allow(clippy::wildcard_imports)]
use super::*;
use pumpkin_protocol::java::server::play::{PlayResourcePackResult, SPlayResourcePack};
use pumpkin_util::text::TextComponent;
use uuid::Uuid;

use crate::plugin::api::events::player::player_resource_pack_status::PlayerResourcePackStatusEvent;

impl JavaClient {
    pub fn handle_play_resource_pack_response(
        &self,
        server: &Arc<Server>,
        player: &Arc<Player>,
        packet: &SPlayResourcePack,
    ) {
        let result = packet.response_result();
        debug!(
            "Player {} resource pack response for {}: {:?}",
            player.gameprofile.name, packet.uuid, result
        );

        let event = PlayerResourcePackStatusEvent::new(
            player.clone(),
            packet.uuid.to_string(),
            format!("{result:?}"),
        );
        server.plugin_manager.fire_blocking(server, event);

        let own = &server.advanced_config.resource_pack.java;
        // Whether a player may refuse the pack of a plugin is up to the plugin.
        if own.enabled
            && own.force
            && packet.uuid == Uuid::new_v3(&Uuid::NAMESPACE_DNS, own.url.as_bytes())
            && (result == PlayResourcePackResult::Declined
                || result == PlayResourcePackResult::DownloadFail)
        {
            self.try_kick(&TextComponent::text(
                "You must accept the resource pack to play on this server.",
            ));
        }
    }
}
