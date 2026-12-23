use crossbeam::atomic::AtomicCell;
use std::sync::atomic::{AtomicI32, Ordering};

use super::minecart::is_minecart;
use crate::entity::player::Player;
use crate::entity::{Entity, EntityBase};
use crate::plugin::api::events::vehicle::{
    vehicle_damage::VehicleDamageEvent, vehicle_destroy::VehicleDestroyEvent,
    vehicle_move::VehicleMoveEvent,
};
use crate::world::entity_consent::Hit;
use crate::world::game_event::GameEventContext;
use pumpkin_data::entity::EntityType;
use pumpkin_data::game_event::GameEvent;
use pumpkin_data::tag::{self, Taggable};
use pumpkin_data::tracked_data;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_util::math::vector3::Vector3;

/// More breaks the vehicle.
const MAX_DAMAGE: f32 = 40.0;

/// The position, and yaw and pitch.
pub type VehicleLocation = (Vector3<f64>, (f32, f32));

pub struct VehicleEntity {
    pub entity: Entity,
    pub hurt_time: AtomicI32,
    pub hurt_dir: AtomicI32,
    pub damage: AtomicCell<f32>,
}

impl VehicleEntity {
    pub const fn new(entity: Entity) -> Self {
        Self {
            entity,
            hurt_time: AtomicI32::new(0),
            hurt_dir: AtomicI32::new(1),
            damage: AtomicCell::new(0.0),
        }
    }

    /// Vanilla `AbstractMinecart`/`AbstractBoat.tick` start: wobble fades, plugins see the tick.
    pub fn tick(&self) {
        let hurt_time = self.get_hurt_time();
        if hurt_time > 0 {
            self.set_hurt_time(hurt_time - 1);
        }
        let damage = self.get_damage();
        if damage > 0.0 {
            self.set_damage(damage - 1.0);
        }

        let update_event =
            crate::plugin::api::events::vehicle::vehicle_update::VehicleUpdateEvent::new(
                self.entity.entity_id,
            );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            server.plugin_manager.fire_blocking(&server, update_event);
        }
    }

    /// Where the vehicle is and how it is turned.
    pub fn location(&self) -> VehicleLocation {
        let entity = &self.entity;
        (entity.pos.load(), (entity.yaw.load(), entity.pitch.load()))
    }

    /// Tells the plugins that the vehicle isn't at `from` any more, if that is so.
    pub fn tell_move(&self, from: VehicleLocation) {
        let to = self.location();
        if from != to {
            self.entity.world.load().plugin_event(|| {
                let mut event = VehicleMoveEvent::new(self.entity.entity_id, from.0, to.0);
                event.from_rotation = from.1;
                event.to_rotation = to.1;
                event
            });
        }
    }

    pub async fn collide_entity(&self, collided_entity_id: i32) {
        let base_event =
            crate::plugin::api::events::vehicle::vehicle_collision::VehicleCollisionEvent::new(
                self.entity.entity_id,
            );
        let collide_event = crate::plugin::api::events::vehicle::vehicle_entity_collision::VehicleEntityCollisionEvent::new(
            self.entity.entity_id,
            collided_entity_id,
        );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            server.plugin_manager.fire(&server, base_event).await;
            server.plugin_manager.fire(&server, collide_event).await;
        }
    }

    pub async fn collide_block(&self, block_pos: pumpkin_util::math::position::BlockPos) {
        let base_event =
            crate::plugin::api::events::vehicle::vehicle_collision::VehicleCollisionEvent::new(
                self.entity.entity_id,
            );
        let collide_event = crate::plugin::api::events::vehicle::vehicle_block_collision::VehicleBlockCollisionEvent::new(
            self.entity.entity_id,
            block_pos,
        );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            server.plugin_manager.fire(&server, base_event).await;
            server.plugin_manager.fire(&server, collide_event).await;
        }
    }

    pub fn set_damage(&self, damage: f32) {
        self.damage.store(damage);
        self.entity
            .set_synced_data(tracked_data::boat::ID_DAMAGE, damage);
    }

    pub fn get_damage(&self) -> f32 {
        self.damage.load()
    }

    pub fn set_hurt_time(&self, hurt_time: i32) {
        self.hurt_time.store(hurt_time, Ordering::Relaxed);
        self.entity
            .set_synced_data(tracked_data::boat::ID_HURT, VarInt(hurt_time));
    }

    pub fn get_hurt_time(&self) -> i32 {
        self.hurt_time.load(Ordering::Relaxed)
    }

    pub fn set_hurt_dir(&self, hurt_dir: i32) {
        self.hurt_dir.store(hurt_dir, Ordering::Relaxed);
        self.entity
            .set_synced_data(tracked_data::boat::ID_HURTDIR, VarInt(hurt_dir));
    }

    pub fn get_hurt_dir(&self) -> i32 {
        self.hurt_dir.load(Ordering::Relaxed)
    }

    /// Vanilla `hurtServer`/`activateMinecart` wobble: flips the side, restarts the shake.
    pub fn wobble(&self, damage: f32) {
        self.set_hurt_dir(-self.get_hurt_dir());
        self.set_hurt_time(10);
        self.set_damage(damage);
        self.entity.mark_hurt();
    }

    /// Vanilla `Entity.kill`: removes the vehicle and lets listeners know it died.
    pub fn kill(&self) {
        self.entity.remove();
        self.entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDie.name(),
            self.entity.pos.load(),
            &GameEventContext::new(Some(&self.entity), None),
        );
    }

    /// Fires `VehicleDamageEvent`. The damage, `None` when a plugin cancelled the hit.
    pub(crate) fn allowed_damage(&self, hit: &Hit<'_>) -> Option<f32> {
        let event = self
            .entity
            .world
            .load()
            .plugin_event(|| VehicleDamageEvent {
                vehicle_id: self.entity.entity_id,
                damage: hit.amount,
                attacker_id: attacker_id(hit),
                cause_id: hit.cause.map(|cause| cause.get_entity().entity_id),
                damage_type: Some(hit.damage_type),
                cancelled: false,
            });
        match event {
            Some(event) => (!event.cancelled && self.entity.is_alive()).then_some(event.damage),
            None => Some(hit.amount),
        }
    }

    /// Vanilla `VehicleEntity.hurtServer` after the invulnerability check and the damage event.
    // TODO: vanilla `ignoreExplosion` spares vehicles from mob explosions without
    // `mobGriefing`; vehicles don't override `ignore_explosion` yet.
    pub(crate) fn hurt(
        &self,
        amount: f32,
        hit: &Hit<'_>,
        should_source_destroy: bool,
    ) -> VehicleHurt {
        let damage = self.apply_damage_wobble(amount, hit.cause);
        let creative = creative_attacker(hit.cause);
        let destroyed = should_source_destroy || (!creative && damage > MAX_DAMAGE);
        if !destroyed && !creative {
            return VehicleHurt::Shaken;
        }
        if self
            .entity
            .world
            .load()
            .cancelled_by_plugin(|| VehicleDestroyEvent {
                vehicle_id: self.entity.entity_id,
                attacker_id: attacker_id(hit),
                cause_id: hit.cause.map(|cause| cause.get_entity().entity_id),
                damage_type: Some(hit.damage_type),
                cancelled: false,
            })
        {
            self.set_damage(MAX_DAMAGE);
            return VehicleHurt::Shaken;
        }
        if self.entity.is_removed() {
            VehicleHurt::Shaken
        } else if destroyed {
            VehicleHurt::Destroyed
        } else {
            VehicleHurt::Discarded
        }
    }

    /// Vanilla `VehicleEntity.hurtServer` wobble without destroying the vehicle.
    fn apply_damage_wobble(&self, amount: f32, cause: Option<&dyn EntityBase>) -> f32 {
        let new_strength = self.get_damage() + amount * 10.0;
        self.wobble(new_strength);
        self.entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDamage.name(),
            self.entity.pos.load(),
            &GameEventContext::new(cause, None),
        );
        new_strength
    }
}

/// Whether it is a boat or minecart.
#[must_use]
pub fn is_vehicle(entity_type: &EntityType) -> bool {
    entity_type.has_tag(&tag::EntityType::MINECRAFT_BOAT) || is_minecart(entity_type)
}

/// What a hit does to a vehicle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleHurt {
    Shaken,
    /// It breaks and drops its item.
    Destroyed,
    /// A creative player takes it away.
    Discarded,
}

fn attacker_id(hit: &Hit<'_>) -> Option<i32> {
    hit.source
        .or(hit.cause)
        .map(|attacker| attacker.get_entity().entity_id)
}

/// Vanilla `source.getEntity() instanceof Player player && player.getAbilities().instabuild`.
pub fn creative_attacker(cause: Option<&dyn EntityBase>) -> bool {
    cause
        .and_then(EntityBase::get_player)
        .is_some_and(Player::is_creative)
}
