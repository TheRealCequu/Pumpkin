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

/// Entity limits, entity tick throttling and resting entities.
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
    /// Lets entities rest that are far from every player.
    #[toml(default = Self::default().activation_range)]
    pub activation_range: ActivationRangeConfig,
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
    /// Whether a limit counts for the area around each player or for a whole region.
    #[toml(default = Self::default().scope)]
    pub scope: EntityLimitScope,
    /// Chunks that may lie between the simulation areas of two players for them to share a budget.
    #[toml(default = Self::default().merge_distance)]
    pub merge_distance: u32,
    /// Most minecarts of every kind in one area.
    #[toml(default = Self::default().minecarts)]
    #[setting(range = 1..)]
    pub minecarts: u32,
    /// Most boats and rafts in one area.
    #[toml(default = Self::default().boats)]
    #[setting(range = 1..)]
    pub boats: u32,
    /// Most projectiles that don't belong to a player in one area.
    #[toml(default = Self::default().projectiles)]
    #[setting(range = 1..)]
    pub projectiles: u32,
    /// Most monsters in one area.
    #[toml(default = Self::default().hostile_mobs)]
    #[setting(range = 1..)]
    pub hostile_mobs: u32,
    /// Most animals and other peaceful mobs in one area.
    #[toml(default = Self::default().animals)]
    #[setting(range = 1..)]
    pub animals: u32,
    /// Most villagers and wandering traders in one area. Villagers with a profession always spawn.
    #[toml(default = Self::default().villagers)]
    #[setting(range = 1..)]
    pub villagers: u32,
    /// Most end crystals in one area.
    #[toml(default = Self::default().end_crystals)]
    #[setting(range = 1..)]
    pub end_crystals: u32,
    /// Most ignited TNT in one area.
    #[toml(default = Self::default().primed_tnt)]
    #[setting(range = 1..)]
    pub primed_tnt: u32,
    /// Most falling blocks in one area.
    #[toml(default = Self::default().falling_blocks)]
    #[setting(range = 1..)]
    pub falling_blocks: u32,
    /// Most armor stands in one area.
    #[toml(default = Self::default().armor_stands)]
    #[setting(range = 1..)]
    pub armor_stands: u32,
    /// Most dropped items in one area. 0 means no limit.
    #[toml(default = Self::default().items)]
    pub items: u32,
    /// Most entities of a whole region together. Without region threading, of the whole world.
    #[toml(default = Self::default().global)]
    #[setting(range = 1..)]
    pub global: u32,
    /// Entities of a region that may use a portal per second. 0 means no limit.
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

/// Lets entities rest that are far from every player. A resting entity only counts its timers and
/// can despawn, and ticks for a second or a few now and then.
#[derive(Deserialize, Serialize, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(live)]
pub struct ActivationRangeConfig {
    /// Whether entities far from every player rest.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Blocks around players, without the height, in which monsters don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().monsters)]
    #[setting(range = 0..=128)]
    pub monsters: u32,
    /// Blocks around players, without the height, in which animals and golems don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().animals)]
    #[setting(range = 0..=128)]
    pub animals: u32,
    /// Blocks around players, without the height, in which illagers, witches and ravagers don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().raiders)]
    #[setting(range = 0..=128)]
    pub raiders: u32,
    /// Blocks around players, without the height, in which villagers and wandering traders don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().villagers)]
    #[setting(range = 0..=128)]
    pub villagers: u32,
    /// Blocks around players, without the height, in which bats, bees, parrots, allays, phantoms and ghasts don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().flying)]
    #[setting(range = 0..=128)]
    pub flying: u32,
    /// Blocks around players, without the height, in which fish, squids, dolphins and axolotls don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().water)]
    #[setting(range = 0..=128)]
    pub water: u32,
    /// Blocks around players, without the height, in which armor stands and mannequins don't rest. 0 means that they never
    /// rest.
    #[toml(default = Self::default().misc)]
    #[setting(range = 0..=128)]
    pub misc: u32,
}

impl Default for ActivationRangeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            monsters: 32,
            animals: 32,
            raiders: 64,
            villagers: 32,
            flying: 32,
            water: 16,
            misc: 16,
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
    /// How busy the server has to be before it skips ticks. 0.5 is half of the time a tick may
    /// take, 1.0 all of it.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// How busy the server has to be before it skips the most ticks. 1.0 is all of the time a tick
    /// may take.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Most ticks skipped in a row.
    #[toml(default = Self::default().max_skip_interval)]
    #[setting(range = 0..=100)]
    pub max_skip_interval: u32,
    /// Higher values skip later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0.1..=10.0)]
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
    /// How busy the server has to be before it skips ticks. 0.5 is half of the time a tick may
    /// take, 1.0 all of it.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// How busy the server has to be before it skips the most ticks. 1.0 is all of the time a tick
    /// may take.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Most ticks skipped in a row.
    #[toml(default = Self::default().max_skip_interval)]
    #[setting(range = 0..=100)]
    pub max_skip_interval: u32,
    /// Higher values skip later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0.1..=10.0)]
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
    #[setting(range = 1..=200)]
    pub physics_ticks: u32,
    /// Ticks between pickup checks of a resting item.
    #[toml(default = Self::default().pickup_check_ticks)]
    #[setting(range = 1..=200)]
    pub pickup_check_ticks: u32,
    /// Ticks between merge checks of a resting item.
    #[toml(default = Self::default().merge_check_ticks)]
    #[setting(range = 1..=200)]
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
    #[setting(range = 50..=600000)]
    pub period_ms: u64,
    /// Activations within the period from which on a component stays off.
    #[toml(default = Self::default().default_threshold)]
    #[setting(range = 1..)]
    pub default_threshold: u32,
    /// Thresholds for single blocks.
    #[toml(default = Self::default().overrides)]
    #[setting(range = 1..)]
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
    /// How busy the server has to be before it runs fewer block ticks. 0.5 is half of the time a
    /// tick may take, 1.0 all of it.
    #[toml(default = Self::default().start_threshold)]
    #[setting(range = 0..)]
    pub start_threshold: f64,
    /// How busy the server has to be before it runs the fewest block ticks. 1.0 is all of the time
    /// a tick may take.
    #[toml(default = Self::default().max_threshold)]
    #[setting(range = 0..)]
    pub max_threshold: f64,
    /// Block ticks per tick at `start_threshold`. There is no limit below it.
    #[toml(default = Self::default().base_budget)]
    #[setting(range = 1..)]
    pub base_budget: u32,
    /// Block ticks that always run per tick, however busy the server is.
    #[toml(default = Self::default().min_budget)]
    #[setting(range = 16..)]
    pub min_budget: u32,
    /// Largest share taken off `base_budget`.
    #[toml(default = Self::default().max_throttle_ratio)]
    #[setting(range = 0..=1)]
    pub max_throttle_ratio: f64,
    /// Higher values throttle later. 1.0 is linear.
    #[toml(default = Self::default().curve)]
    #[setting(range = 0.1..=10.0)]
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
