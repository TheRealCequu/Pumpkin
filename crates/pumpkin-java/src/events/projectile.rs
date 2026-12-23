//! Events of shots, pushes and entities that turn into others. `ProjectileEvents.java` is the other
//! half.

use pumpkin_core::plugin::entity::{
    entity_knockback::{EntityKnockbackEvent, KnockbackCause},
    entity_knockback_by_entity::EntityKnockbackByEntityEvent,
    entity_shoot_bow::EntityShootBowEvent,
    entity_transform::EntityTransformEvent,
    entity_zap::EntityZapEvent,
    pig_zap::PigZapEvent,
    projectile_hit::ProjectileHitEvent,
};
use pumpkin_util::{Hand, math::vector3::Vector3};

use super::{
    JavaEvent,
    block::{at, vec3},
    entity::{find, known},
    interaction::new_entity,
    listen,
};
use crate::{
    calls::{entity::state, itemstack},
    host::access::finish_spawning,
    proto::patchbukkit::{
        common::Vec3,
        events::{self, Event, event::Data},
    },
};

pub fn connect(class: &str) -> bool {
    match class {
        "org.bukkit.event.entity.ProjectileHitEvent" => listen::<ProjectileHitEvent>(),
        "org.bukkit.event.entity.EntityShootBowEvent" => listen::<EntityShootBowEvent>(),
        "org.bukkit.event.entity.EntityTransformEvent" => listen::<EntityTransformEvent>(),
        "com.destroystokyo.paper.event.entity.EntityZapEvent"
        | "org.bukkit.event.entity.PigZapEvent" => {
            listen::<EntityZapEvent>();
            listen::<PigZapEvent>();
        }
        "org.bukkit.event.entity.EntityKnockbackEvent"
        | "org.bukkit.event.entity.EntityKnockbackByEntityEvent" => {
            listen::<EntityKnockbackEvent>();
        }
        "io.papermc.paper.event.entity.EntityKnockbackEvent"
        | "io.papermc.paper.event.entity.EntityPushedByEntityAttackEvent"
        | "com.destroystokyo.paper.event.entity.EntityKnockbackByEntityEvent" => {
            listen::<EntityKnockbackByEntityEvent>();
        }
        _ => return false,
    }
    true
}

impl JavaEvent for ProjectileHitEvent {
    fn to_java(&self) -> Option<Event> {
        let projectile = find(None, self.entity_id)?;
        let world = projectile.get_entity().world.load();
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::ProjectileHit(events::ProjectileHitEvent {
                projectile: Some(state(projectile.as_ref())),
                hit_entity: self.hit_entity.as_deref().map(state),
                hit_block: self.hit_block.map(|(block, _)| at(&world, block)),
                face: self.hit_block.map_or(0, |(_, face)| face.to_index().into()),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for EntityShootBowEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityShootBow(events::EntityShootBowEvent {
                shooter: Some(known(self.entity_id)?),
                weapon: Some(itemstack::to_java(&self.weapon)),
                ammunition: Some(itemstack::to_java(&self.ammunition)),
                projectile: Some(new_entity(self.projectile.as_ref()?)),
                off_hand: self.hand == Hand::Left,
                force: self.force,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(projectile) = &self.projectile {
            finish_spawning(projectile.as_ref());
        }
    }
}

impl JavaEvent for EntityTransformEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityTransform(events::EntityTransformEvent {
                entity: Some(known(self.entity_id)?),
                into: self.new_entities.iter().map(new_entity).collect(),
                reason: self.transform_reason.clone(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        for entity in &self.new_entities {
            finish_spawning(entity.as_ref());
        }
    }
}

impl JavaEvent for EntityZapEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityZap(events::EntityZapEvent {
                entity: Some(known(self.entity_id)?),
                lightning: Some(known(self.lightning_id)?),
                into: Some(new_entity(&self.new_entity)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        finish_spawning(self.new_entity.as_ref());
    }
}

impl JavaEvent for PigZapEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PigZap(events::PigZapEvent {
                pig: Some(known(self.entity_id)?),
                lightning: Some(known(self.lightning_id)?),
                into: Some(new_entity(self.pig_zombie.as_ref()?)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(entity) = &self.pig_zombie {
            finish_spawning(entity.as_ref());
        }
    }
}

const fn cause_name(cause: KnockbackCause) -> &'static str {
    match cause {
        KnockbackCause::Damage => "DAMAGE",
        KnockbackCause::EntityAttack => "ENTITY_ATTACK",
        KnockbackCause::Explosion => "EXPLOSION",
        KnockbackCause::Push => "PUSH",
        KnockbackCause::Unknown => "UNKNOWN",
    }
}

const fn vector(vector: &Vec3) -> Vector3<f64> {
    Vector3::new(vector.x, vector.y, vector.z)
}

/// The older event only is about who is alive, and not about a mere push.
impl JavaEvent for EntityKnockbackEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = find(None, self.entity_id)?;
        if self.cause == KnockbackCause::Push || entity.get_living_entity().is_none() {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityKnockback(events::EntityKnockbackEvent {
                entity: Some(state(entity.as_ref())),
                by: self.hit_by_id.and_then(known),
                cause: cause_name(self.cause).to_owned(),
                force: self.force,
                knockback: Some(vec3(self.knockback)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityKnockback(data) = data
            && let Some(knockback) = &data.knockback
        {
            self.knockback = vector(knockback);
        }
    }
}

impl JavaEvent for EntityKnockbackByEntityEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityKnockbackByEntity(
                events::EntityKnockbackByEntityEvent {
                    entity: Some(known(self.entity_id)?),
                    by: Some(known(self.hit_by_id)?),
                    cause: cause_name(self.cause).to_owned(),
                    force: self.force,
                    knockback: Some(vec3(Vector3::new(self.x, self.y, self.z))),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityKnockbackByEntity(data) = data
            && let Some(knockback) = data.knockback
        {
            self.x = knockback.x;
            self.y = knockback.y;
            self.z = knockback.z;
        }
    }
}
