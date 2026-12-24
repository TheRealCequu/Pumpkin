//! The worlds next to the main one: finding their files, and loading those that the settings name.

use std::path::Path;
use std::sync::Arc;

use pumpkin_config::settings::Shown;
use pumpkin_data::dimension::Dimension;
use pumpkin_world::level::Level;
use pumpkin_world::world_info::data_files::holds_a_world;
use tracing::{error, info, warn};

use super::Server;
use crate::world::World;
use crate::world::region::threads::{is_called, plain_name};

/// The setting with the worlds to load at every start.
pub const EXTRA_WORLDS: &str = "world.extra_worlds";

/// The dimensions that a world can be loaded with.
const DIMENSIONS: [Dimension; 3] = [
    Dimension::OVERWORLD,
    Dimension::THE_NETHER,
    Dimension::THE_END,
];

/// Folders in the main world that are its older Nether and End.
const DIMENSION_FOLDERS: [&str; 2] = ["DIM-1", "DIM1"];

pub(super) fn dimensions_in(folder: &Path) -> Vec<Dimension> {
    let mut dimensions = DIMENSIONS.to_vec();
    dimensions.retain(|dimension| {
        Level::dimension_folder(folder, dimension)
            .join("region")
            .is_dir()
    });
    dimensions
}

pub(super) fn holds_world(folder: &Path) -> bool {
    folder.join("level.dat").is_file() || !dimensions_in(folder).is_empty()
}

fn short_name(dimension: &Dimension) -> &'static str {
    let name = dimension.minecraft_name;
    name.strip_prefix("minecraft:").unwrap_or(name)
}

impl Server {
    /// Splits the name of a world and the dimension after it, like in `Spawn the_nether`. The
    /// dimensions of the main world are called by the dimension alone.
    pub(crate) fn world_and_dimension(&self, text: &str) -> (String, Option<Dimension>) {
        for dimension in DIMENSIONS {
            let full = dimension.minecraft_name;
            let short = short_name(&dimension);
            if text == full || text == short {
                return (
                    self.basic_config.default_level_name.clone(),
                    Some(dimension),
                );
            }
            let name = text.strip_suffix(full).or_else(|| text.strip_suffix(short));
            if let Some(name) = name.filter(|name| name.ends_with(' ')) {
                return (name.trim_end().to_string(), Some(dimension));
            }
        }
        (text.to_string(), None)
    }

    /// Loads a world whose files are there. `text` is its name and maybe the dimension.
    pub(crate) fn load_saved_world(self: &Arc<Self>, text: &str) -> Result<Arc<World>, String> {
        let (name, wanted) = self.world_and_dimension(text);
        let dimension = self
            .saved_dimensions(&name)?
            .into_iter()
            .find(|dimension| wanted.as_ref().is_none_or(|wanted| wanted == dimension))
            .ok_or_else(|| {
                let others = self.worlds_to_load();
                let others = if others.is_empty() {
                    String::new()
                } else {
                    format!(" There is: {}.", others.join(", "))
                };
                format!("There are no files of a world called {text}.{others}")
            })?;
        self.check_seed_of(&name, &dimension)
            .and_then(|()| self.create_world(name.clone(), dimension))
            .map_err(|error| format!("{name} isn't loaded: {error}."))
    }

    /// [`Self::check_seed`] for the world with this name.
    pub(crate) fn check_seed_of(&self, name: &str, dimension: &Dimension) -> Result<(), String> {
        let folder =
            super::world_storage_path(&self.basic_config.get_world_path(), Path::new(name))
                .ok_or("a world can't be called that")?;
        self.check_seed(&folder, dimension)
    }

    /// Refuses chunks whose seed nobody knows. With another one, the new chunks wouldn't fit to them,
    /// except for empty ones.
    pub(super) fn check_seed(&self, folder: &Path, dimension: &Dimension) -> Result<(), String> {
        if holds_a_world(folder)
            && !self.is_void_world(folder, dimension)
            && self.level_info_for_root(folder)?.is_none()
        {
            return Err("it has chunks, but no level.dat with its seed".to_string());
        }
        Ok(())
    }

    /// The worlds that are saved in the main world's folder or next to it and aren't loaded, as
    /// [`Self::load_saved_world`] takes them.
    pub(crate) fn worlds_to_load(&self) -> Vec<String> {
        let main = self.basic_config.get_world_path();
        let mut names = Vec::new();
        for folder in [main.as_path(), main.parent().unwrap_or(Path::new(""))] {
            // The folder next to a relative path has no name.
            let folder = if folder.as_os_str().is_empty() {
                Path::new(".")
            } else {
                folder
            };
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            names.extend(entries.filter_map(|entry| entry.file_name().into_string().ok()));
        }
        names.retain(|name| !DIMENSION_FOLDERS.contains(&name.as_str()));
        names.sort_unstable();
        names.dedup();
        let mut worlds = Vec::new();
        for name in names {
            let Some(path) = super::world_storage_path(&main, Path::new(&name)) else {
                continue;
            };
            if path == main {
                continue;
            }
            for dimension in dimensions_in(&path) {
                if self.find_world(&path, &dimension).is_some() {
                    continue;
                }
                worlds.push(if dimension == Dimension::OVERWORLD {
                    name.clone()
                } else {
                    format!("{name} {}", short_name(&dimension))
                });
            }
        }
        worlds
    }

    /// Loads the worlds of `world.extra_worlds`. The server starts without one that can't be
    /// loaded.
    pub(crate) fn load_extra_worlds(self: &Arc<Self>) {
        let config = &self.advanced_config.world;
        for name in &config.extra_worlds {
            match self.load_saved_world(name.trim()) {
                Ok(world) => info!("Loaded {}", self.name_of_world(&world)),
                Err(problem) => error!("world.extra_worlds: {problem}"),
            }
        }
        if !config.spawn_world.trim().is_empty() && self.configured_spawn_world().is_none() {
            warn!(
                "world.spawn_world: {:?} isn't loaded, so players start in the main world until it is",
                config.spawn_world
            );
        }
        for entry in &config.void_worlds {
            if !self.is_there(entry) {
                warn!("world.void_worlds: there is no world called {entry:?}");
            }
        }
    }

    /// The world of `world.spawn_world`, if it is loaded.
    pub(super) fn configured_spawn_world(&self) -> Option<Arc<World>> {
        let name = plain_name(&self.advanced_config.world.spawn_world);
        if name.is_empty() {
            return None;
        }
        let worlds = self.worlds.load();
        let loaded = || worlds.iter().filter(|world| !world.is_unloading());
        loaded()
            .find(|world| plain_name(&self.name_of_world(world)) == name)
            .or_else(|| loaded().find(|world| is_called(world, &name)))
            .cloned()
    }

    /// The entries of a list in the settings as the next start finds them. The running server
    /// keeps the old ones when a list needs a restart.
    pub(crate) fn list_in_file(&self, setting: &str) -> Vec<String> {
        let view = self.settings().get(setting).ok();
        match view.map(|view| view.waiting.unwrap_or(view.value)) {
            Some(Shown::List(entries)) => entries,
            _ => Vec::new(),
        }
    }

    /// Whether `world.extra_worlds` names a world with this folder.
    pub(super) fn is_listed_world(&self, path: &Path) -> bool {
        let main = self.basic_config.get_world_path();
        self.list_in_file(EXTRA_WORLDS).iter().any(|entry| {
            let (name, _) = self.world_and_dimension(entry.trim());
            super::world_storage_path(&main, Path::new(&name)).as_deref() == Some(path)
        })
    }

    /// Whether `world.void_worlds` names the world in this folder.
    pub(super) fn is_void_world(&self, path: &Path, dimension: &Dimension) -> bool {
        let entries = &self.advanced_config.world.void_worlds;
        entries
            .iter()
            .any(|entry| self.is_meant(entry, path, dimension))
    }

    /// Whether an entry of `world.void_worlds` means the world in this folder, in upper or lower
    /// case. The Nether and the End of the main world go by their own names.
    fn is_meant(&self, entry: &str, path: &Path, dimension: &Dimension) -> bool {
        let main = self.basic_config.get_world_path();
        let is_main = path == main;
        let (name, wanted) = self.world_and_dimension(&plain_name(entry));
        let below = path.strip_prefix(&main).ok().filter(|_| !is_main);
        let folder = below
            .or_else(|| path.strip_prefix(main.parent()?).ok())
            .unwrap_or(path);
        let is_named = (is_main && name == self.basic_config.default_level_name)
            || plain_name(&name) == plain_name(&folder.to_string_lossy());
        let wanted = wanted.or_else(|| is_main.then_some(Dimension::OVERWORLD));
        is_named && wanted.is_none_or(|it| it.minecraft_name == dimension.minecraft_name)
    }

    /// Whether there is a world, loaded or not, that an entry of `world.void_worlds` means.
    fn is_there(&self, entry: &str) -> bool {
        let main = self.basic_config.get_world_path();
        let is_loaded = |world: &Arc<World>| {
            self.is_meant(
                entry,
                &world.level.level_folder.root_folder,
                &world.dimension,
            )
        };
        self.worlds.load().iter().any(is_loaded)
            || self.worlds_to_load().iter().any(|saved| {
                let (name, dimension) = self.world_and_dimension(saved);
                let dimension = dimension.unwrap_or(Dimension::OVERWORLD);
                super::world_storage_path(&main, Path::new(&name))
                    .is_some_and(|path| self.is_meant(entry, &path, &dimension))
            })
    }

    /// What `world.extra_worlds` has this world under.
    pub(crate) fn extra_world_entry(&self, world: &World) -> Option<String> {
        let folder = world.extra_world_name()?;
        let is_this_one = |entry: &String| {
            let (name, dimension) = self.world_and_dimension(entry.trim());
            Path::new(&name) == Path::new(&folder)
                && dimension
                    .or_else(|| self.saved_dimensions(&name).ok()?.into_iter().next())
                    .is_none_or(|dimension| dimension == world.dimension)
        };
        let entries = self.list_in_file(EXTRA_WORLDS);
        entries.into_iter().find(is_this_one)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use pumpkin_config::settings::{Actor, Change, To};
    use pumpkin_data::dimension::Dimension;
    use pumpkin_util::math::position::BlockPos;
    use pumpkin_world::chunk::ChunkData;

    use super::EXTRA_WORLDS;
    use crate::command::CommandSender;
    use crate::command::context::command_source::Origin;
    use crate::entity::EntityBase;
    use crate::entity::ai::test_support::{java_sound_recipient, server_with};
    use crate::plugin::api::events::world::weather_change::WeatherCause;
    use crate::server::Server;
    use crate::world::World;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn set_spawn_world(server: &Server, name: &str) -> TestResult {
        let console = Actor {
            name: "Console".into(),
            console: true,
        };
        let change = Change::new("world.spawn_world", To::Value(name.into()));
        server.change_settings(&console, &[change])?;
        Ok(())
    }

    /// Runs a command and waits for what it left for later.
    async fn command(
        server: &Arc<Server>,
        line: &str,
        done: impl Fn() -> bool,
    ) -> Result<(), String> {
        let source = CommandSender::Console
            .into_source(server)
            .with_origin(Origin::Typed);
        let dispatcher = server.command_dispatcher.load_full();
        dispatcher.handle_command(&source, line);
        for _ in 0..200 {
            if done() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(format!("nothing came of {line}"))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_world_beside_the_main_one_is_loaded_at_every_start() -> TestResult {
        let worlds = tempfile::tempdir()?;
        let folder = tempfile::tempdir_in(&worlds)?;
        let beside = folder.path().with_file_name("Spawn");
        std::fs::create_dir_all(beside.join("region"))?;
        let server = server_with(&folder, |_| {}).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file, Vec::new());
        let names = || server.list_in_file(EXTRA_WORLDS);
        assert_eq!(server.worlds_to_load(), ["Spawn"]);

        command(&server, "phynix worlds load Spawn", || names() == ["Spawn"]).await?;
        let spawn = server.get_world_by_name("Spawn").ok_or("not loaded")?;
        assert_eq!(spawn.level.level_folder.root_folder, beside);
        assert_eq!(spawn.extra_world_name().as_deref(), Some("Spawn"));

        server.load_extra_worlds();
        assert_eq!(server.worlds.load().len(), 2);

        spawn.set_time_of_day(18_000);
        spawn.level_time.lock().map_err(|_| "poisoned")?.world_age = 1_000_000;
        assert!(spawn.change_rain(true, WeatherCause::Command));
        drop(spawn);
        let gone = || server.worlds.load().len() == 1;
        command(&server, "phynix worlds unload Spawn", gone).await?;
        assert_eq!(names(), ["Spawn"]);

        // A plugin must not make a new one while the files are gone.
        let away = worlds.path().join("away");
        std::fs::rename(&beside, &away)?;
        let make = || server.create_world("Spawn".into(), Dimension::OVERWORLD);
        assert!(make().is_err());
        std::fs::rename(&away, &beside)?;
        let spawn = make()?;
        assert_eq!(spawn.get_time_of_day(), 18_000);
        assert_eq!(spawn.get_world_age(), 1_000_000);
        assert!(spawn.is_raining());
        drop(spawn);
        command(&server, "phynix worlds forget Spawn", || names().is_empty()).await?;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chunks_without_their_seed_are_not_loaded() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server_with(&folder, |_| {}).await?;
        // Somebody has prepared the folder.
        let worlds = server.basic_config.get_world_path();
        let prepared = crate::server::world_storage_path(&worlds, "made".as_ref());
        std::fs::create_dir_all(prepared.ok_or("no folder")?.join("datapacks"))?;
        let made = server.create_world("made".into(), Dimension::OVERWORLD)?;
        let seed = made.folder_info.load().world_gen_settings.seed;
        let made = made.level.level_folder.root_folder.clone();
        assert!(made.join("level.dat").is_file());
        server.unload_world("made").await?;
        std::fs::create_dir_all(made.join("region"))?;
        std::fs::write(made.join("region/r.0.0.mca"), "chunks")?;
        server.load_saved_world("made")?;
        server.unload_world("made").await?;

        let copied = made.with_file_name("copied");
        std::fs::create_dir_all(copied.join("region"))?;
        std::fs::copy(
            made.join("region/r.0.0.mca"),
            copied.join("region/r.0.0.mca"),
        )?;
        let refused = server.load_saved_world("copied").err().unwrap_or_default();
        assert!(refused.contains("no level.dat with its seed"), "{refused}");
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "[world]\nextra_worlds = [\"copied\"]\n")?;
        server.use_settings_file(file, Vec::new());
        let by_plugin = server.create_world("copied".into(), Dimension::OVERWORLD);
        assert!(by_plugin.is_err());
        assert_eq!(std::fs::read_dir(&copied)?.count(), 1);

        std::fs::create_dir_all(copied.join("data"))?;
        std::fs::copy(made.join("level.dat"), copied.join("level.dat"))?;
        let loaded = server.load_saved_world("copied")?;
        assert_eq!(loaded.folder_info.load().world_gen_settings.seed, seed);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_is_made_in_a_void_world() -> TestResult {
        let worlds = tempfile::tempdir()?;
        let folder = tempfile::tempdir_in(&worlds)?;
        let main = folder.path().file_name().ok_or("no name")?;
        let void = vec![main.to_string_lossy().into_owned(), "spawn".into()];
        for name in ["Spawn", "Arena"] {
            std::fs::create_dir_all(folder.path().with_file_name(name).join("region"))?;
        }
        // The seed of this one is lost, but nothing is made with it.
        let chunks = folder.path().with_file_name("Spawn/region/r.9.9.mca");
        std::fs::write(chunks, "chunks")?;
        let server = server_with(&folder, |config| config.world.void_worlds = void).await?;
        assert!(server.is_there("Spawn") && !server.is_there("Spwan"));
        let pos = BlockPos::new(100, server.worlds.load()[0].min_y, 100);
        for (world, is_empty) in [
            (server.worlds.load()[0].clone(), true),
            (server.load_saved_world("Spawn")?, true),
            (server.load_saved_world("Arena")?, false),
        ] {
            let chunk = pos.chunk_position();
            let fetched = world.level.try_get_or_fetch_chunk(chunk, |_| ());
            fetched.await.ok_or("no chunk")?;
            assert_eq!(world.get_block_state(&pos).is_air(), is_empty);
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_dead_come_back_to_the_right_one_of_several_overworlds() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server_with(&folder, |_| {}).await?;
        let file = folder.path().join("phynix.toml");
        std::fs::write(&file, "")?;
        server.use_settings_file(file, Vec::new());
        let main = server.worlds.load()[0].clone();
        let arena = server.create_world("Arena".into(), Dimension::OVERWORLD)?;
        let spawn_of = |world: &Arc<World>, x: i32| {
            let mut info = (**world.folder_info.load()).clone();
            (info.spawn_x, info.spawn_y, info.spawn_z) = (x, 70, 8);
            world.folder_info.store(Arc::new(info));
            for chunk in [BlockPos::new(x, 0, 8), BlockPos::new(x + 100, 0, 8)] {
                let chunk = chunk.chunk_position();
                let empty = ChunkData::empty_sync(chunk.x, chunk.y);
                world.level.loaded_chunks.insert(chunk, empty);
            }
        };
        spawn_of(&main, 8);
        spawn_of(&arena, 1000);
        let (player, _peer) = java_sound_recipient(&server, &arena, "Steve")?;
        let dies = || async {
            player.living_entity.health.store(0.0);
            player
                .living_entity
                .dead
                .store(true, std::sync::atomic::Ordering::Relaxed);
            player.respawn().await;
            let x = player.get_entity().pos.load().x;
            (player.world(), x.floor() as i32)
        };

        let (world, x) = dies().await;
        assert!(Arc::ptr_eq(&world, &main));
        assert_eq!(x, 8);

        set_spawn_world(&server, "arena")?;
        let (world, x) = dies().await;
        assert!(Arc::ptr_eq(&world, &arena));
        assert_eq!(x, 1000);

        player.set_respawn_point(&main, BlockPos::new(108, 70, 8), 0.0, 0.0, true);
        let (world, x) = dies().await;
        assert!(Arc::ptr_eq(&world, &main));
        assert_eq!(x, 108);
        Ok(())
    }
}
