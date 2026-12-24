use pumpkin_data::translation;
use pumpkin_protocol::bedrock::client::PackIdVersion;
use pumpkin_util::text::TextComponent;

#[allow(clippy::wildcard_imports)]
use super::*;

/// The longest player name in the packets of the Java Edition, in UTF-16 units.
const MAX_NAME_LENGTH: usize = 16;

/// Like the language in the settings of a Java client.
const MAX_LOCALE_LENGTH: usize = 16;

/// Builds the name a Bedrock player is known by on the server.
///
/// Bedrock gamertags may contain spaces, which cannot be typed as a command argument,
/// and may collide with a Java account name on a cross-play server. `prefix` is
/// prepended as-is (empty means no prefix) and, when `replace_spaces` is set, spaces
/// become underscores. Java clients are disconnected by a name with more than
/// [`MAX_NAME_LENGTH`] characters, so the prefix may push out the end of the name.
fn build_username(
    display_name: &str,
    prefix: &str,
    replace_spaces: bool,
) -> Result<String, LoginError> {
    if display_name.trim().is_empty()
        || display_name.encode_utf16().count() > MAX_NAME_LENGTH
        || display_name.chars().any(|c| c.is_control() || c == '§')
    {
        return Err(LoginError::InvalidUsername);
    }
    let mut name = String::with_capacity(prefix.len() + display_name.len());
    name.push_str(prefix);
    if replace_spaces {
        name.extend(display_name.chars().map(|c| if c == ' ' { '_' } else { c }));
    } else {
        name.push_str(display_name);
    }
    while name.encode_utf16().count() > MAX_NAME_LENGTH {
        name.pop();
    }
    Ok(name)
}

/// What the login service, or without `online_mode` the client itself, says about the player, and
/// the id that they get here.
async fn player_claims(
    server: &Server,
    payload: &AuthPayload,
) -> Result<(pumpkin_auth::jwt::PlayerClaims, Uuid), LoginError> {
    let config = &server.advanced_config.networking.bedrock;
    let (claims, is_verified) = if config.online_mode {
        match payload.authentication_type {
            AuthenticationType::Full => (
                verify_oidc_token_path(server, &payload.token, false).await?,
                true,
            ),
            AuthenticationType::SelfSigned => {
                if config.authentication.enabled {
                    return Err(LoginError::SelfSignedNotAllowed);
                }
                (
                    verify_oidc_token_path(server, &payload.token, true).await?,
                    false,
                )
            }
            AuthenticationType::Guest => return Err(LoginError::GuestUnimplemented),
        }
    } else {
        (
            pumpkin_auth::jwt::extract_oidc_token_player_claims(&payload.token)?,
            false,
        )
    };
    let claimed = Uuid::parse_str(&claims.uuid).map_err(|_| LoginError::InvalidUuid)?;
    let id = if is_verified {
        claimed
    } else {
        // Nobody else can have such an id. Otherwise everybody could claim that of an operator.
        uuid::Builder::from_md5_bytes(md5::compute(format!("BedrockOffline:{claimed}")).0)
            .into_uuid()
    };
    Ok((claims, id))
}

impl BedrockClient {
    pub async fn handle_login(
        self: &Arc<Self>,
        packet: SLogin,
        server: &Arc<Server>,
    ) -> Result<PacketHandlerResult, LoginError> {
        self.try_handle_login(packet, server).await
    }

    async fn authenticate_connection_request(
        self: &Arc<Self>,
        jwt: &[u8],
        raw_token: &[u8],
        server: &Arc<Server>,
    ) -> Result<(GameProfile, ClientData), LoginError> {
        let auth_payload: AuthPayload = serde_json::from_slice(jwt)?;
        let (player_data, id) = player_claims(server, &auth_payload).await?;

        let raw_token_str = std::str::from_utf8(raw_token).map_err(|_| {
            LoginError::InvalidTokenFormat(serde_json::Error::custom(
                "raw_token is not valid UTF-8",
            ))
        })?;

        let mut parts = raw_token_str.split('.');
        let _header = parts.next().ok_or(AuthError::InvalidTokenFormat)?;
        let payload_b64 = parts.next().ok_or(AuthError::InvalidTokenFormat)?;

        let payload_bytes = pumpkin_auth::jwt::decode_b64_url_nopad(payload_b64)
            .map_err(|_| LoginError::DecodeExtraError)?;
        let client_data: ClientData = serde_json::from_slice(&payload_bytes)?;

        let bedrock_config = &server.advanced_config.networking.bedrock;
        let name = build_username(
            // Can happen in self-signed / logged out clients
            if player_data.display_name.is_empty() {
                &client_data.third_party_name
            } else {
                &player_data.display_name
            },
            &bedrock_config.username_prefix,
            bedrock_config.replace_username_spaces,
        )?;

        let profile = GameProfile {
            id,
            name,
            properties: ArcSwap::new(Arc::new(Vec::new())),
            profile_actions: None,
        };

        // The NetherNet session key belongs to the primary player; split-screen sub-clients
        // authenticate with their own identity key over the shared session.
        if !self.is_sub_client() {
            let login_public_key = pumpkin_auth::jwt::extract_cpk_from_token(&auth_payload.token)
                .map_err(LoginError::ChainValidationFailed)?;
            if self
                .nethernet_public_key()
                .is_some_and(|public_key| public_key != &login_public_key)
            {
                return Err(LoginError::ChainValidationFailed(
                    AuthError::PublicKeyBuild(
                        "NetherNet and Bedrock login identities do not match".into(),
                    ),
                ));
            }
        }

        Ok((profile, client_data))
    }

    pub async fn try_handle_login(
        self: &Arc<Self>,
        packet: SLogin,
        server: &Arc<Server>,
    ) -> Result<PacketHandlerResult, LoginError> {
        let (profile, client_data) = self
            .authenticate_connection_request(&packet.jwt, &packet.raw_token, server)
            .await?;

        if !self.can_complete_login(&profile, server).await {
            return Ok(PacketHandlerResult::Stop);
        }

        self.enqueue_client_packet(&CPlayStatus::LoginSuccess).await;
        let br_config = &server.advanced_config.resource_pack.bedrock;

        let mut entries = Vec::new();
        if br_config.enabled {
            for pack in &br_config.packs {
                entries.push(PackInfoData {
                    pack_id_version: PackIdVersion::new(pack.uuid, pack.version.clone()),
                    pack_size: pack.size,
                    cdn_url: pack.download_url.clone(),
                    content_key: pack.content_key.clone(),
                    subpack_name: pack.sub_pack_name.clone(),
                    content_identity: pack.content_id.clone(),
                    has_scripts: pack.has_scripts,
                    is_addon_pack: pack.addon_pack,
                    is_ray_tracing_capable: pack.rtx_enabled,
                });
            }
        }

        let packs_info = CResourcePacksInfo {
            resource_pack_required: br_config.force,
            has_addon_packs: false,
            has_scripts: false,
            force_disable_vibrant_visuals: false,
            world_template_id_and_version: PackIdVersion::new(uuid::Uuid::nil(), String::new()),
            resource_packs: entries,
        };
        self.enqueue_client_packet(&packs_info).await;

        let new_config = PlayerConfig {
            locale: client_data
                .language_code
                .chars()
                .take(MAX_LOCALE_LENGTH)
                .collect(),
            ..Default::default()
        };

        self.client_data
            .store(std::sync::Arc::new(Some(std::sync::Arc::new(client_data))));

        Ok(PacketHandlerResult::ReadyToPlay(profile, new_config))
    }

    /// Authenticates a split-screen sub-client. Sub-clients skip the resource-pack handshake
    /// because the primary client on the same device already negotiated and loaded the packs.
    pub async fn try_handle_sub_client_login(
        self: &Arc<Self>,
        packet: SSubClientLogin,
        server: &Arc<Server>,
    ) -> Result<PacketHandlerResult, LoginError> {
        let (profile, client_data) = self
            .authenticate_connection_request(&packet.jwt, &packet.raw_token, server)
            .await?;

        if !self.can_complete_login(&profile, server).await {
            return Ok(PacketHandlerResult::Stop);
        }

        self.enqueue_client_packet(&CPlayStatus::LoginSuccess).await;

        let new_config = PlayerConfig {
            locale: client_data
                .language_code
                .chars()
                .take(MAX_LOCALE_LENGTH)
                .collect(),
            ..Default::default()
        };

        self.client_data
            .store(std::sync::Arc::new(Some(std::sync::Arc::new(client_data))));

        Ok(PacketHandlerResult::ReadyToPlay(profile, new_config))
    }

    async fn can_complete_login(
        self: &Arc<Self>,
        profile: &GameProfile,
        server: &Arc<Server>,
    ) -> bool {
        let max_players = server.advanced_config.networking.bedrock.max_players;
        let limit = (max_players > 0).then_some(max_players);
        if let Some((kind, reason)) =
            crate::net::can_not_join(profile, &self.address, server, limit).await
        {
            if matches!(kind, DisconnectReason::ServerFull) && self.is_sub_client() {
                self.send_packet(&CPlayStatus::ServerFullSubClient).await;
            }
            self.kick(kind, reason.get_text()).await;
            return false;
        }

        // The data of a player who is leaving must be saved before it is loaded again.
        if server
            .session(profile.id)
            .is_some_and(|previous| previous.client.closed())
        {
            server.wait_for_session_end(profile.id).await;
        }
        if server.session(profile.id).is_some()
            || server.get_player_by_name(&profile.name).is_some()
        {
            self.kick(
                DisconnectReason::LoggedInOtherLocation,
                TextComponent::translate_cross(
                    translation::java::MULTIPLAYER_DISCONNECT_DUPLICATE_LOGIN,
                    translation::bedrock::DISCONNECTIONSCREEN_LOGGEDINOTHERLOCATION,
                    [],
                )
                .get_text(),
            )
            .await;
            return false;
        }

        let mut pre_login_event =
            crate::plugin::api::events::player::async_player_pre_login::AsyncPlayerPreLoginEvent {
                player_name: profile.name.clone(),
                player_uuid: profile.id,
                ip_address: self.address,
                server_address: (String::new(), 0),
                kick_message: TextComponent::text("Disconnected"),
                cancelled: false,
            };
        pre_login_event = server.plugin_manager.fire(server, pre_login_event).await;
        if pre_login_event.cancelled {
            self.kick(
                DisconnectReason::Kicked,
                pre_login_event.kick_message.get_text(),
            )
            .await;
            return false;
        }

        server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upsert_bedrock(profile.id, profile.name.clone());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        command::argument_types::game_profile::{known_profile, profile_by_name},
        net::bedrock::nethernet::{test_client, test_server},
    };
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use pumpkin_config::AdvancedConfiguration;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn an_unchecked_player_cannot_claim_the_id_of_another()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let mut config = AdvancedConfiguration::default();
        config.networking.bedrock.online_mode = false;
        let server = test_server(folder.path(), config).await?;
        let id_of = async |claimed: Uuid| {
            let claims = format!(r#"{{"xname":"Thief","leguuid":"{claimed}"}}"#);
            let payload = AuthPayload {
                authentication_type: AuthenticationType::Full,
                token: format!("e30.{}.", URL_SAFE_NO_PAD.encode(claims)),
            };
            player_claims(&server, &payload).await.map(|(_, id)| id)
        };
        let (operator, other) = (Uuid::new_v4(), Uuid::new_v4());
        let id = id_of(operator).await?;
        assert_ne!(id, operator);
        assert_eq!(id, id_of(operator).await?);
        assert_ne!(id, id_of(other).await?);

        // Nor may a later `/op` for the name mean them, or the owner of the name in Java Edition.
        let client = test_client(&server).await?;
        client.start_outgoing_packet_task();
        let profile = GameProfile {
            id,
            name: "Thief".into(),
            properties: ArcSwap::default(),
            profile_actions: None,
        };
        assert!(client.can_complete_login(&profile, &server).await);
        let refusal = profile_by_name(&server, "Thief").await.err();
        assert!(refusal.is_some_and(|text| text.contains(&id.to_string())));
        assert_eq!(known_profile(&server, id).map(|known| known.id), Some(id));
        Ok(())
    }

    #[tokio::test]
    async fn a_refused_player_is_not_remembered() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_server(folder.path(), AdvancedConfiguration::default()).await?;
        server.white_list.store(true, Ordering::Relaxed);
        let client = test_client(&server).await?;
        client.start_outgoing_packet_task();
        let profile = GameProfile {
            id: Uuid::new_v4(),
            name: "Stranger".into(),
            properties: ArcSwap::default(),
            profile_actions: None,
        };

        assert!(!client.can_complete_login(&profile, &server).await);

        let mut users = server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(users.get_by_uuid(profile.id).is_none());
        Ok(())
    }

    #[test]
    fn spaces_become_underscores_by_default() {
        let name = build_username("Some Player", "", true).unwrap();
        assert_eq!(name, "Some_Player");
    }

    #[test]
    fn spaces_are_kept_when_replacement_is_disabled() {
        let name = build_username("Some Player", "", false).unwrap();
        assert_eq!(name, "Some Player");
    }

    #[test]
    fn prefix_is_prepended() {
        let name = build_username("Some Player", ".", true).unwrap();
        assert_eq!(name, ".Some_Player");
    }

    #[test]
    fn empty_prefix_leaves_the_name_unchanged() {
        assert_eq!(build_username("Steve", "", true).unwrap(), "Steve");
    }

    #[test]
    fn names_that_break_java_clients_or_the_log_are_refused() {
        for name in ["", " ", "SeventeenLetters_", "New\nLine", "§4Admin"] {
            assert!(build_username(name, "", true).is_err(), "{name:?}");
        }
        let name = build_username("SixteenLetters__", ".", true).unwrap();
        assert_eq!(name, ".SixteenLetters_");
    }
}
