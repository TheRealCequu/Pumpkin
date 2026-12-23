use std::collections::BTreeMap;

use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Load dependent throttling, entity limits and cheaper ticking.
///
/// The load is the share of the tick budget in use: 0.0 is idle, 1.0 is a full tick.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct PerformanceConfig {
    /// Entity limits and entity tick throttling.
    #[toml(default = Self::default().entities)]
    pub entities: EntityPerformanceConfig,
    /// Block entity ticking.
    #[toml(default = Self::default().block_entities)]
    pub block_entities: BlockEntityPerformanceConfig,
    /// Dropped item ticking.
    #[toml(default = Self::default().items)]
    pub items: ItemPerformanceConfig,
    /// Redstone and scheduled block ticks.
    #[toml(default = Self::default().redstone)]
    pub redstone: RedstonePerformanceConfig,
}

/// Entity limits and entity tick throttling.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct EntityPerformanceConfig {
    /// How many entities of a kind may exist at once.
    #[toml(default = Self::default().limits)]
    pub limits: EntityLimitsConfig,
    /// Ticks entities less often under load.
    #[toml(default = Self::default().tick_throttling)]
    pub tick_throttling: EntityThrottlingConfig,
}

/// What an entity limit counts.
#[derive(
    Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Debug, Default, toml_spanner::Toml, Settings,
)]
#[serde(rename_all = "lowercase")]
#[toml(rename_all = "lowercase")]
pub enum EntityLimitScope {
    /// Every group of players that are close to each other has its own budget.
    #[default]
    Player,
    /// Every region has its own budget. Without region threading that is the whole world.
    Region,
}

/// Limits that only stop new entities. Existing entities are never removed.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct EntityLimitsConfig {
    /// Whether entity limits are active.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// What the limits count.
    #[toml(default = Self::default().scope)]
    pub scope: EntityLimitScope,
    /// Chunks that may lie between the simulation areas of two players for them to share a budget.
    #[toml(default = Self::default().merge_distance)]
    pub merge_distance: u32,
    /// Minecarts of every kind.
    #[toml(default = Self::default().minecarts)]
    pub minecarts: u32,
    /// Boats and rafts.
    #[toml(default = Self::default().boats)]
    pub boats: u32,
    /// Projectiles that don't belong to a player.
    #[toml(default = Self::default().projectiles)]
    pub projectiles: u32,
    /// Monsters.
    #[toml(default = Self::default().hostile_mobs)]
    pub hostile_mobs: u32,
    /// Every other mob.
    #[toml(default = Self::default().animals)]
    pub animals: u32,
    /// Villagers and wandering traders. Villagers with a profession always spawn.
    #[toml(default = Self::default().villagers)]
    pub villagers: u32,
    /// End crystals.
    #[toml(default = Self::default().end_crystals)]
    pub end_crystals: u32,
    /// Ignited TNT.
    #[toml(default = Self::default().primed_tnt)]
    pub primed_tnt: u32,
    /// Falling blocks.
    #[toml(default = Self::default().falling_blocks)]
    pub falling_blocks: u32,
    /// Armor stands.
    #[toml(default = Self::default().armor_stands)]
    pub armor_stands: u32,
    /// Dropped items. Set to 0 to disable.
    #[toml(default = Self::default().items)]
    pub items: u32,
    /// All entities of a region together. Without region threading, of the whole world.
    #[toml(default = Self::default().global)]
    pub global: u32,
    /// Entities of a region that may use a portal per second. Set to 0 to disable.
    #[toml(default = Self::default().portal_transfers_per_second)]
    pub portal_transfers_per_second: u32,
    /// Ticks between two warnings to the same player.
    #[toml(default = Self::default().warning_cooldown_ticks)]
    pub warning_cooldown_ticks: u32,
    /// Entity types without a limit.
    #[toml(default = Self::default().exempt_entity_types)]
    pub exempt_entity_types: Vec<String>,
    /// Items that always drop.
    #[toml(default = Self::default().exempt_items)]
    pub exempt_items: Vec<String>,
}

impl Default for EntityLimitsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            scope: EntityLimitScope::Player,
            merge_distance: 12,
            minecarts: 300,
            boats: 300,
            projectiles: 300,
            hostile_mobs: 150,
            animals: 200,
            villagers: 200,
            end_crystals: 300,
            primed_tnt: 300,
            falling_blocks: 500,
            armor_stands: 300,
            items: 3000,
            global: 10000,
            portal_transfers_per_second: 20,
            warning_cooldown_ticks: 100,
            exempt_entity_types: Vec::new(),
            exempt_items: [
                "ancient_debris",
                "netherite_scrap",
                "netherite_ingot",
                "netherite_block",
                "netherite_sword",
                "netherite_pickaxe",
                "netherite_axe",
                "netherite_shovel",
                "netherite_hoe",
                "netherite_helmet",
                "netherite_chestplate",
                "netherite_leggings",
                "netherite_boots",
                "netherite_upgrade_smithing_template",
                "elytra",
                "totem_of_undying",
                "nether_star",
                "beacon",
                "dragon_egg",
                "enchanted_golden_apple",
                "heart_of_the_sea",
            ]
            .map(|item| format!("minecraft:{item}"))
            .to_vec(),
        }
    }
}

/// Ticks entities less often under load.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct EntityThrottlingConfig {
    /// Whether entity ticks are throttled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Load above which ticks are skipped.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// Load at which `max_skip_interval` is reached.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Most ticks skipped in a row.
    #[toml(default = Self::default().max_skip_interval)]
    pub max_skip_interval: u32,
    /// Higher values throttle later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0..)]
    pub curve: f64,
}

impl Default for EntityThrottlingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            start_threshold: 0.4,
            max_threshold: 0.9,
            max_skip_interval: 3,
            curve: 3.0,
        }
    }
}

/// Block entity ticking.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct BlockEntityPerformanceConfig {
    /// Lets hoppers sleep for a second while there is nothing to move. A sleeping hopper wakes
    /// up when its inventory changes or an item falls into it.
    #[toml(default = Self::default().lazy_hoppers)]
    #[setting(live)]
    pub lazy_hoppers: bool,
    /// Ticks block entities less often under load.
    #[toml(default = Self::default().tick_throttling)]
    pub tick_throttling: BlockEntityThrottlingConfig,
}

/// Ticks block entities less often under load.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct BlockEntityThrottlingConfig {
    /// Whether block entity ticks are throttled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Load above which ticks are skipped.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// Load at which `max_skip_interval` is reached.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Most ticks skipped in a row.
    #[toml(default = Self::default().max_skip_interval)]
    pub max_skip_interval: u32,
    /// Higher values throttle later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0..)]
    pub curve: f64,
}

impl Default for BlockEntityThrottlingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            start_threshold: 0.4,
            max_threshold: 0.9,
            max_skip_interval: 2,
            curve: 3.0,
        }
    }
}

/// Dropped item ticking.
#[derive(Deserialize, Serialize, Default, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct ItemPerformanceConfig {
    /// Ticks dropped items less often.
    #[toml(default = Self::default().lazy_ticking)]
    pub lazy_ticking: LazyItemConfig,
}

/// Ticks dropped items less often.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct LazyItemConfig {
    /// Whether items are ticked lazily.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Ticks between movement updates of a resting item.
    #[toml(default = Self::default().physics_ticks)]
    pub physics_ticks: u32,
    /// Ticks between pickup checks of a resting item.
    #[toml(default = Self::default().pickup_check_ticks)]
    pub pickup_check_ticks: u32,
    /// Ticks between merge checks of a resting item.
    #[toml(default = Self::default().merge_check_ticks)]
    pub merge_check_ticks: u32,
    /// Ticks an item has to lie still to count as resting.
    #[toml(default = Self::default().rest_threshold)]
    pub rest_threshold: u32,
}

impl Default for LazyItemConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            physics_ticks: 10,
            pickup_check_ticks: 5,
            merge_check_ticks: 40,
            rest_threshold: 20,
        }
    }
}

/// Redstone and scheduled block ticks.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct RedstonePerformanceConfig {
    /// Turns fast redstone clocks off.
    #[toml(default = Self::default().activation_limit)]
    pub activation_limit: RedstoneActivationLimitConfig,
    /// Spreads scheduled block ticks over more ticks under load.
    #[toml(default = Self::default().update_throttling)]
    pub update_throttling: BlockUpdateThrottlingConfig,
    /// Runs scheduled block ticks and pistons only where entities tick. Vanilla also runs them
    /// one chunk further out, while the TNT and minecarts there stand still.
    #[toml(default = Self::default().tick_blocks_only_with_entities)]
    #[setting(live)]
    pub tick_blocks_only_with_entities: bool,
}

impl Default for RedstonePerformanceConfig {
    fn default() -> Self {
        Self {
            activation_limit: RedstoneActivationLimitConfig::default(),
            update_throttling: BlockUpdateThrottlingConfig::default(),
            tick_blocks_only_with_entities: true,
        }
    }
}

/// Turns off diodes, observers and redstone torches that switch on too often.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct RedstoneActivationLimitConfig {
    /// Whether the limit is active.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Milliseconds over which activations are counted.
    #[toml(default = Self::default().period_ms)]
    pub period_ms: u64,
    /// Activations within the period from which on a component stays off.
    #[toml(default = Self::default().default_threshold)]
    pub default_threshold: u32,
    /// Thresholds for single blocks.
    #[toml(default = Self::default().overrides)]
    pub overrides: BTreeMap<String, u32>,
}

impl Default for RedstoneActivationLimitConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            period_ms: 3000,
            default_threshold: 10,
            overrides: BTreeMap::from([("minecraft:observer".to_string(), 12)]),
        }
    }
}

/// Spreads scheduled block ticks over more ticks under load. Ticks over the budget keep their
/// order and run first in the next tick.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct BlockUpdateThrottlingConfig {
    /// Whether scheduled block ticks are throttled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Load above which the budget shrinks.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// Load at which `max_throttle_ratio` is reached.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Block ticks per tick at `start_threshold`. There is no limit below it.
    #[toml(default = Self::default().base_budget)]
    pub base_budget: u32,
    /// Smallest budget.
    #[toml(default = Self::default().min_budget)]
    pub min_budget: u32,
    /// Largest share taken off `base_budget`.
    #[toml(default = Self::default().max_throttle_ratio)]
    #[setting(range = 0..=1)]
    pub max_throttle_ratio: f64,
    /// Higher values throttle later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0..)]
    pub curve: f64,
}

impl Default for BlockUpdateThrottlingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            start_threshold: 0.4,
            max_threshold: 0.9,
            base_budget: 512,
            min_budget: 64,
            max_throttle_ratio: 0.75,
            curve: 3.0,
        }
    }
}

impl PerformanceConfig {
    /// The start of the throttling has to come before its end.
    pub(crate) fn check(&self) -> Result<(), String> {
        let entities = &self.entities.tick_throttling;
        let block_entities = &self.block_entities.tick_throttling;
        let updates = &self.redstone.update_throttling;
        for (name, start, max) in [
            (
                "entities.tick_throttling",
                entities.start_threshold,
                entities.max_threshold,
            ),
            (
                "block_entities.tick_throttling",
                block_entities.start_threshold,
                block_entities.max_threshold,
            ),
            (
                "redstone.update_throttling",
                updates.start_threshold,
                updates.max_threshold,
            ),
        ] {
            if start.partial_cmp(&max) != Some(std::cmp::Ordering::Less) {
                return Err(format!(
                    "performance.{name}.start_threshold ({start}) must be less than max_threshold ({max})."
                ));
            }
        }
        Ok(())
    }
}
