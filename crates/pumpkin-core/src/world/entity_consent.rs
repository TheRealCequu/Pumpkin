//! Asks the plugins before entities and players act on entities, see [`plugin_consent`].
//!
//! [`plugin_consent`]: super::plugin_consent

use std::sync::{Arc, atomic::Ordering::Relaxed};

use pumpkin_data::{BlockDirection, damage::DamageType, item_stack::ItemStack};
use pumpkin_util::{
    Hand,
    math::{position::BlockPos, vector3::Vector3},
};

use super::World;
use crate::{
    entity::{Entity, EntityBase, event_entity, player::Player},
    plugin::api::events::{
        entity::{
            entity_combust::{CombustedBy, EntityCombustEvent},
            entity_combust_by_block::EntityCombustByBlockEvent,
            entity_combust_by_entity::EntityCombustByEntityEvent,
            entity_damage::{DamageDefense, EntityDamageEvent},
            entity_damage_by_block::EntityDamageByBlockEvent,
            entity_damage_by_entity::EntityDamageByEntityEvent,
            entity_place::EntityPlaceEvent,
            entity_shoot_bow::EntityShootBowEvent,
            entity_transform::EntityTransformEvent,
            explosion_prime::ExplosionPrimeEvent,
        },
        hanging::{HangingBreakByEntityEvent, HangingBreakCause, HangingBreakEvent},
    },
};

/// Damage that is about to be dealt.
pub struct Hit<'a> {
    pub amount: f32,
    pub damage_type: DamageType,
    pub position: Option<Vector3<f64>>,
    /// What hits, for example an arrow.
    pub source: Option<&'a dyn EntityBase>,
    /// Who is behind it, for example the shooter.
    pub cause: Option<&'a dyn EntityBase>,
}

impl Hit<'_> {
    /// The damage that the plugins let through to an entity without health, `None` if they are
    /// against it. `refused` hits only count if a plugin allows them.
    pub fn on(&self, target: &Entity, refused: bool) -> Option<f32> {
        self.ask(target, refused, || None).map(|(amount, _)| amount)
    }

    /// Whether the plugins let the hit through to something that zero damage does nothing to.
    pub fn counts_on(&self, target: &Entity, refused: bool) -> bool {
        self.on(target, refused)
            .is_some_and(|amount| amount > 0.0 || self.amount <= 0.0)
            && !target.is_removed()
    }

    /// The damage and what a plugin adds to it after `defense`.
    pub fn ask(
        &self,
        target: &Entity,
        refused: bool,
        defense: impl FnOnce() -> Option<DamageDefense>,
    ) -> Option<(f32, f32)> {
        let world = target.world.load_full();
        let mut amount = self.amount;
        let mut adjustment = 0.0;
        let event = world.plugin_event(|| {
            let mut event =
                EntityDamageEvent::new(world.clone(), target.entity_id, self.damage_type, amount)
                    .with_source(self.source, self.cause, self.position);
            event.defense = defense();
            event.cancelled = refused;
            event
        });
        if event.as_ref().map_or(refused, |event| event.cancelled) {
            target.last_damage_cancelled.store(true, Relaxed);
            return None;
        }
        if let Some(event) = event {
            amount = event.damage;
            adjustment = event.adjustment;
        }

        if let Some(damager) = self.source.or(self.cause) {
            let damager = damager.get_entity();
            let event = world.plugin_event(|| EntityDamageByEntityEvent {
                world: world.clone(),
                entity_id: target.entity_id,
                damager_id: damager.entity_id,
                shooter_uuid: self
                    .cause
                    .map(EntityBase::get_entity)
                    .filter(|cause| cause.entity_id != damager.entity_id)
                    .map(|cause| cause.entity_uuid),
                damage: amount,
                cause: format!("{:?}", self.damage_type),
                cancelled: false,
            });
            if let Some(event) = event {
                if event.cancelled {
                    target.last_damage_cancelled.store(true, Relaxed);
                    return None;
                }
                amount = event.damage;
            }
        } else if self.position.is_some()
            || matches!(
                self.damage_type,
                DamageType::CACTUS
                    | DamageType::SWEET_BERRY_BUSH
                    | DamageType::CAMPFIRE
                    | DamageType::HOT_FLOOR
                    | DamageType::STALAGMITE
            )
        {
            let event = world.plugin_event(|| EntityDamageByBlockEvent {
                world: world.clone(),
                entity_id: target.entity_id,
                damager_pos: self.position.map(BlockPos::floored_v),
                damage: amount,
                cause: format!("{:?}", self.damage_type),
                cancelled: false,
            });
            if let Some(event) = event {
                if event.cancelled {
                    target.last_damage_cancelled.store(true, Relaxed);
                    return None;
                }
                amount = event.damage;
            }
        }
        Some((amount, adjustment))
    }
}

/// What sets an entity on fire.
#[derive(Clone, Copy)]
pub enum Combuster<'a> {
    Unknown,
    Block(BlockPos),
    Entity(&'a Entity),
}

impl Entity {
    /// The seconds that the plugins let the entity burn, `None` if they are against it.
    pub(crate) fn may_burn(&self, mut seconds: f32, by: Combuster<'_>) -> Option<f32> {
        let world = self.world.load_full();
        let id = self.entity_id;
        if let Some(event) = world.plugin_event(|| {
            let mut event = EntityCombustEvent::new(id, seconds);
            event.by = match by {
                Combuster::Unknown => None,
                Combuster::Block(pos) => Some(CombustedBy::Block(pos)),
                Combuster::Entity(by) => Some(CombustedBy::Entity(by.entity_id)),
            };
            event
        }) {
            if event.cancelled {
                return None;
            }
            seconds = event.duration_secs;
        }
        let (cancelled, duration) = match by {
            Combuster::Unknown => return Some(seconds),
            Combuster::Block(pos) => world
                .plugin_event(|| EntityCombustByBlockEvent::new(id, pos, seconds))
                .map(|event| (event.cancelled, event.duration)),
            Combuster::Entity(by) => world
                .plugin_event(|| EntityCombustByEntityEvent::new(id, by.entity_id, seconds))
                .map(|event| (event.cancelled, event.duration)),
        }
        .unwrap_or((false, seconds));
        (!cancelled).then_some(duration)
    }

    /// The radius of the explosion that the entity is about to make and whether it makes fire,
    /// `None` if the plugins are against it.
    pub(crate) fn may_explode(&self, radius: f32, fire: bool) -> Option<(f32, bool)> {
        match self
            .world
            .load()
            .plugin_event(|| ExplosionPrimeEvent::new(self.entity_id, radius, fire))
        {
            Some(event) if event.cancelled => None,
            Some(event) => Some((event.radius, event.fire)),
            None => Some((radius, fire)),
        }
    }

    /// Whether the plugins let the entity turn `into` others, which aren't in the world yet.
    pub(crate) fn may_transform(&self, into: &[Arc<dyn EntityBase>], reason: &str) -> bool {
        let Some(first) = into.first() else {
            return true;
        };
        !self
            .world
            .load()
            .cancelled_by_plugin(|| EntityTransformEvent {
                entity_id: self.entity_id,
                new_entity_id: first.get_entity().entity_id,
                transform_reason: reason.to_string(),
                new_entities: into.to_vec(),
                cancelled: false,
            })
    }

    /// Whether the plugins let the shooter shoot `projectile`, which isn't in the world yet.
    pub(crate) fn may_shoot(
        &self,
        weapon: &ItemStack,
        ammunition: &ItemStack,
        projectile: &Arc<dyn EntityBase>,
        hand: Hand,
        force: f32,
    ) -> bool {
        !self
            .world
            .load()
            .cancelled_by_plugin(|| EntityShootBowEvent {
                entity_id: self.entity_id,
                weapon_name: format!("minecraft:{}", weapon.item.registry_key),
                force,
                weapon: weapon.clone(),
                ammunition: ammunition.clone(),
                projectile: Some(projectile.clone()),
                hand,
                cancelled: false,
            })
    }
}

impl World {
    /// Whether `player` may put `entity` into the world by a click on `block`.
    pub(crate) fn may_place_entity(
        &self,
        entity: Arc<dyn EntityBase>,
        player: &Player,
        block: BlockPos,
        face: BlockDirection,
        hand: Hand,
    ) -> bool {
        !self.cancelled_by_plugin(|| EntityPlaceEvent {
            entity_id: entity.get_entity().entity_id,
            block_pos: block,
            block_name: self.get_block(&block).name.to_string(),
            entity: Some(entity),
            player: self.get_player_by_uuid(player.gameprofile.id),
            block_face: face,
            hand,
            cancelled: false,
        })
    }

    /// Whether an item frame, painting, leash knot or cushion may break. `source` is what hit it, `attacker`
    /// who is behind that.
    pub(crate) fn may_break_hanging(
        &self,
        hanging: &dyn EntityBase,
        cause: HangingBreakCause,
        damage_type: Option<DamageType>,
        source: Option<&dyn EntityBase>,
        attacker: Option<&dyn EntityBase>,
    ) -> bool {
        let Some(entity) = self.get_entity_by_id(hanging.get_entity().entity_id) else {
            return true;
        };
        if self.cancelled_by_plugin(|| HangingBreakEvent {
            entity: entity.clone(),
            remover: event_entity(source),
            causing_entity: event_entity(attacker),
            cause,
            damage_type,
            cancelled: false,
        }) {
            return false;
        }
        let Some(remover) = event_entity(source) else {
            return true;
        };
        !self.cancelled_by_plugin(|| HangingBreakByEntityEvent {
            entity,
            remover,
            causing_entity: event_entity(attacker),
            cause,
            damage_type,
            cancelled: false,
        })
    }
}
