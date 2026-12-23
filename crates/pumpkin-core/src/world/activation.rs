//! Entities far from every player rest: most of their tick is left out.

use std::sync::atomic::Ordering::Relaxed;

use pumpkin_config::performance::ActivationRangeConfig;
use pumpkin_data::Block;
use pumpkin_data::attributes::Attributes;
use pumpkin_data::entity::{EntityType, MobCategory};
use pumpkin_util::{Difficulty, GameMode, math::vector3::Vector3};

use crate::entity::mob::{Mob, sun_burn};
use crate::entity::player::Player;
use crate::entity::{Entity, EntityBase};
use crate::world::load::may_skip_entity_tick;

/// Ticks between two turns of a resting entity and how many ticks a turn takes. The first are
/// primes, so that what an entity does every so many ticks doesn't always fall between two turns.
const TURNS: (i32, i32) = (397, 20);
/// Villagers have more to do on their own. Between two turns they rest for less than 399 ticks: they
/// look for a golem every 200 ticks and remember it for 599.
const VILLAGER_TURNS: (i32, i32) = (491, 100);
/// Ticks between two looks of a resting entity at what is around it.
const LOOK_INTERVAL: i32 = 20;
/// How long the target of a mob stays awake after the last look at that mob.
const TARGET_TICKS: i32 = 2 * LOOK_INTERVAL;

/// Blocks that hurt or move whoever stands in or on them.
const EFFECT_BLOCKS: [&Block; 11] = [
    &Block::CACTUS,
    &Block::CAMPFIRE,
    &Block::END_PORTAL,
    &Block::FIRE,
    &Block::MAGMA_BLOCK,
    &Block::NETHER_PORTAL,
    &Block::POWDER_SNOW,
    &Block::SOUL_CAMPFIRE,
    &Block::SOUL_FIRE,
    &Block::SWEET_BERRY_BUSH,
    &Block::WITHER_ROSE,
];

/// What an entity does in this tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    Tick,
    /// Left out for another reason than the distance.
    Skip,
    Rest,
    /// It rested, and nobody is near enough to keep it.
    Despawn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Monster,
    Animal,
    Raider,
    Villager,
    Flying,
    Water,
    Misc,
}

impl Kind {
    /// `None` for entities that never rest.
    fn of(entity: &dyn EntityBase) -> Option<Self> {
        let entity_type = entity.get_entity().entity_type;
        if entity_type == &EntityType::ARMOR_STAND || entity_type == &EntityType::MANNEQUIN {
            return Some(Self::Misc);
        }
        let mob = entity.get_mob()?;
        // A vex lives for a short time and hangs in the air. A warden listens and digs itself in.
        if entity_type == &EntityType::VEX || entity_type == &EntityType::WARDEN {
            return None;
        }
        Some(if mob.as_raider().is_some() {
            Self::Raider
        } else if entity_type == &EntityType::VILLAGER
            || entity_type == &EntityType::WANDERING_TRADER
        {
            Self::Villager
        } else if [
            &EntityType::ALLAY,
            &EntityType::BAT,
            &EntityType::BEE,
            &EntityType::GHAST,
            &EntityType::HAPPY_GHAST,
            &EntityType::PARROT,
            &EntityType::PHANTOM,
        ]
        .contains(&entity_type)
        {
            Self::Flying
        } else if [
            &MobCategory::AXOLOTLS,
            &MobCategory::UNDERGROUND_WATER_CREATURE,
            &MobCategory::WATER_AMBIENT,
            &MobCategory::WATER_CREATURE,
        ]
        .contains(&entity_type.category)
        {
            Self::Water
        } else if entity_type.category == &MobCategory::MONSTER {
            Self::Monster
        } else {
            Self::Animal
        })
    }

    const fn range(self, config: &ActivationRangeConfig) -> u32 {
        match self {
            Self::Monster => config.monsters,
            Self::Animal => config.animals,
            Self::Raider => config.raiders,
            Self::Villager => config.villagers,
            Self::Flying => config.flying,
            Self::Water => config.water,
            Self::Misc => config.misc,
        }
    }
}

struct Viewer {
    pos: Vector3<f64>,
    is_spectator: bool,
}

/// Squares of the distances to the nearest player.
struct Distances {
    /// The height doesn't count: people wait far above or below their farms.
    horizontal: f64,
    /// In all directions, without spectators.
    of_survivor: f64,
}

/// Decides who rests in one tick of a region.
pub struct ActivationRange<'a> {
    config: &'a ActivationRangeConfig,
    /// The players of the region. Those of other regions are farther away than any range.
    viewers: Vec<Viewer>,
    is_peaceful: bool,
}

impl<'a> ActivationRange<'a> {
    pub fn new<'p>(
        config: &'a ActivationRangeConfig,
        players: impl Iterator<Item = &'p std::sync::Arc<Player>>,
        difficulty: Difficulty,
    ) -> Self {
        Self {
            config,
            viewers: players
                .map(|player| Viewer {
                    pos: player.get_entity().pos.load(),
                    is_spectator: player.gamemode.load() == GameMode::Spectator,
                })
                .collect(),
            is_peaceful: difficulty == Difficulty::Peaceful,
        }
    }

    /// Lets `entity` rest if it can, and says what is left to do.
    pub fn turn(&self, entity: &dyn EntityBase) -> Turn {
        let base = entity.get_entity();
        let age = base.tick_count.load(Relaxed);
        let phase = age.wrapping_add(base.entity_id);
        let looks = phase % LOOK_INTERVAL == 0;
        if looks
            && let Some(mob) = entity.get_mob()
            && let Some(target) = mob.get_mob_entity().stored_target()
        {
            target.get_entity().stay_awake(TARGET_TICKS);
        }

        let Some(kind) = Kind::of(entity) else {
            return Turn::Tick;
        };
        let range = kind.range(self.config);
        if range == 0 || base.is_awake() {
            return Turn::Tick;
        }
        let distances = self.distances(base);
        if distances.horizontal <= square(range_of_sight(entity, kind, range))
            || has_turn(kind, age, base.entity_id)
            || (self.is_peaceful && !base.entity_type.allowed_in_peaceful)
            || !may_skip_entity_tick(entity)
            || has_to_tick(entity, kind)
            || (looks && has_changed_around(entity, kind))
        {
            return Turn::Tick;
        }
        let Some(_claim) = base.claim_tick() else {
            // Another region ticks it right now.
            return Turn::Skip;
        };
        Self::rest(entity, looks, distances.of_survivor)
    }

    fn distances(&self, entity: &Entity) -> Distances {
        let pos = entity.pos.load();
        let mut nearest = Distances {
            horizontal: f64::MAX,
            of_survivor: f64::MAX,
        };
        for viewer in &self.viewers {
            let (x, z) = (viewer.pos.x - pos.x, viewer.pos.z - pos.z);
            let horizontal = x.mul_add(x, z * z);
            nearest.horizontal = nearest.horizontal.min(horizontal);
            if !viewer.is_spectator {
                let distance = horizontal + square(viewer.pos.y - pos.y);
                nearest.of_survivor = nearest.of_survivor.min(distance);
            }
        }
        nearest
    }

    /// What goes on while an entity rests. Must not fire events or touch other entities.
    fn rest(entity: &dyn EntityBase, looks: bool, nearest: f64) -> Turn {
        let base = entity.get_entity();
        base.tick_count.fetch_add(1, Relaxed);
        let Some(mob) = entity.get_mob() else {
            return Turn::Rest;
        };
        let mob_entity = mob.get_mob_entity();
        if mob_entity.breeding_cooldown.load(Relaxed) > 0 {
            mob_entity.breeding_cooldown.fetch_sub(1, Relaxed);
        }
        // Babies don't rest.
        if mob.as_ageable().is_some() && base.age.load(Relaxed) > 0 {
            base.age.fetch_sub(1, Relaxed);
        }
        if !mob_entity.is_no_ai() {
            let idle = &mob_entity.living_entity.no_action_time;
            idle.fetch_add(1, Relaxed);
            if looks && mob.ages_faster_in_light() {
                idle.fetch_add(2 * LOOK_INTERVAL, Relaxed);
            }
        }
        mob_entity.rest_brain();
        mob.mob_rest_tick();

        if nearest < f64::MAX && mob_entity.wants_to_despawn(mob, nearest) {
            Turn::Despawn
        } else {
            Turn::Rest
        }
    }
}

/// Whether it is the turn of a resting entity. The turns are spread over the ticks.
const fn has_turn(kind: Kind, age: i32, id: i32) -> bool {
    let (interval, length) = match kind {
        Kind::Villager => VILLAGER_TURNS,
        _ => TURNS,
    };
    // Entities that spawn together have neighbouring ids.
    age.wrapping_add(id.wrapping_mul(length))
        .rem_euclid(interval)
        < length
}

/// Whether something is going on that needs whole ticks.
fn has_to_tick(entity: &dyn EntityBase, kind: Kind) -> bool {
    let base = entity.get_entity();
    if base.is_removed()
        || base.fire_ticks.load(Relaxed) > 0
        || base.frozen_ticks.load(Relaxed) > 0
        || base.portal_cooldown.load(Relaxed) > 0
        || base.touching_lava.load(Relaxed)
        || base.is_leashed()
    {
        return true;
    }
    let velocity = base.velocity.load();
    let is_moving = velocity.x != 0.0 || velocity.z != 0.0 || velocity.y > 0.0;
    if is_moving && kind != Kind::Flying && kind != Kind::Water {
        // Nothing falls asleep in the middle of a walk because it stood still for one tick.
        base.stay_awake(LOOK_INTERVAL);
    }
    let is_falling = !base.on_ground.load(Relaxed) && !base.has_no_gravity();
    let is_away_from_its_place = match kind {
        Kind::Flying => false,
        Kind::Water => !base.touching_water.load(Relaxed),
        _ => is_moving || is_falling || base.touching_water.load(Relaxed),
    };
    if is_away_from_its_place {
        return true;
    }
    let has_effects = entity.get_living_entity().is_some_and(|living| {
        !living
            .active_effects
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    });
    has_effects || entity.get_mob().is_some_and(|mob| is_busy(entity, mob))
}

fn is_busy(entity: &dyn EntityBase, mob: &dyn Mob) -> bool {
    let is_baby = mob.as_ageable().is_some() && entity.get_entity().age.load(Relaxed) < 0;
    is_baby
        || mob.get_mob_entity().is_in_love()
        || mob
            .as_raider()
            .is_some_and(crate::entity::mob::raider::Raider::has_active_raid)
        || entity.is_panicking()
        || follows_owner(entity, mob)
        || !mob.can_rest()
}

/// Whether a pet has to keep up with its owner.
fn follows_owner(entity: &dyn EntityBase, mob: &dyn Mob) -> bool {
    mob.as_tamable().is_some_and(|pet| {
        pet.is_tame()
            && !pet.is_ordered_to_sit()
            && pet.get_owner().is_some_and(|owner| {
                let world = entity.get_entity().world.load();
                world.get_player_by_uuid(owner).is_some()
            })
    })
}

/// Whether the blocks around an entity or the sun have something in store for it. It stays awake
/// until the next look then.
fn has_changed_around(entity: &dyn EntityBase, kind: Kind) -> bool {
    let base = entity.get_entity();
    let world = base.world.load();
    let (_, fluid) = world.get_fluid_and_fluid_state(&base.block_pos.load());
    let is_pushed = if kind == Kind::Water {
        fluid.is_empty || !fluid.is_still
    } else {
        !fluid.is_empty
    };
    let feet = base.block_pos.load();
    let is_affected = || {
        [feet, base.get_eye_pos().to_block_pos(), feet.down()]
            .iter()
            .any(|pos| EFFECT_BLOCKS.contains(&world.get_block(pos)))
            || base.is_in_wall()
    };
    let has_lost_ground = || {
        let stands = kind != Kind::Water && kind != Kind::Flying && !base.has_no_gravity();
        let mut ground = base.bounding_box.load();
        ground.max.y = ground.min.y;
        ground.min.y -= 0.05;
        stands && world.no_block_collision(ground)
    };
    let has_changed = is_pushed
        || has_lost_ground()
        || is_affected()
        || entity.get_mob().is_some_and(sun_burn::can_burn);
    if has_changed {
        base.stay_awake(LOOK_INTERVAL);
    }
    has_changed
}

/// Monsters that see far notice a player from farther away.
fn range_of_sight(entity: &dyn EntityBase, kind: Kind, range: u32) -> f64 {
    let range = f64::from(range);
    let is_monster = entity.get_entity().entity_type.category == &MobCategory::MONSTER;
    match entity.get_living_entity() {
        Some(living) if is_monster && kind != Kind::Water => {
            range.max(living.get_attribute_value(&Attributes::FOLLOW_RANGE))
        }
        _ => range,
    }
}

const fn square(value: f64) -> f64 {
    value * value
}
