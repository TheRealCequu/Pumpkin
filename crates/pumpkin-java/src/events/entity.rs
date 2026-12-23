//! Events of entities. `EntityEvents.java` is the other half.

use std::sync::Arc;

use pumpkin_core::{
    entity::EntityBase,
    plugin::entity::{
        entity_damage::{DamageDefense, EntityDamageEvent},
        entity_death::{EntityDeathEvent, PlayerDeathEvent},
    },
    world::World,
};
use pumpkin_data::{Block, damage::DamageType};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use tracing::warn;

use super::{JavaEvent, listen};
use crate::{
    calls::{
        entity::{state, vector},
        itemstack,
    },
    proto::patchbukkit::{
        common,
        events::{self, DamageReduction, DamageSource, Event, event::Data},
    },
};

pub fn connect(class: &str) -> bool {
    match class {
        "org.bukkit.event.entity.EntityDamageEvent"
        | "org.bukkit.event.entity.EntityDamageByEntityEvent"
        | "org.bukkit.event.entity.EntityDamageByBlockEvent" => listen::<EntityDamageEvent>(),
        "org.bukkit.event.entity.EntityDeathEvent" => {
            listen::<EntityDeathEvent>();
            // Bukkit's event for players is one of these too.
            listen::<PlayerDeathEvent>();
        }
        _ => return false,
    }
    true
}

/// An entity by its id, in the world of the event or in any.
fn find(world: Option<&World>, id: i32) -> Option<Arc<dyn EntityBase>> {
    if let Some(world) = world {
        return world.get_entity_by_id(id);
    }
    let worlds = crate::server().ok()?.worlds.load();
    worlds.iter().find_map(|world| world.get_entity_by_id(id))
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

fn source(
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
