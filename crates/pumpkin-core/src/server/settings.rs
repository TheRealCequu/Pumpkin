//! The settings of the running server.
//!
//! `Server::basic_config`, `advanced_config` and `telemetry_config` are always what is in use.
//! Code that reads them where it needs them follows a change by itself, and its setting is
//! `#[setting(live)]` in `pumpkin-config`. What keeps a copy or has to tell the players is in
//! [`FOLLOWERS`].

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pumpkin_config::settings::{Actor, Change, Changed, Settings, SettingsError, SettingsFile, To};
use tracing::warn;

use super::Server;
use crate::command::commands::whitelist::kick_non_whitelisted_players;
use crate::command::set_broadcast_console_to_ops;
use crate::net::set_hidden_in_log;

/// Takes a new value over from the settings.
type Follow = fn(&Server);

/// What doesn't read a setting anew each time. One that needs a restart or only counts for what
/// comes later doesn't belong here.
///
/// Something runs once per change, even if several of its settings have changed. It runs too if a
/// setting gets the value it had, because `/tick rate`, `/defaultgamemode` and the
/// management interface change the copy alone.
///
/// The next change waits for these, so none of them may fire an event.
const FOLLOWERS: &[(&[&str], Follow)] = &[
    (&["tps"], |server| {
        server
            .tick_rate_manager
            .set_tick_rate(server, server.basic_config.tps);
    }),
    (&["default_gamemode"], |server| {
        server
            .defaultgamemode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .gamemode = server.basic_config.default_gamemode;
    }),
    (&["white_list"], |server| {
        let on = server.basic_config.white_list;
        server.white_list.store(on, Ordering::Relaxed);
    }),
    (&["enforce_whitelist"], |server| {
        let on = server.basic_config.enforce_whitelist;
        let management = &server.management_hub.settings;
        management.enforce_allowlist.store(on, Ordering::Relaxed);
    }),
    (
        &[
            "networking.java.motd",
            "networking.java.max_players",
            "use_favicon",
            "favicon_path",
            "status_contact_details",
        ],
        |server| {
            let java = &server.advanced_config.networking.java;
            server
                .get_status()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .follow_settings(&server.basic_config, &java.motd, java.max_players);
            let management = &server.management_hub.settings;
            management.motd.store(Arc::new(java.motd.clone()));
            management
                .max_players
                .store(java.max_players, Ordering::Relaxed);
        },
    ),
    (&["commands.broadcast_console_to_ops"], |server| {
        set_broadcast_console_to_ops(server.advanced_config.commands.broadcast_console_to_ops);
    }),
    (&["scrub_ips"], |server| {
        set_hidden_in_log(server.basic_config.scrub_ips);
    }),
    // Players ask the management interface's copy, since that one can change it too.
    (&["allow_flight"], |server| {
        server
            .management_hub
            .settings
            .allow_flight
            .store(server.basic_config.allow_flight, Ordering::Relaxed);
    }),
    (
        &["networking.management.status_heartbeat_interval"],
        |server| {
            let networking = &server.advanced_config.networking;
            server
                .management_hub
                .settings
                .status_heartbeat_interval
                .store(
                    networking.management.status_heartbeat_interval.into(),
                    Ordering::Relaxed,
                );
        },
    ),
    (&["player_idle_timeout"], |server| {
        let minutes = server.basic_config.player_idle_timeout;
        server.player_idle_timeout.store(minutes, Ordering::Relaxed);
    }),
];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Server {
    /// Says which file the settings are from, so that they can be changed and reloaded. Only the
    /// first call counts. `start_options` is for [`SettingsFile::open`].
    pub fn use_settings_file(
        &self,
        path: PathBuf,
        start_options: Vec<(&'static str, &'static str)>,
    ) {
        self.settings_file
            .get_or_init(|| SettingsFile::open(path, start_options));
    }

    /// Everything about the settings and their values. To change something use
    /// [`Self::change_settings`], or parts of the server miss it.
    #[must_use]
    pub fn settings(&self) -> Settings<'_> {
        Settings {
            basic: &self.basic_config,
            advanced: &self.advanced_config,
            telemetry: &self.telemetry_config,
            file: self.settings_file.get(),
        }
    }

    /// Changes settings in the file and in the running server, all of them or none.
    ///
    /// It writes a file and waits for it, so it doesn't belong into a tick. It doesn't check
    /// whether `who` is an operator either, only what [`Settings::may_change`] says.
    ///
    /// # Errors
    /// If something isn't allowed, or the file can't be read or written. Nothing has changed then.
    pub fn change_settings(
        &self,
        who: &Actor,
        changes: &[Change],
    ) -> Result<Vec<Changed>, SettingsError> {
        let changed = self
            .settings()
            .change(who, changes, |paths| self.follow_settings(paths))?;
        self.fire_events_of(&changed);
        Ok(changed)
    }

    /// Writes a setting that the server uses already into its file, without letting a tick wait
    /// for the disk. The last value for a setting wins.
    pub fn keep_setting(self: &Arc<Self>, path: &'static str, value: String) {
        let mut waiting = lock(&self.settings_to_keep);
        waiting.retain(|(waiting, _)| *waiting != path);
        waiting.push((path, value));
        drop(waiting);
        let server = self.clone();
        self.tasks
            .spawn_blocking_on(move || server.write_settings_to_keep(), &self.runtime);
    }

    fn write_settings_to_keep(&self) {
        // Taken under the lock of the writer, so that an old value can't come after a new one.
        let _writer = lock(&self.settings_writer);
        let changes: Vec<_> = std::mem::take(&mut *lock(&self.settings_to_keep))
            .into_iter()
            .map(|(path, value)| Change::new(path, To::Value(value)))
            .collect();
        if changes.is_empty() {
            return;
        }
        let who = Actor {
            name: "Server".to_owned(),
            console: true,
        };
        if let Err(error) = self.change_settings(&who, &changes) {
            warn!("A changed setting only counts until the server restarts: {error}");
        }
    }

    /// Takes over what somebody has changed in the file. It doesn't belong into a tick either.
    ///
    /// # Errors
    /// If there is a mistake in the file. Nothing has changed then.
    pub fn reload_settings(&self, who: &Actor) -> Result<Vec<Changed>, SettingsError> {
        let changed = self
            .settings()
            .reload(who, |paths| self.follow_settings(paths))?;
        self.fire_events_of(&changed);
        Ok(changed)
    }

    /// What plugins hear of. A follower must not do that: a listener can change settings itself,
    /// and that waits until all followers are done.
    fn fire_events_of(&self, changed: &[Changed]) {
        let whitelist = ["white_list", "enforce_whitelist"];
        if changed
            .iter()
            .any(|change| whitelist.contains(&change.path.as_str()))
        {
            kick_non_whitelisted_players(self);
        }
    }

    /// What a command has set in place of a setting until the server restarts, if it did:
    /// `/tick rate`, `/defaultgamemode`, or the management interface.
    #[must_use]
    pub fn setting_until_restart(&self, path: &str) -> Option<String> {
        let basic = &self.basic_config;
        let management = &self.management_hub.settings;
        let differs = |now: bool, setting: bool| (now != setting).then(|| now.to_string());
        match path {
            "tps" => {
                let now = self.tick_rate_manager.tickrate();
                ((now - basic.tps).abs() > f32::EPSILON).then(|| now.to_string())
            }
            "default_gamemode" => {
                let now = self
                    .defaultgamemode
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .gamemode;
                (now != basic.default_gamemode).then(|| format!("{now:?}"))
            }
            "player_idle_timeout" => {
                let now = self.player_idle_timeout.load(Ordering::Relaxed);
                (now != basic.player_idle_timeout).then(|| now.to_string())
            }
            "white_list" => differs(self.white_list.load(Ordering::Relaxed), basic.white_list),
            "allow_flight" => differs(
                management.allow_flight.load(Ordering::Relaxed),
                basic.allow_flight,
            ),
            _ => None,
        }
    }

    fn follow_settings(&self, changed: &[String]) {
        for (paths, follow) in FOLLOWERS {
            if changed.iter().any(|path| paths.contains(&path.as_str())) {
                follow(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FOLLOWERS;
    use crate::entity::ai::test_support::{
        java_sound_recipient, read_java_packets_through_marker, server,
    };
    use crate::entity::{Entity, EntityBase, passive::cow::CowEntity};
    use crate::plugin::api::events::player::player_kick::PlayerKickEvent;
    use crate::plugin::{EventPriority, EventRwHandler};
    use crate::server::Server;
    use pumpkin_config::settings::{Actor, Change, To};
    use pumpkin_data::packet::CURRENT_MC_VERSION;
    use pumpkin_data::{damage::DamageType, entity::EntityType};
    use pumpkin_protocol::{
        MultiVersionJavaPacket,
        java::{
            client::play::{CKeepAlive, CSetChunkCacheRadius, CSetSimulationDistance, CSwingArm},
            packet_decoder::TCPNetworkDecoder,
            server::play::SAttack,
        },
    };
    use pumpkin_util::{GameMode, Hand};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn console() -> Actor {
        Actor {
            name: "Console".to_string(),
            console: true,
        }
    }

    fn set(path: &str, value: &str) -> Change {
        Change::new(path, To::Value(value.to_string()))
    }

    #[tokio::test]
    async fn a_change_reaches_everything_that_keeps_a_copy() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        for path in FOLLOWERS.iter().flat_map(|(paths, _)| *paths) {
            let effect = server.settings().get(path)?.setting.effect;
            assert!(effect.is_live(), "{path} is {effect}");
        }

        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "# Mine\ntps = 20.0\n")?;
        server.use_settings_file(file.clone(), Vec::new());
        // Somebody used the command before. The setting is off already, but the owner says so now.
        server.white_list.store(true, Ordering::Relaxed);
        assert_eq!(
            server.setting_until_restart("white_list").as_deref(),
            Some("true")
        );

        server.change_settings(
            &console(),
            &[
                set("tps", "10"),
                set("white_list", "false"),
                set("default_gamemode", "Creative"),
                set("allow_flight", "true"),
                set("networking.java.motd", "Hello"),
                set("networking.java.max_players", "7"),
                set("networking.management.status_heartbeat_interval", "9"),
            ],
        )?;

        assert!((server.tick_rate_manager.tickrate() - 10.0).abs() < f32::EPSILON);
        assert!(!server.white_list.load(Ordering::Relaxed));
        assert_eq!(server.setting_until_restart("white_list"), None);
        assert_eq!(
            server.defaultgamemode.lock().unwrap().gamemode,
            GameMode::Creative
        );
        assert_eq!(server.max_players(), 7);
        let status = server.get_status().lock().unwrap().get_status_response(0);
        assert_eq!(status.players.map(|players| players.max), Some(7));
        assert_eq!(status.description.get_text(), "Hello");
        let management = &server.management_hub.settings;
        assert!(management.allow_flight.load(Ordering::Relaxed));
        assert_eq!(
            management.status_heartbeat_interval.load(Ordering::Relaxed),
            9
        );

        std::fs::write(
            &file,
            std::fs::read_to_string(&file)?.replace("10.0", "15.0"),
        )?;
        server.reload_settings(&console())?;
        assert!((server.tick_rate_manager.tickrate() - 15.0).abs() < f32::EPSILON);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn players_get_new_distances_in_their_next_tick() -> TestResult {
        const MARKER: i64 = 1;

        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file, Vec::new());
        let world = server.worlds.load().first().cloned().ok_or("no world")?;
        let (player, peer) = java_sound_recipient(&server, &world, "viewer")?;
        player.tick(&server);

        server.change_settings(
            &console(),
            &[
                set("networking.java.view_distance", "5"),
                set("networking.java.simulation_distance", "3"),
            ],
        )?;
        player.tick(&server);

        assert_eq!(player.watched_section.load().view_distance.get(), 5);
        let client = player.client.java().ok_or("no Java client")?;
        client.try_send_packet(&CKeepAlive::new(MARKER));
        let mut decoder = TCPNetworkDecoder::new(tokio::io::BufReader::new(peer));
        let packets =
            read_java_packets_through_marker(&mut decoder, CURRENT_MC_VERSION, MARKER).await?;
        for (id, distance) in [
            (CSetChunkCacheRadius::to_id(CURRENT_MC_VERSION), 5),
            (CSetSimulationDistance::to_id(CURRENT_MC_VERSION), 3),
        ] {
            let sent: Vec<_> = packets.iter().filter(|packet| packet.id == id).collect();
            assert_eq!(sent.len(), 1, "packet {id}");
            assert_eq!(sent[0].payload.as_ref(), [distance]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_last_kept_value_wins() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file.clone(), Vec::new());
        for minutes in (0..=50).rev() {
            server.keep_setting("player_idle_timeout", minutes.to_string());
            server.keep_setting("white_list", (minutes % 2 == 0).to_string());
        }
        server.tasks.close();
        server.tasks.wait().await;
        assert!(server.white_list.load(Ordering::Relaxed));
        assert_eq!(server.player_idle_timeout.load(Ordering::Relaxed), 0);
        assert!(std::fs::read_to_string(&file)?.contains("white_list = true"));
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn without_pvp_players_only_hurt_mobs() -> TestResult {
        const MARKER: i64 = 1;

        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file, Vec::new());
        let world = server.worlds.load().first().cloned().ok_or("no world")?;
        let (attacker, _peer) = java_sound_recipient(&server, &world, "attacker")?;
        let (victim, peer) = java_sound_recipient(&server, &world, "victim")?;
        for player in [&attacker, &victim] {
            player.set_client_loaded(true);
        }
        let new_entity = |kind| Entity::new(world.clone(), attacker.position(), kind);
        let cow = CowEntity::new(new_entity(&EntityType::COW));
        world.spawn_entity_non_save(cow.clone());
        let health = |entity: &dyn EntityBase| {
            entity
                .get_living_entity()
                .map(|living| living.health.load())
        };
        let attack = |target: &dyn EntityBase| -> TestResult {
            let packet = SAttack {
                entity_id: target.get_entity().entity_id.into(),
            };
            let client = attacker.client.java().ok_or("no Java client")?;
            client.handle_attack(&attacker, &packet, &server);
            Ok(())
        };

        server.change_settings(
            &console(),
            &[set("pvp.enabled", "false"), set("pvp.swing", "false")],
        )?;
        let (cow_before, before) = (health(cow.as_ref()), health(victim.as_ref()));
        attack(cow.as_ref())?;
        attack(victim.as_ref())?;
        let arrow = new_entity(&EntityType::ARROW);
        let shot = || {
            let (arrow, shooter) = (
                Some(&arrow as &dyn EntityBase),
                Some(attacker.as_ref() as _),
            );
            victim.damage_with_context(
                victim.as_ref(),
                2.0,
                DamageType::ARROW,
                None,
                arrow,
                shooter,
            )
        };
        assert!(!shot());
        attacker.swing_hand(Hand::Right, false);
        assert!(health(cow.as_ref()) < cow_before);
        assert_eq!(health(victim.as_ref()), before);

        let client = victim.client.java().ok_or("no Java client")?;
        client.try_send_packet(&CKeepAlive::new(MARKER));
        let mut decoder = TCPNetworkDecoder::new(tokio::io::BufReader::new(peer));
        let packets =
            read_java_packets_through_marker(&mut decoder, CURRENT_MC_VERSION, MARKER).await?;
        let swing = CSwingArm::to_id(CURRENT_MC_VERSION);
        assert!(packets.iter().all(|packet| packet.id != swing));

        server.change_settings(&console(), &[set("pvp.enabled", "true")])?;
        assert!(shot());
        assert!(health(victim.as_ref()) < before);
        Ok(())
    }

    /// Turns the whitelist off again, like a plugin could.
    struct Forgiving;

    impl EventRwHandler<PlayerKickEvent> for Forgiving {
        fn handle<'a>(
            &'a self,
            server: &'a Arc<Server>,
            event: &'a mut PlayerKickEvent,
        ) -> crate::plugin::BoxFuture<'a, ()> {
            Box::pin(async move {
                event.cancelled = server
                    .change_settings(&console(), &[set("white_list", "false")])
                    .is_ok();
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_plugin_can_change_settings_while_somebody_is_kicked() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file, Vec::new());
        let world = server.worlds.load().first().cloned().ok_or("no world")?;
        let _player = java_sound_recipient(&server, &world, "stranger")?;
        server
            .plugin_manager
            .register_blocking(Arc::new(Forgiving), EventPriority::Normal, None);

        // Its own thread, because one that hangs would keep the runtime from ending.
        let (done, changing) = tokio::sync::oneshot::channel();
        std::thread::spawn({
            let server = server.clone();
            move || {
                let on = [set("enforce_whitelist", "true"), set("white_list", "true")];
                let _ = done.send(server.change_settings(&console(), &on).is_ok());
            }
        });
        let changed = tokio::time::timeout(std::time::Duration::from_secs(10), changing).await??;
        assert!(changed);
        assert!(!server.basic_config.white_list);
        Ok(())
    }
}
