#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::player::player_configure::PlayerConfigureEvent;

impl PendingConnection {
    /// Registries and tags are sent in the 26.3 format; for older clients the multiversion
    /// plugin rewrites them in `JavaConnectionPacketSentEvent`.
    pub async fn handle_known_packs(&mut self, server: &Arc<Server>) {
        let version = CURRENT_MC_VERSION;
        let synced = server.datapack_manager.get_all_synced_registries();
        for reg in &synced {
            self.send_packet_now(&CRegistryData::new(&reg.registry_id, &reg.registry_entries))
                .await;
        }
        let mut tags = Vec::new();
        for &key in pumpkin_data::tag::RegistryKey::NETWORK_KEYS {
            if pumpkin_data::tag::get_registry_key_tags(version, key)
                .is_some_and(|map| !map.is_empty())
            {
                tags.push(key);
            }
        }
        self.send_packet_now(&CUpdateTags::new(&tags)).await;
        if let Some(profile) = &self.gameprofile {
            let event = PlayerConfigureEvent {
                player_uuid: profile.id,
                player_name: profile.name.clone(),
                address: self.address,
                server_address: (self.server_address.clone(), self.server_port),
                config: self.config.clone().unwrap_or_default(),
                kick_message: None,
            };
            let event = server.plugin_manager.fire(server, event).await;
            if let Some(reason) = event.kick_message {
                self.kick(reason).await;
                return;
            }
        }
        self.finish_config_sent = true;
        self.send_packet_now(&CFinishConfig).await;
    }
}
