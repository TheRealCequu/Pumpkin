#[allow(clippy::wildcard_imports)]
use super::*;

/// A UUID has 36 characters.
const MAX_ID_LENGTH: usize = 64;

impl BedrockClient {
    pub fn handle_emote(&self, player: &Arc<Player>, packet: SEmote<'_>) {
        if !player.has_client_loaded() {
            return;
        }

        // Everybody nearby gets these texts.
        if [&packet.emote_id, &packet.xuid, &packet.platform_id]
            .iter()
            .any(|id| id.len() > MAX_ID_LENGTH)
        {
            return;
        }

        let entity = &player.living_entity.entity;
        let world = entity.world.load();

        let mut broadcast_packet = packet;
        broadcast_packet.actor_runtime_id = VarULong(entity.entity_id as u64);
        broadcast_packet.flags |= pumpkin_protocol::bedrock::server::emote::EMOTE_FLAG_SERVER_SIDE;

        if !world.shows_swings() {
            world.broadcast_bedrock_except(player, &broadcast_packet);
            return;
        }
        world.broadcast_packet_except_editioned(
            &[player.gameprofile.id],
            // Fallback for Java? Or just ignore
            &CSwingArm::new(VarInt(entity.entity_id), false),
            &broadcast_packet,
        );
    }
}
