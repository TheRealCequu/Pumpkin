//! Events of entities. `EntityEvents.java` is the other half.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering::Relaxed},
};

use pumpkin_core::{
    entity::{EntityBase, vehicle::minecart::is_minecart},
    plugin::{
        entity::{
            area_effect_cloud_apply::AreaEffectCloudApplyEvent,
            creeper_power::CreeperPowerEvent,
            entity_combust::{CombustedBy, EntityCombustEvent},
            entity_damage::{DamageDefense, EntityDamageEvent},
            entity_death::{EntityDeathEvent, PlayerDeathEvent},
            entity_dismount::EntityDismountEvent,
            entity_mount::EntityMountEvent,
            entity_potion_effect::{EffectCause, EntityEffectRemoveEvent, EntityPotionEffectEvent},
            entity_regain_health::{EntityRegainHealthEvent, HealReason},
            entity_spawn::EntitySpawnEvent,
            entity_tame::EntityTameEvent,
            entity_target::{EntityTargetEvent, TargetReason},
            entity_unleash::EntityUnleashEvent,
            item_despawn::ItemDespawnEvent,
            item_merge::ItemMergeEvent,
            lingering_potion_splash::LingeringPotionSplashEvent,
            potion_splash::{PotionSplashEvent, SplashHit},
            slime_split::SlimeSplitEvent,
            spawner_spawn::SpawnerSpawnEvent,
        },
        player::player_leash_entity::PlayerLeashEntityEvent,
        vehicle::{
            vehicle_damage::VehicleDamageEvent, vehicle_destroy::VehicleDestroyEvent,
            vehicle_enter::VehicleEnterEvent, vehicle_exit::VehicleExitEvent,
        },
    },
    world::World,
};
use pumpkin_data::{
    Block, BlockDirection,
    damage::DamageType,
    entity::EntityType,
    tag::{self, Taggable},
};
use pumpkin_util::Hand;
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use tracing::warn;

use super::{Connection, JavaEvent, listen};
use crate::{
    calls::{
        entity::{potion_effect, spawns_for_java, state, vector},
        itemstack,
    },
    host::access::{find_spawning_by_id, finish_spawning, start_spawning},
    proto::patchbukkit::{
        common,
        entity::EntityState,
        events::{self, DamageReduction, DamageSource, Event, event::Data},
    },
};

pub const EVENTS: &[Connection] = &[
    (
        "org.bukkit.event.entity.EntityDamageEvent",
        listen::<EntityDamageEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityDamageByEntityEvent",
        listen::<EntityDamageEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityDamageByBlockEvent",
        listen::<EntityDamageEvent>,
    ),
    ("org.bukkit.event.entity.EntityDeathEvent", || {
        listen::<EntityDeathEvent>();
        // Its listeners ask for `getLastDamageCause`.
        listen::<EntityDamageEvent>();
        listen::<PlayerDeathEvent>();
    }),
    (
        "org.bukkit.event.entity.EntityRegainHealthEvent",
        listen::<EntityRegainHealthEvent>,
    ),
    ("org.bukkit.event.entity.EntityPotionEffectEvent", || {
        listen::<EntityPotionEffectEvent>();
        listen::<EntityEffectRemoveEvent>();
    }),
    (
        "org.bukkit.event.entity.EntityTargetEvent",
        listen::<EntityTargetEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityTargetLivingEntityEvent",
        listen::<EntityTargetEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityCombustEvent",
        listen::<EntityCombustEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityCombustByEntityEvent",
        listen::<EntityCombustEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityCombustByBlockEvent",
        listen::<EntityCombustEvent>,
    ),
    (
        "org.bukkit.event.entity.CreeperPowerEvent",
        listen::<CreeperPowerEvent>,
    ),
    (
        "org.bukkit.event.entity.PotionSplashEvent",
        listen::<PotionSplashEvent>,
    ),
    (
        "org.bukkit.event.entity.LingeringPotionSplashEvent",
        listen::<LingeringPotionSplashEvent>,
    ),
    (
        "org.bukkit.event.entity.AreaEffectCloudApplyEvent",
        listen::<AreaEffectCloudApplyEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityUnleashEvent",
        listen::<EntityUnleashEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerUnleashEntityEvent",
        listen::<EntityUnleashEvent>,
    ),
    (
        "org.bukkit.event.entity.PlayerLeashEntityEvent",
        listen::<PlayerLeashEntityEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityMountEvent",
        listen::<EntityMountEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityTameEvent",
        listen::<EntityTameEvent>,
    ),
    (
        "org.bukkit.event.entity.ItemDespawnEvent",
        listen::<ItemDespawnEvent>,
    ),
    (
        "org.bukkit.event.entity.ItemMergeEvent",
        listen::<ItemMergeEvent>,
    ),
    (
        "org.bukkit.event.entity.SlimeSplitEvent",
        listen::<SlimeSplitEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityDismountEvent",
        listen::<EntityDismountEvent>,
    ),
    (
        "org.bukkit.event.vehicle.VehicleDamageEvent",
        listen::<VehicleDamageEvent>,
    ),
    (
        "org.bukkit.event.vehicle.VehicleDestroyEvent",
        listen::<VehicleDestroyEvent>,
    ),
    (
        "org.bukkit.event.vehicle.VehicleEnterEvent",
        listen::<VehicleEnterEvent>,
    ),
    (
        "org.bukkit.event.vehicle.VehicleExitEvent",
        listen::<VehicleExitEvent>,
    ),
    (
        "org.bukkit.event.entity.SpawnerSpawnEvent",
        listen::<SpawnerSpawnEvent>,
    ),
    ("org.bukkit.event.entity.CreatureSpawnEvent", || {
        listen_to_spawns(Kind::Creature as u8);
    }),
    ("org.bukkit.event.entity.ItemSpawnEvent", || {
        listen_to_spawns(Kind::Item as u8);
    }),
    ("org.bukkit.event.entity.ProjectileLaunchEvent", || {
        listen_to_spawns(Kind::Other as u8);
    }),
    ("org.bukkit.event.vehicle.VehicleCreateEvent", || {
        listen_to_spawns(Kind::Vehicle as u8);
    }),
    // All but the vehicles are one of these too.
    ("org.bukkit.event.entity.EntitySpawnEvent", || {
        listen_to_spawns(Kind::Creature as u8 | Kind::Item as u8 | Kind::Other as u8);
        listen::<SpawnerSpawnEvent>();
    }),
];

/// What Bukkit has a spawn event of its own for.
#[derive(Clone, Copy)]
enum Kind {
    Creature = 1,
    Item = 2,
    Vehicle = 4,
    /// Projectiles too. Java tells them apart.
    Other = 8,
}

/// The spawn events that plugins listen to. Most spawns are items, and going to the Java thread for
/// one that nobody wants would cost a lot.
static WANTED: AtomicU8 = AtomicU8::new(0);

impl Kind {
    fn of(entity: &dyn EntityBase) -> Self {
        let kind = entity.get_entity().entity_type;
        if entity.get_living_entity().is_some() {
            Self::Creature
        } else if kind == &EntityType::ITEM {
            Self::Item
        } else if is_minecart(kind) || kind.has_tag(&tag::EntityType::MINECRAFT_BOAT) {
            Self::Vehicle
        } else {
            Self::Other
        }
    }

    fn is_wanted(self) -> bool {
        WANTED.load(Relaxed) & self as u8 != 0
    }
}

fn listen_to_spawns(kinds: u8) {
    WANTED.fetch_or(kinds, Relaxed);
    listen::<EntitySpawnEvent>();
}

/// An entity by its id, in the world of the event or in any.
pub(super) fn find(world: Option<&World>, id: i32) -> Option<Arc<dyn EntityBase>> {
    if let Some(world) = world {
        return world.get_entity_by_id(id);
    }
    let worlds = crate::server().ok()?.worlds.load();
    worlds
        .iter()
        .find_map(|world| world.get_entity_by_id(id))
        .or_else(|| find_spawning_by_id(id))
}

/// How far a block that hurts by touch may be away.
const TOUCH: f64 = 0.0625;

/// The block at the entity that does this kind of damage.
fn harmful_block(entity: &dyn EntityBase, damage_type: &DamageType) -> Option<BlockPos> {
    let blocks: &[&Block] = match *damage_type {
        DamageType::CACTUS => &[&Block::CACTUS],
        DamageType::SWEET_BERRY_BUSH => &[&Block::SWEET_BERRY_BUSH],
        DamageType::HOT_FLOOR => &[&Block::MAGMA_BLOCK],
        DamageType::CAMPFIRE => &[&Block::CAMPFIRE, &Block::SOUL_CAMPFIRE],
        DamageType::STALAGMITE => &[&Block::POINTED_DRIPSTONE],
        DamageType::LAVA => &[&Block::LAVA],
        DamageType::IN_FIRE => &[&Block::FIRE, &Block::SOUL_FIRE],
        _ => return None,
    };
    let base = entity.get_entity();
    let world = base.world.load();
    let bounds = base.bounding_box.load();
    let reach = Vector3::new(TOUCH, TOUCH, TOUCH);
    let from = BlockPos::floored_v(bounds.min.sub(&reach));
    let to = BlockPos::floored_v(bounds.max.add(&reach));
    BlockPos::iterate(from, to).find(|position| {
        let block = world.get_block(position);
        blocks.iter().any(|harmful| harmful.id == block.id)
    })
}

pub(super) fn source(
    entity: &dyn EntityBase,
    damage_type: &DamageType,
    direct: Option<&Arc<dyn EntityBase>>,
    causing: Option<&Arc<dyn EntityBase>>,
    position: Option<Vector3<f64>>,
) -> DamageSource {
    let block = if direct.is_none() {
        harmful_block(entity, damage_type)
    } else {
        None
    };
    DamageSource {
        r#type: format!("minecraft:{}", damage_type.name()),
        direct_entity: direct.map(|entity| state(entity.as_ref())),
        causing_entity: causing.map(|entity| state(entity.as_ref())),
        position: position.map(vector),
        block: block.map(|block| common::Location {
            world: Some(common::World {
                uuid: Some(entity.get_entity().world.load().uuid.into()),
            }),
            position: Some(vector(block.0.to_f64())),
            yaw: 0.0,
            pitch: 0.0,
        }),
    }
}

fn defense(defense: &DamageDefense, damage_type: &DamageType) -> events::DamageDefense {
    let blocking = defense
        .blocking
        .iter()
        .flat_map(|(blocking, angle)| {
            blocking
                .damage_reductions
                .iter()
                .filter(|reduction| reduction.applies(damage_type, *angle))
        })
        .map(|reduction| DamageReduction {
            base: reduction.base,
            factor: reduction.factor,
        })
        .collect();
    events::DamageDefense {
        last_damage: defense.last_damage,
        freezing_factor: defense.freezing_factor,
        helmet_factor: defense.helmet_factor,
        blocking,
        armor: defense.armor,
        armor_toughness: defense.armor_toughness,
        weapon: defense.weapon.as_ref().map(itemstack::to_java),
        resistance_level: defense.resistance_level,
        protection: defense.protection,
        absorption: defense.absorption,
    }
}

impl JavaEvent for EntityDamageEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = find(Some(&self.world), self.entity_id)?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityDamage(events::EntityDamageEvent {
                entity: Some(state(entity.as_ref())),
                damage: self.damage,
                source: Some(source(
                    entity.as_ref(),
                    &self.damage_type,
                    self.direct_entity.as_ref(),
                    self.causing_entity.as_ref(),
                    self.position,
                )),
                defense: self
                    .defense
                    .as_ref()
                    .map(|taken| defense(taken, &self.damage_type)),
                adjustment: self.adjustment,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityDamage(data) = data {
            self.damage = data.damage;
            self.adjustment = data.adjustment;
        }
    }
}

impl JavaEvent for EntityDeathEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = find(None, self.entity_id)?;
        // Bukkit has an event of its own for players.
        if entity.get_player().is_some() {
            return None;
        }
        let damage_type = self.damage_type?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityDeath(events::EntityDeathEvent {
                entity: Some(state(entity.as_ref())),
                source: Some(source(
                    entity.as_ref(),
                    &damage_type,
                    self.direct_entity.as_ref(),
                    self.causing_entity.as_ref(),
                    None,
                )),
                drops: self.drops.iter().map(itemstack::to_java).collect(),
                dropped_exp: self.dropped_exp,
                revive_health: self.revive_health,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityDeath(data) = data {
            self.dropped_exp = data.dropped_exp;
            self.revive_health = data.revive_health;
            self.drops = data
                .drops
                .iter()
                .filter_map(|item| {
                    itemstack::from_java(item)
                        .inspect_err(|error| warn!("A drop is lost: {error}"))
                        .ok()
                })
                .collect();
        }
    }
}

impl JavaEvent for EntitySpawnEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = self.entity.as_ref()?;
        let base = entity.get_entity();
        // Lightning has an event of the world.
        if entity.get_player().is_some()
            || base.entity_type == &EntityType::LIGHTNING_BOLT
            || spawns_for_java(base.entity_uuid)
        {
            return None;
        }
        if !Kind::of(entity.as_ref()).is_wanted() {
            return None;
        }
        start_spawning(Arc::clone(entity));
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntitySpawn(events::EntitySpawnEvent {
                entity: Some(state(entity.as_ref())),
                reason: self.reason.as_str().to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(entity) = &self.entity {
            finish_spawning(entity.as_ref());
        }
    }
}

pub(super) fn known(id: i32) -> Option<EntityState> {
    find(None, id).map(|entity| state(entity.as_ref()))
}

const fn position(block: BlockPos) -> events::BlockPosition {
    events::BlockPosition {
        x: block.0.x,
        y: block.0.y,
        z: block.0.z,
    }
}

const fn heal_reason(reason: HealReason) -> &'static str {
    match reason {
        HealReason::Regen => "REGEN",
        HealReason::Satiated | HealReason::FastSatiated => "SATIATED",
        HealReason::Eating => "EATING",
        HealReason::EnderCrystal => "ENDER_CRYSTAL",
        HealReason::Magic => "MAGIC",
        HealReason::MagicRegen => "MAGIC_REGEN",
        HealReason::WitherSpawn => "WITHER_SPAWN",
        HealReason::Wither => "WITHER",
        HealReason::Unknown => "CUSTOM",
    }
}

impl JavaEvent for EntityRegainHealthEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityRegainHealth(events::EntityRegainHealthEvent {
                entity: Some(known(self.entity_id)?),
                amount: self.amount,
                reason: heal_reason(self.reason).to_owned(),
                fast: self.reason == HealReason::FastSatiated,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityRegainHealth(data) = data {
            self.amount = data.amount;
        }
    }
}

const fn effect_cause(cause: EffectCause) -> &'static str {
    match cause {
        EffectCause::AreaEffectCloud => "AREA_EFFECT_CLOUD",
        EffectCause::Arrow => "ARROW",
        EffectCause::Attack => "ATTACK",
        EffectCause::Axolotl => "AXOLOTL",
        EffectCause::Beacon => "BEACON",
        EffectCause::Command => "COMMAND",
        EffectCause::Conduit => "CONDUIT",
        EffectCause::Conversion => "CONVERSION",
        EffectCause::Death => "DEATH",
        EffectCause::Dolphin => "DOLPHIN",
        EffectCause::Expiration => "EXPIRATION",
        EffectCause::Food => "FOOD",
        EffectCause::Illusion => "ILLUSION",
        EffectCause::Milk => "MILK",
        EffectCause::Nautilus => "NAUTILUS",
        EffectCause::PatrolCaptain => "PATROL_CAPTAIN",
        EffectCause::Plugin => "PLUGIN",
        EffectCause::PotionDrink => "POTION_DRINK",
        EffectCause::PotionSplash => "POTION_SPLASH",
        EffectCause::SpiderSpawn => "SPIDER_SPAWN",
        EffectCause::Totem => "TOTEM",
        EffectCause::TurtleHelmet => "TURTLE_HELMET",
        EffectCause::VillagerTrade => "VILLAGER_TRADE",
        EffectCause::Warden => "WARDEN",
        EffectCause::WitherRose => "WITHER_ROSE",
        EffectCause::Unknown => "UNKNOWN",
    }
}

impl JavaEvent for EntityPotionEffectEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityPotionEffect(events::EntityPotionEffectEvent {
                entity: Some(known(self.entity_id)?),
                old_effect: self.old_effect.as_ref().map(potion_effect),
                new_effect: Some(potion_effect(self.effect.as_ref()?)),
                source: self.source_id.and_then(known),
                cause: effect_cause(self.cause).to_owned(),
                cleared: false,
                r#override: self.overrides,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityPotionEffect(data) = data {
            self.overrides = data.r#override;
        }
    }
}

impl JavaEvent for EntityEffectRemoveEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityPotionEffect(events::EntityPotionEffectEvent {
                entity: Some(known(self.entity_id)?),
                old_effect: Some(potion_effect(&self.effect)),
                new_effect: None,
                source: None,
                cause: effect_cause(self.cause).to_owned(),
                cleared: self.all,
                r#override: true,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

const fn target_reason(reason: TargetReason) -> &'static str {
    match reason {
        TargetReason::TargetAttackedEntity | TargetReason::Angry => "TARGET_ATTACKED_ENTITY",
        TargetReason::ForgotTarget | TargetReason::Fleeing => "FORGOT_TARGET",
        TargetReason::ClosestPlayer => "CLOSEST_PLAYER",
        TargetReason::ClosestEntity => "CLOSEST_ENTITY",
        TargetReason::RandomTarget => "RANDOM_TARGET",
        TargetReason::TargetAttackedNearbyEntity => "TARGET_ATTACKED_NEARBY_ENTITY",
        TargetReason::TargetAttackedOwner => "TARGET_ATTACKED_OWNER",
        TargetReason::OwnerAttackedTarget => "OWNER_ATTACKED_TARGET",
        TargetReason::PigZombieTarget => "PIG_ZOMBIE_TARGET",
        TargetReason::DefendVillage => "DEFEND_VILLAGE",
        TargetReason::Collision => "COLLISION",
        TargetReason::Reinforcement => "REINFORCEMENT_TARGET",
        TargetReason::TargetDied => "TARGET_DIED",
        TargetReason::TargetInvalid => "TARGET_INVALID",
        TargetReason::Unknown => "UNKNOWN",
    }
}

impl JavaEvent for EntityTargetEvent {
    fn to_java(&self) -> Option<Event> {
        let target = match self.target_id {
            Some(target) => Some(known(target)?),
            None => None,
        };
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityTarget(events::EntityTargetEvent {
                entity: Some(known(self.entity_id)?),
                target,
                reason: target_reason(self.reason).to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityTarget(data) = data {
            self.target_id = data.target.map(|target| target.id);
        }
    }
}

impl JavaEvent for EntityCombustEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityCombust(events::EntityCombustEvent {
                entity: Some(known(self.entity_id)?),
                duration: self.duration_secs,
                by_entity: match self.by {
                    Some(CombustedBy::Entity(id)) => known(id),
                    _ => None,
                },
                by_block: match self.by {
                    Some(CombustedBy::Block(pos)) => Some(position(pos)),
                    _ => None,
                },
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityCombust(data) = data {
            self.duration_secs = data.duration;
        }
    }
}

impl JavaEvent for CreeperPowerEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::CreeperPower(events::CreeperPowerEvent {
                entity: Some(known(self.entity_id)?),
                lightning: self.lightning_id.and_then(known),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

const fn face(direction: BlockDirection) -> &'static str {
    match direction {
        BlockDirection::Down => "DOWN",
        BlockDirection::Up => "UP",
        BlockDirection::North => "NORTH",
        BlockDirection::South => "SOUTH",
        BlockDirection::West => "WEST",
        BlockDirection::East => "EAST",
    }
}

fn splash_hit(hit: &SplashHit) -> events::SplashHit {
    match hit {
        SplashHit::Block(block, direction) => events::SplashHit {
            entity: None,
            block: Some(position(*block)),
            face: face(*direction).to_owned(),
        },
        SplashHit::Entity(entity) => events::SplashHit {
            entity: Some(state(entity.as_ref())),
            block: None,
            face: String::new(),
        },
    }
}

impl JavaEvent for PotionSplashEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PotionSplash(events::PotionSplashEvent {
                potion: Some(known(self.entity_id)?),
                hit: self.hit.as_ref().map(splash_hit),
                affected: self
                    .affected_entities
                    .iter()
                    .zip(&self.intensities)
                    .filter_map(|(id, intensity)| {
                        Some(events::Splashed {
                            entity: Some(known(*id)?),
                            intensity: *intensity,
                        })
                    })
                    .collect(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PotionSplash(data) = data {
            (self.affected_entities, self.intensities) = data
                .affected
                .iter()
                .filter_map(|splashed| Some((splashed.entity.as_ref()?.id, splashed.intensity)))
                .unzip();
        }
    }
}

impl JavaEvent for LingeringPotionSplashEvent {
    fn to_java(&self) -> Option<Event> {
        let cloud = self.cloud.as_ref()?;
        let potion = known(self.entity_id)?;
        // Plugins change the cloud before a world has it.
        start_spawning(Arc::clone(cloud));
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::LingeringPotionSplash(
                events::LingeringPotionSplashEvent {
                    potion: Some(potion),
                    hit: self.hit.as_ref().map(splash_hit),
                    cloud: Some(state(cloud.as_ref())),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(entity) = &self.cloud {
            finish_spawning(entity.as_ref());
        }
    }
}

impl JavaEvent for AreaEffectCloudApplyEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::AreaEffectCloudApply(
                events::AreaEffectCloudApplyEvent {
                    entity: Some(known(self.entity_id)?),
                    affected: self
                        .affected_entities
                        .iter()
                        .copied()
                        .filter_map(known)
                        .collect(),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::AreaEffectCloudApply(data) = data {
            self.affected_entities = data.affected.iter().map(|entity| entity.id).collect();
        }
    }
}

impl JavaEvent for SpawnerSpawnEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = self.entity.as_ref()?;
        start_spawning(Arc::clone(entity));
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::SpawnerSpawn(events::SpawnerSpawnEvent {
                entity: Some(state(entity.as_ref())),
                spawner: Some(position(self.spawner_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(entity) = &self.entity {
            finish_spawning(entity.as_ref());
        }
    }
}

impl JavaEvent for EntityUnleashEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityUnleash(events::EntityUnleashEvent {
                entity: Some(known(self.entity_id)?),
                reason: self.reason.as_str().to_owned(),
                player: self
                    .player
                    .as_ref()
                    .map(|player| player.gameprofile.id.into()),
                drop_leash: self.drop_leash,
                off_hand: self.hand == Hand::Left,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityUnleash(data) = data {
            self.drop_leash = data.drop_leash;
        }
    }
}

impl JavaEvent for PlayerLeashEntityEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerLeashEntity(events::PlayerLeashEntityEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                entity: Some(known(self.entity_id)?),
                holder: Some(known(self.holder_id)?),
                off_hand: self.hand == Hand::Left,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for EntityMountEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityMount(events::EntityMountEvent {
                entity: Some(known(self.entity_id)?),
                mount: Some(known(self.mount_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for EntityTameEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityTame(events::EntityTameEvent {
                entity: Some(known(self.entity_id)?),
                owner_uuid: Some(self.owner.gameprofile.id.into()),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for ItemDespawnEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::ItemDespawn(events::ItemDespawnEvent {
                item: Some(known(self.entity_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for ItemMergeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::ItemMerge(events::ItemMergeEvent {
                item: Some(known(self.target_id)?),
                target: Some(known(self.entity_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for SlimeSplitEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::SlimeSplit(events::SlimeSplitEvent {
                entity: Some(known(self.entity_id)?),
                count: self.count,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::SlimeSplit(data) = data {
            self.count = data.count;
        }
    }
}

impl JavaEvent for EntityDismountEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityDismount(events::EntityDismountEvent {
                entity: Some(known(self.entity_id)?),
                dismounted: Some(known(self.dismounted_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for VehicleEnterEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::VehicleEnter(events::VehicleEnterEvent {
                vehicle: Some(known(self.vehicle_id)?),
                entered: Some(known(self.entered_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for VehicleExitEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::VehicleExit(events::VehicleExitEvent {
                vehicle: Some(known(self.vehicle_id)?),
                exited: Some(known(self.exited_id)?),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for VehicleDamageEvent {
    fn to_java(&self) -> Option<Event> {
        let vehicle = find(None, self.vehicle_id)?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::VehicleDamage(events::VehicleDamageEvent {
                vehicle: Some(state(vehicle.as_ref())),
                damage: self.damage.into(),
                source: Some(source(
                    vehicle.as_ref(),
                    self.damage_type.as_ref()?,
                    self.attacker_id.and_then(|id| find(None, id)).as_ref(),
                    self.cause_id.and_then(|id| find(None, id)).as_ref(),
                    None,
                )),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::VehicleDamage(data) = data {
            self.damage = data.damage as f32;
        }
    }
}

impl JavaEvent for VehicleDestroyEvent {
    fn to_java(&self) -> Option<Event> {
        let vehicle = find(None, self.vehicle_id)?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::VehicleDestroy(events::VehicleDestroyEvent {
                vehicle: Some(state(vehicle.as_ref())),
                source: Some(source(
                    vehicle.as_ref(),
                    self.damage_type.as_ref()?,
                    self.attacker_id.and_then(|id| find(None, id)).as_ref(),
                    self.cause_id.and_then(|id| find(None, id)).as_ref(),
                    None,
                )),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _: Data) {
        self.cancelled = cancelled;
    }
}
