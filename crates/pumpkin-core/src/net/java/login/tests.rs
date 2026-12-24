use std::{net::Ipv4Addr, time::Duration};

use bytes::Bytes;
use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use pumpkin_data::{dimension::Dimension, item::Item, item_stack::ItemStack};
use pumpkin_inventory::Inventory;
use pumpkin_protocol::{
    ClientPacket, RawPacket, ServerPacket,
    java::{
        client::login::CSetCompression, packet_decoder::TCPNetworkDecoder,
        server::config::SAcknowledgeFinishConfig,
    },
    packet::MultiVersionJavaPacket,
};
use pumpkin_util::{math::vector3::Vector3, version::JavaMinecraftVersion};
use rsa::{Pkcs1v15Encrypt, RsaPublicKey, pkcs8::DecodePublicKey};
use tokio::io::DuplexStream;

use super::*;
use crate::{
    data::VanillaData,
    entity::ai::test_support::server_with,
    entity::player::PLACE_LEFT,
    net::{ClientPlatform, PacketRateLimiter, PlayerConfig, java::JavaClient},
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SECRET: [u8; 16] = [7; 16];

/// An offline server that still encrypts, so no session server is involved.
async fn encrypting_server(
    folder: &tempfile::TempDir,
) -> Result<Arc<Server>, Box<dyn std::error::Error>> {
    let basic = BasicConfiguration {
        default_level_name: folder.path().to_string_lossy().into_owned(),
        allow_nether: false,
        allow_end: false,
        ..Default::default()
    };
    let mut advanced = AdvancedConfiguration::default();
    advanced.networking.java.online_mode = false;
    advanced.networking.java.encryption = true;
    advanced.networking.bedrock.online_mode = false;
    Ok(Server::new(
        basic,
        advanced,
        TelemetryConfig::default(),
        VanillaData::default(),
        Vec::new(),
    )
    .await?)
}

/// A connection of a `version` client in the login state, and what its client receives.
fn login_connection(
    server: &Arc<Server>,
    version: JavaMinecraftVersion,
) -> (PendingConnection, TCPNetworkDecoder<DuplexStream>) {
    let (transport, peer) = tokio::io::duplex(1 << 16);
    let (read, write) = tokio::io::split(transport);
    let connection = PendingConnection::from_transport(
        Box::new(read),
        Box::new(write),
        (Ipv4Addr::LOCALHOST, 0).into(),
        0,
        PacketRateLimiter::new(false, 0.0, 0.0),
        Arc::downgrade(server),
    );
    connection.version.store(version);
    connection.connection_state.store(ConnectionState::Login);
    (connection, TCPNetworkDecoder::new(peer))
}

async fn receive(
    client: &mut TCPNetworkDecoder<DuplexStream>,
) -> Result<RawPacket, Box<dyn std::error::Error>> {
    Ok(tokio::time::timeout(Duration::from_secs(10), client.get_raw_packet()).await??)
}

/// `packet` as it reaches core, in `layout`.
fn serverbound<P: ClientPacket + MultiVersionJavaPacket>(
    packet: &P,
    layout: JavaMinecraftVersion,
) -> Result<RawPacket, Box<dyn std::error::Error>> {
    let mut payload = Vec::new();
    packet.write_packet_data(&mut payload, &layout)?;
    Ok(RawPacket {
        id: P::to_id(layout),
        payload: Bytes::from(payload),
    })
}

/// Clients before 26.4 log in with RSA and a verify token, in the 26.3 layout.
async fn log_in_with_rsa(
    server: &Arc<Server>,
) -> Result<(PendingConnection, TCPNetworkDecoder<DuplexStream>), Box<dyn std::error::Error>> {
    let (mut connection, mut client) = login_connection(server, JavaMinecraftVersion::V_26_3);

    let start = SLoginStart {
        name: "Steve".into(),
        uuid: Uuid::from_u128(1),
    };
    let start = serverbound(&start, CURRENT_MC_VERSION)?;
    assert!(connection.handle_packet(server, &start).await?.is_none());

    let packet = receive(&mut client).await?;
    assert_eq!(packet.id, CEncryptionRequest::to_id(CURRENT_MC_VERSION));
    let mut payload = &packet.payload[..];
    let request = CEncryptionRequest::read(&mut payload, &JavaMinecraftVersion::V_26_3)?;
    assert!(payload.is_empty());
    assert_eq!(request.verify_token.len(), 4);

    let key = RsaPublicKey::from_public_key_der(request.public_key)?;
    let encrypt = |data: &[u8]| key.encrypt(&mut rand::rng(), Pkcs1v15Encrypt, data);
    let response = SEncryptionResponse::Rsa {
        shared_secret: encrypt(&SECRET)?.into_boxed_slice(),
        verify_token: encrypt(request.verify_token)?.into_boxed_slice(),
    };
    let response = serverbound(&response, JavaMinecraftVersion::V_26_3)?;
    connection.handle_packet(server, &response).await?;
    Ok((connection, client))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_before_26_4_log_in_with_rsa() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;
    let (connection, mut client) = log_in_with_rsa(&server).await?;
    assert!(!connection.is_closed());
    assert!(connection.login_success_sent);

    // What follows is encrypted with the shared secret.
    client.set_encryption(&SECRET, &SECRET)?;
    assert_eq!(
        receive(&mut client).await?.id,
        CSetCompression::to_id(CURRENT_MC_VERSION)
    );

    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
    Ok(())
}

/// The client must not learn from the rejection how its data decrypted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rsa_rejections_look_the_same() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;

    let mut rejections = Vec::new();
    for case in ["token size", "token value", "secret size", "secret length"] {
        let (mut connection, mut client) = login_connection(&server, JavaMinecraftVersion::V_26_3);
        let start = SLoginStart {
            name: "Steve".into(),
            uuid: Uuid::from_u128(1),
        };
        let start = serverbound(&start, CURRENT_MC_VERSION)?;
        assert!(connection.handle_packet(&server, &start).await?.is_none());
        let packet = receive(&mut client).await?;
        let request =
            CEncryptionRequest::read(&mut &packet.payload[..], &JavaMinecraftVersion::V_26_3)?;

        let key = RsaPublicKey::from_public_key_der(request.public_key)?;
        let encrypt = |data: &[u8]| key.encrypt(&mut rand::rng(), Pkcs1v15Encrypt, data);
        // Not as long as the key; the RSA crate hides invalid padding itself.
        let invalid = vec![0];
        let token = encrypt(request.verify_token)?;
        let (shared_secret, verify_token) = match case {
            "token size" => (encrypt(&SECRET)?, invalid),
            "token value" => (encrypt(&SECRET)?, encrypt(b"wrong")?),
            "secret size" => (invalid, token),
            _ => (encrypt(&SECRET[1..])?, token),
        };
        let response = SEncryptionResponse::Rsa {
            shared_secret: shared_secret.into_boxed_slice(),
            verify_token: verify_token.into_boxed_slice(),
        };
        let response = serverbound(&response, JavaMinecraftVersion::V_26_3)?;
        assert!(matches!(
            connection.handle_packet(&server, &response).await?,
            Some(PacketHandlerResult::Stop)
        ));
        let rejection = receive(&mut client).await?;
        rejections.push((case, rejection.id, rejection.payload));
    }
    for (case, id, payload) in &rejections {
        assert_eq!(
            (id, payload),
            (&rejections[0].1, &rejections[0].2),
            "{case}"
        );
    }

    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
    Ok(())
}

/// Current clients keep the key exchange and its layout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_clients_get_the_key_exchange() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;
    let (mut connection, mut client) = login_connection(&server, CURRENT_MC_VERSION);

    let start = SLoginStart {
        name: "Steve".into(),
        uuid: Uuid::from_u128(1),
    };
    let start = serverbound(&start, CURRENT_MC_VERSION)?;
    assert!(connection.handle_packet(&server, &start).await?.is_none());

    let packet = receive(&mut client).await?;
    let mut payload = &packet.payload[..];
    let request = CEncryptionRequest::read(&mut payload, &CURRENT_MC_VERSION)?;
    assert!(payload.is_empty());
    assert!(request.verify_token.is_empty());
    assert!(connection.session_key_exchange.is_some());

    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
    Ok(())
}

/// The skin of a player behind a proxy, whose profile comes with the handshake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_textures_players_join_without_a_skin() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |config| {
        config.networking.proxy.enabled = true;
        config.networking.proxy.bungeecord.enabled = true;
        config.networking.java.authentication.textures.enabled = false;
    })
    .await?;
    let (mut connection, _client) = login_connection(&server, CURRENT_MC_VERSION);
    let properties = r#"[{"name":"textures","value":"e30="},{"name":"rank","value":"1"}]"#;
    connection.server_address = format!("host\0203.0.113.7\0{}\0{properties}", Uuid::from_u128(1));

    let start = SLoginStart {
        name: "Steve".into(),
        uuid: Uuid::from_u128(1),
    };
    let start = serverbound(&start, CURRENT_MC_VERSION)?;
    assert!(connection.handle_packet(&server, &start).await?.is_none());

    let profile = connection.gameprofile.as_ref().ok_or("no profile")?;
    let properties = profile.properties.load();
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_ref())
        .collect();
    assert_eq!(names, ["rank"]);
    Ok(())
}

/// The end of the configuration of `profile`, after which their data is loaded.
fn configured_connection(server: &Arc<Server>, profile: &GameProfile) -> PendingConnection {
    let (mut connection, _) = login_connection(server, CURRENT_MC_VERSION);
    connection.connection_state.store(ConnectionState::Config);
    connection.gameprofile = Some(profile.clone());
    connection.finish_config_sent = true;
    connection
}

/// Nobody finds a player who is leaving in a world, but their data is not saved yet. Of several
/// logins that wait for it, only one may load it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_waits_until_the_previous_session_is_saved() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;
    let profile = GameProfile {
        id: Uuid::from_u128(1),
        name: "Steve".into(),
        properties: ArcSwap::default(),
        profile_actions: None,
    };
    let finish = serverbound(&SAcknowledgeFinishConfig, CURRENT_MC_VERSION)?;
    let join = |connection| {
        let client = JavaClient::from_pending(connection, profile.clone(), PlayerConfig::default());
        let client = Arc::new(ClientPlatform::Java(client));
        server
            .add_player(client, profile.clone(), None)
            .ok_or("the server did not admit the player")
    };

    let (player, _) = join(configured_connection(&server, &profile))?;
    player
        .inventory
        .set_stack(0, ItemStack::new(5, &Item::DIAMOND));
    player.client.java().ok_or("a Java client")?.close();
    player.remove().await;
    assert!(server.get_player_by_uuid(profile.id).is_none());

    let mut connection = configured_connection(&server, &profile);
    let mut second = configured_connection(&server, &profile);
    // Has no configuration.
    let (mut old_version, _) = login_connection(&server, JavaMinecraftVersion::V_1_20);
    {
        let mut login = std::pin::pin!(connection.handle_packet(&server, &finish));
        let mut second_login = std::pin::pin!(second.handle_packet(&server, &finish));
        let mut old_login = std::pin::pin!(old_version.finish_login(&server, &profile));
        assert!(futures::poll!(&mut login).is_pending());
        assert!(futures::poll!(&mut second_login).is_pending());
        assert!(futures::poll!(&mut old_login).is_pending());
        player.save_on_disconnect(&server).await;
        assert!(futures::poll!(&mut login).is_pending());
        server.remove_player(&player);
        for result in [login.await?, second_login.await?, old_login.await] {
            assert!(matches!(result, Some(PacketHandlerResult::ReadyToPlay(..))));
        }
    }
    let (player, _) = join(connection)?;
    assert!(join(second).is_err() && join(old_version).is_err());
    let stack = player.inventory.get_stack(0);
    assert_eq!((stack.item.id, stack.item_count), (Item::DIAMOND.id, 5));

    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
    Ok(())
}

/// Players whose connection broke get back in at once. Others can't take the name of a player.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_same_account_can_log_in_twice() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;
    for (id, accepted) in [(offline_uuid("Steve"), true), (Uuid::from_u128(2), false)] {
        let profile = GameProfile {
            id,
            name: "Steve".into(),
            properties: ArcSwap::default(),
            profile_actions: None,
        };
        let online = configured_connection(&server, &profile);
        let online = JavaClient::from_pending(online, profile.clone(), PlayerConfig::default());
        let online = Arc::new(ClientPlatform::Java(online));
        let (player, _) = server
            .add_player(online, profile, None)
            .ok_or("the server did not admit the player")?;

        let (connection, _client) = log_in_with_rsa(&server).await?;
        assert_eq!(connection.login_success_sent, accepted);
        assert_eq!(connection.is_closed(), !accepted);
        crate::end_session(&server, &player).await;
    }
    for world in server.worlds.load().iter() {
        world.level.shutdown().await;
    }
    Ok(())
}

/// Their coordinates only count in the world they left in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_come_back_to_the_world_they_left() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = encrypting_server(&folder).await?;
    let main = server.worlds.load()[0].clone();
    let arena = server.create_world("arena".into(), Dimension::OVERWORLD)?;
    let profile = GameProfile {
        id: Uuid::from_u128(1),
        name: "Steve".into(),
        properties: ArcSwap::default(),
        profile_actions: None,
    };
    let join = || {
        let connection = configured_connection(&server, &profile);
        let client = JavaClient::from_pending(connection, profile.clone(), PlayerConfig::default());
        server
            .add_player(
                Arc::new(ClientPlatform::Java(client)),
                profile.clone(),
                None,
            )
            .ok_or("the server did not admit the player")
    };
    let place = Vector3::new(100.5, 70.0, -30.5);

    let (player, _) = join()?;
    for world in [&main, &arena] {
        player.living_entity.entity.set_pos(place);
        player.living_entity.entity.world.store(world.clone());
        server
            .player_data_storage
            .extract_data_and_save_player(&player)?;
        let (joined, data) = server.load_player_world(&profile.id).ok_or("no world")?;
        assert!(Arc::ptr_eq(&joined, world));
        assert!(data.ok_or("no data")?.get_list("Pos").is_some());
    }

    server.unload_world("arena").await?;
    for (health, comes_back) in [(0.0, false), (20.0, true)] {
        player.living_entity.health.store(health);
        server
            .player_data_storage
            .extract_data_and_save_player(&player)?;
        let (joined, data) = server.load_player_world(&profile.id).ok_or("no world")?;
        assert!(Arc::ptr_eq(&joined, &main));
        let data = data.ok_or("no data")?;
        assert!(data.get_list("Pos").is_none());
        assert_eq!(data.has(PLACE_LEFT), comes_back);
    }

    // Another world goes missing meanwhile.
    crate::end_session(&server, &player).await;
    let pit = server.create_world("pit".into(), Dimension::OVERWORLD)?;
    let (player, _) = join()?;
    player.living_entity.entity.world.store(pit);
    server
        .player_data_storage
        .extract_data_and_save_player(&player)?;
    server.unload_world("pit").await?;
    crate::end_session(&server, &player).await;

    // They play in the main world meanwhile.
    let (player, _) = join()?;
    assert!(Arc::ptr_eq(&player.world(), &main));
    player.living_entity.entity.set_pos(Vector3::default());
    server
        .player_data_storage
        .extract_data_and_save_player(&player)?;
    let arena = server.create_world("arena".into(), Dimension::OVERWORLD)?;
    let (joined, data) = server.load_player_world(&profile.id).ok_or("no world")?;
    assert!(Arc::ptr_eq(&joined, &arena));
    let back = data.ok_or("no data")?;
    let pos: Vec<_> = back.get_list("Pos").ok_or("no place")?.iter().collect();
    assert_eq!(pos[0].extract_double(), Some(place.x));

    // Once they went there by themselves, only their newest place counts.
    arena.add_arriving_player(&player);
    server
        .player_data_storage
        .extract_data_and_save_player(&player)?;
    let (joined, _) = server.load_player_world(&profile.id).ok_or("no world")?;
    assert!(Arc::ptr_eq(&joined, &main));
    Ok(())
}
