use pumpkin_macros::Settings;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{chunk::ChunkConfig, lighting::LightingEngineConfig};

/// Configuration for world and level-specific settings.
///
/// Currently, it includes chunk-related options; more settings may be added later.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml, Settings)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct LevelConfig {
    /// Configuration for chunk behaviour and management.
    #[toml(default = Self::default().chunk)]
    pub chunk: ChunkConfig,
    /// How light is calculated: default like in vanilla, full makes everything bright, dark makes
    /// everything dark. full and dark overwrite the saved light of every chunk that is loaded, and
    /// default doesn't bring it back. Make a backup of the world before you try them.
    #[serde(default)]
    #[toml(default = Self::default().lighting)]
    #[setting(restart)]
    pub lighting: LightingEngineConfig,
    /// Saves the worlds and players every this many ticks. 20 ticks are a second, 6000 are 5
    /// minutes. 0 turns it off.
    #[serde(default = "default_autosave_ticks")]
    #[toml(default = Self::default().autosave_ticks)]
    #[setting(live)]
    pub autosave_ticks: u64,
    /// Margins for ticking entities in parallel islands.
    #[serde(default)]
    #[toml(default = Self::default().entity_islands)]
    pub entity_islands: EntityIslandsConfig,
    /// Threads that read and write world files. 0 picks the core count, at least 16. Raise it for
    /// slow storage, such as network volumes.
    #[serde(default)]
    #[toml(default = Self::default().chunk_io_threads)]
    #[setting(restart, range = 0..=256)]
    pub chunk_io_threads: usize,
    /// Lets pistons duplicate TNT, carpets and rails like in vanilla.
    #[serde(default)]
    #[toml(default = Self::default().allow_tnt_duplication)]
    #[setting(live)]
    pub allow_tnt_duplication: bool,
    /// More worlds to load when the server starts, like `"Spawn"`, each by the name of its folder.
    /// The folder is next to the one of the main world or in it. For another dimension add it to
    /// the name: `"Spawn the_nether"`. `/phynix worlds load` puts a world here by itself.
    #[serde(default)]
    #[toml(default = Self::default().extra_worlds)]
    #[setting(restart)]
    pub extra_worlds: Vec<String>,
    /// The world where new players start and dead ones come back who have no bed, like `"Spawn"`.
    /// Empty stands for the main world.
    #[serde(default)]
    #[toml(default = Self::default().spawn_world)]
    #[setting(live)]
    pub spawn_world: String,
    /// Worlds that stay empty where nobody has built, like `"Spawn"` for a map in the void. Without
    /// it the server makes normal terrain around such a map. It counts for a world the next time
    /// that one is loaded. What was made before stays.
    #[serde(default)]
    #[toml(default = Self::default().void_worlds)]
    #[setting(live)]
    pub void_worlds: Vec<String>,
    // TODO: More options
}

/// Safety margins for ticking entities in parallel islands. Lower values tick more entities in
/// parallel but can let interactions run out of tick order.
#[derive(Deserialize, Serialize, Clone, Copy, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct EntityIslandsConfig {
    /// How many blocks around it a mob may affect others, used to run mobs at the same time. Leave
    /// it as it is unless mobs behave strangely.
    #[serde(deserialize_with = "EntityIslandsConfig::deserialize_unaudited_reach")]
    #[toml(default = Self::default().unaudited_reach, with = unaudited_reach)]
    #[setting(range = 0..)]
    pub unaudited_reach: f64,
    /// How many blocks a hit may throw a mob in one tick. Raise it if TNT cannons don't work right.
    #[serde(deserialize_with = "EntityIslandsConfig::deserialize_knockback_reach")]
    #[toml(default = Self::default().knockback_reach, with = knockback_reach)]
    #[setting(range = 0..)]
    pub knockback_reach: f64,
}

impl EntityIslandsConfig {
    fn deserialize_unaudited_reach<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<f64, D::Error> {
        deserialize_margin(deserializer, Self::default().unaudited_reach)
    }

    fn deserialize_knockback_reach<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<f64, D::Error> {
        deserialize_margin(deserializer, Self::default().knockback_reach)
    }
}

fn deserialize_margin<'de, D: Deserializer<'de>>(
    deserializer: D,
    fallback: f64,
) -> Result<f64, D::Error> {
    let value = f64::deserialize(deserializer)?;
    Ok(if value.is_finite() {
        value.max(0.0)
    } else {
        fallback
    })
}

impl Default for EntityIslandsConfig {
    fn default() -> Self {
        Self {
            unaudited_reach: 16.0,
            knockback_reach: 4.0,
        }
    }
}

const fn default_autosave_ticks() -> u64 {
    6000 // Default to 5 minutes at 20 TPS
}

impl Default for LevelConfig {
    fn default() -> Self {
        Self {
            chunk: ChunkConfig::default(),
            lighting: LightingEngineConfig::default(),
            autosave_ticks: default_autosave_ticks(),
            entity_islands: EntityIslandsConfig::default(),
            chunk_io_threads: 0,
            allow_tnt_duplication: false,
            extra_worlds: Vec::new(),
            spawn_world: String::new(),
            void_worlds: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_level_config_enables_autosave() {
        assert_eq!(LevelConfig::default().autosave_ticks, 6000);
    }

    #[test]
    fn generated_config_round_trip_keeps_autosave_enabled() {
        let generated = toml::to_string(&LevelConfig::default()).unwrap();
        let reloaded: LevelConfig = toml::from_str(&generated).unwrap();
        assert_eq!(reloaded.autosave_ticks, 6000);
    }

    #[test]
    fn an_explicit_zero_still_disables_autosave() {
        let disabled = LevelConfig {
            autosave_ticks: 0,
            ..LevelConfig::default()
        };
        let generated = toml::to_string(&disabled).unwrap();
        let reloaded: LevelConfig = toml::from_str(&generated).unwrap();
        assert_eq!(reloaded.autosave_ticks, 0);
    }
}

mod unaudited_reach {
    pub fn from_toml<'de>(
        ctx: &mut toml_spanner::Context<'de>,
        item: &toml_spanner::Item<'de>,
    ) -> Result<f64, toml_spanner::Failed> {
        super::toml_margin(
            ctx,
            item,
            super::EntityIslandsConfig::default().unaudited_reach,
        )
    }
}

mod knockback_reach {
    pub fn from_toml<'de>(
        ctx: &mut toml_spanner::Context<'de>,
        item: &toml_spanner::Item<'de>,
    ) -> Result<f64, toml_spanner::Failed> {
        super::toml_margin(
            ctx,
            item,
            super::EntityIslandsConfig::default().knockback_reach,
        )
    }
}

fn toml_margin<'de>(
    ctx: &mut toml_spanner::Context<'de>,
    item: &toml_spanner::Item<'de>,
    fallback: f64,
) -> Result<f64, toml_spanner::Failed> {
    let value = <f64 as toml_spanner::FromToml>::from_toml(ctx, item)?;
    Ok(if value.is_finite() {
        value.max(0.0)
    } else {
        fallback
    })
}
