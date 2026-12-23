use crate::entity::player::Player;
use crate::world::World;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when a creature spawns.
#[cancellable]
#[derive(Event, Clone)]
pub struct CreatureSpawnEvent {
    /// The ID of the spawned creature.
    pub entity_id: i32,

    /// The registry name of the entity type.
    pub entity_type: String,

    /// The position where the creature spawned.
    pub position: Vector3<f64>,

    /// The world in which the creature spawned.
    pub world: Arc<World>,

    /// The reason why the creature spawned, see [`CreatureSpawnReason`].
    pub spawn_reason: String,

    /// The player who caused the spawn, `None` for other sources such as a dispenser.
    pub player: Option<Arc<Player>>,
}

/// Why a creature spawned, sent to plugins as [`CreatureSpawnReason::as_str`]. The names are those of
/// Bukkit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CreatureSpawnReason {
    Natural,
    Jockey,
    Spawner,
    /// A thrown egg, or one that hatches.
    Egg,
    /// A player used a spawn egg, including making a baby from a mob.
    SpawnerEgg,
    Lightning,
    BuildSnowman,
    BuildIrongolem,
    BuildCoppergolem,
    BuildWither,
    /// Villagers called an iron golem.
    VillageDefense,
    /// A siege of zombies.
    VillageInvasion,
    Breeding,
    SlimeSplit,
    Reinforcements,
    NetherPortal,
    /// A dispenser dispensed a spawn egg.
    DispenseEgg,
    /// A zombie killed a villager.
    Infection,
    Cured,
    SilverfishBlock,
    /// A mob to ride on.
    Mount,
    /// The riders of a skeleton horse.
    Trap,
    EnderPearl,
    ShoulderEntity,
    Drowned,
    Sheared,
    Raid,
    Patrol,
    Beehive,
    PiglinZombified,
    Spell,
    Frozen,
    /// A tadpole grew up or frogspawn hatched.
    Metamorphosis,
    Duplication,
    Command,
    Enchantment,
    Bucket,
    PotionEffect,
    /// A dried ghast became wet.
    Rehydration,
    /// None of the others, also for what is no creature.
    Default,
}

impl CreatureSpawnReason {
    const ALL: [Self; 40] = [
        Self::Natural,
        Self::Jockey,
        Self::Spawner,
        Self::Egg,
        Self::SpawnerEgg,
        Self::Lightning,
        Self::BuildSnowman,
        Self::BuildIrongolem,
        Self::BuildCoppergolem,
        Self::BuildWither,
        Self::VillageDefense,
        Self::VillageInvasion,
        Self::Breeding,
        Self::SlimeSplit,
        Self::Reinforcements,
        Self::NetherPortal,
        Self::DispenseEgg,
        Self::Infection,
        Self::Cured,
        Self::SilverfishBlock,
        Self::Mount,
        Self::Trap,
        Self::EnderPearl,
        Self::ShoulderEntity,
        Self::Drowned,
        Self::Sheared,
        Self::Raid,
        Self::Patrol,
        Self::Beehive,
        Self::PiglinZombified,
        Self::Spell,
        Self::Frozen,
        Self::Metamorphosis,
        Self::Duplication,
        Self::Command,
        Self::Enchantment,
        Self::Bucket,
        Self::PotionEffect,
        Self::Rehydration,
        Self::Default,
    ];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.as_str() == name)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Jockey => "jockey",
            Self::Spawner => "spawner",
            Self::Egg => "egg",
            Self::SpawnerEgg => "spawner_egg",
            Self::Lightning => "lightning",
            Self::BuildSnowman => "build_snowman",
            Self::BuildIrongolem => "build_irongolem",
            Self::BuildCoppergolem => "build_coppergolem",
            Self::BuildWither => "build_wither",
            Self::VillageDefense => "village_defense",
            Self::VillageInvasion => "village_invasion",
            Self::Breeding => "breeding",
            Self::SlimeSplit => "slime_split",
            Self::Reinforcements => "reinforcements",
            Self::NetherPortal => "nether_portal",
            Self::DispenseEgg => "dispense_egg",
            Self::Infection => "infection",
            Self::Cured => "cured",
            Self::SilverfishBlock => "silverfish_block",
            Self::Mount => "mount",
            Self::Trap => "trap",
            Self::EnderPearl => "ender_pearl",
            Self::ShoulderEntity => "shoulder_entity",
            Self::Drowned => "drowned",
            Self::Sheared => "sheared",
            Self::Raid => "raid",
            Self::Patrol => "patrol",
            Self::Beehive => "beehive",
            Self::PiglinZombified => "piglin_zombified",
            Self::Spell => "spell",
            Self::Frozen => "frozen",
            Self::Metamorphosis => "metamorphosis",
            Self::Duplication => "duplication",
            Self::Command => "command",
            Self::Enchantment => "enchantment",
            Self::Bucket => "bucket",
            Self::PotionEffect => "potion_effect",
            Self::Rehydration => "rehydration",
            Self::Default => "default",
        }
    }
}

impl CreatureSpawnEvent {
    #[must_use]
    pub fn new(
        entity_id: i32,
        entity_type: String,
        position: Vector3<f64>,
        world: Arc<World>,
        spawn_reason: CreatureSpawnReason,
        player: Option<Arc<Player>>,
    ) -> Self {
        Self {
            entity_id,
            entity_type,
            position,
            world,
            spawn_reason: spawn_reason.as_str().to_string(),
            player,
            cancelled: false,
        }
    }
}
