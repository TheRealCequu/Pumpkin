use crate::block::blocks::bubble_column;
use crate::entity::mob::spawn::{EntitySpawnReason, finalize_spawn};
use crate::entity::projectile::owner::ProjectileOwner;
use crate::plugin::api::events::entity::creature_spawn::CreatureSpawnReason;
use crate::plugin::api::events::player::player_teleport::TeleportCause;
use pumpkin_util::math::position::BlockPos;

use crate::entity::projectile::ProjectileHit;
use crate::world::{World, region::RemoteEffect};
use crate::{
    entity::{
        Entity, EntityBase, EntityType, Teleported, mob::endermite::EndermiteEntity,
        player_changing_world, projectile::ThrownItemEntity,
    },
    server::Server,
};
use pumpkin_data::damage::DamageType;
use pumpkin_data::entity::{EntityPose, EntityStatus};
use pumpkin_data::particle::Particle;
use pumpkin_data::sound::{Sound, SoundCategory};
use pumpkin_protocol::bedrock::server::actor_event::ActorEventID;
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const GRAVITY: f64 = 0.03;
const DAMAGE: f32 = 5.0;
const PARTICLE_COUNT: i32 = 32;
const ENDERMITE_SPAWN_CHANCE: f32 = 0.05;

pub struct EnderPearlEntity {
    pub thrown: ThrownItemEntity,
}

impl EnderPearlEntity {
    pub fn new(entity: Entity) -> Self {
        entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));

        let thrown = ThrownItemEntity {
            entity,
            owner: ProjectileOwner::none(),
            gravity: GRAVITY,
        };

        Self { thrown }
    }

    pub fn new_shot(entity: Entity, shooter: &Entity) -> Self {
        let thrown = ThrownItemEntity::new(entity, shooter, GRAVITY);
        thrown.entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));
        Self { thrown }
    }
}

impl EntityBase for EnderPearlEntity {
    /// Pearls take the regular entity push, not the projectile one.
    fn on_above_bubble_column(&self, drag_down: bool, pos: &BlockPos) {
        let entity = self.get_entity();
        bubble_column::push_entity(entity, drag_down, true);
        bubble_column::send_bubble_column_particles(&entity.world.load(), pos);
    }

    fn on_inside_bubble_column(&self, drag_down: bool) {
        bubble_column::push_entity(self.get_entity(), drag_down, false);
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        self.thrown.process_tick(caller, server);
    }

    fn get_entity(&self) -> &Entity {
        self.thrown.get_entity()
    }

    fn get_living_entity(&self) -> Option<&crate::entity::living::LivingEntity> {
        None
    }
    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }

    fn on_hit(&self, hit: ProjectileHit) {
        let entity = self.get_entity();
        let world = entity.world.load();

        let attacker = self.get_owner_entity();

        // Spawn portal particles at hit position
        let hit_pos = hit.hit_pos();
        for _ in 0..PARTICLE_COUNT {
            let offset = Vector3::new(
                rand::random::<f32>() as f64 - 0.5,
                rand::random::<f32>() as f64 * 2.0,
                rand::random::<f32>() as f64 - 0.5,
            );
            let speed = Vector3::new(
                rand::random::<f64>() - 0.5,
                0.0,
                rand::random::<f64>() - 0.5,
            );

            world.spawn_particle(
                hit_pos.add(&offset),
                Vector3::new(speed.x as f32, speed.y as f32, speed.z as f32),
                1.0,
                1,
                Particle::Portal,
            );
        }

        // Like vanilla, a zero hit from the pearl, credited to its thrower if any.
        if let ProjectileHit::Entity {
            entity: hit_entity,
            hit_pos,
            ..
        } = &hit
        {
            hit_entity.damage_with_context(
                &**hit_entity,
                0.0,
                DamageType::THROWN,
                Some(*hit_pos),
                Some(self),
                attacker.as_deref(),
            );
        }

        if let Some(owner) = attacker {
            let landing = PearlLanding {
                position: entity.last_pos.load(),
                on_portal_cooldown: entity.portal_cooldown.load(Ordering::Relaxed) > 0,
                world: world.clone(),
            };
            landing.reach(&owner);
        }

        world.send_entity_status(entity, EntityStatus::Death, ActorEventID::Death);
    }
}

/// Where a pearl hit something.
pub(crate) struct PearlLanding {
    world: Arc<World>,
    position: Vector3<f64>,
    on_portal_cooldown: bool,
}

impl PearlLanding {
    /// Teleports the owner now, or leaves it to the region that ticks the owner.
    fn reach(self, owner: &Arc<dyn EntityBase>) {
        let entity = owner.get_entity();
        let owner_world = entity.world.load_full();
        if !self.world.regions.is_threaded() && !owner_world.regions.is_threaded() {
            self.teleport(owner);
            return;
        }
        // The claim keeps the owner's packets and ticks out until he is moved and hurt.
        let claim = entity.claim_tick().filter(|_| {
            Arc::ptr_eq(&owner_world, &self.world) && owner_world.is_ours(entity.chunk_pos.load())
        });
        if claim.is_some() {
            self.teleport(owner);
        } else {
            owner_world.queue_remote_effect(entity, RemoteEffect::PearlLanding(self));
        }
    }

    pub(crate) fn teleport(self, owner: &Arc<dyn EntityBase>) {
        let owner_entity = owner.get_entity();
        if !owner_entity.is_alive()
            || owner.get_living_entity().is_some_and(|living| {
                living.health.load() <= 0.0 || owner_entity.pose.load() == EntityPose::Sleeping
            })
        {
            return;
        }
        if owner.get_player().is_none() {
            self.teleport_mob(owner);
            return;
        }
        let start = owner_entity.pos.load();
        let rotation = (owner_entity.yaw.load(), owner_entity.pitch.load());
        // A player moves to another world in a task, so the effects wait for it.
        if let Some(player) = player_changing_world(owner.as_ref(), &self.world) {
            let teleport = player.teleport_world_with_cause(
                self.world.clone(),
                self.position,
                None,
                None,
                TeleportCause::EnderPearl,
            );
            player.clone().spawn_task(async move {
                if teleport.await {
                    self.after_player_teleport(player.as_ref(), start, rotation, false);
                }
            });
        // Vanilla `Relative.ROTATION` with no turn: the player keeps looking where it looks.
        } else if owner
            .teleport_with_cause(
                self.position,
                None,
                None,
                self.world.clone(),
                TeleportCause::EnderPearl,
            )
            .is_some()
        {
            self.after_player_teleport(owner.as_ref(), start, rotation, true);
        }
    }

    fn after_player_teleport(
        &self,
        owner: &dyn EntityBase,
        start: Vector3<f64>,
        (yaw, pitch): (f32, f32),
        in_tick: bool,
    ) {
        let world = &self.world;
        let should_spawn_endermite = rand::random::<f32>() < ENDERMITE_SPAWN_CHANCE;
        if world.should_spawn_monsters() && should_spawn_endermite {
            let entity = Entity::new(world.clone(), start, &EntityType::ENDERMITE);
            entity.set_rotation(yaw, pitch);
            let endermite = EndermiteEntity::new(entity);
            finalize_spawn(
                &(endermite.clone() as std::sync::Arc<dyn EntityBase>),
                world,
                EntitySpawnReason::Triggered,
                None,
            );
            world.spawn_entity_for(endermite, CreatureSpawnReason::EnderPearl);
        }
        // Vanilla: a pearl still on portal cooldown passes it on to the thrower.
        if self.on_portal_cooldown {
            let entity = owner.get_entity();
            entity
                .portal_cooldown
                .store(entity.default_portal_cooldown(), Ordering::Relaxed);
        }
        after_owner_teleport(owner);
        hurt_owner(owner, in_tick);
        self.play_sound();
    }

    fn play_sound(&self) {
        self.world.play_sound(
            Sound::EntityPlayerTeleport,
            SoundCategory::Players,
            &self.position,
        );
    }

    /// Vanilla teleports it with its own rotation and no velocity. A non-player changing world is
    /// replaced by a copy there, which gets the effects.
    fn teleport_mob(&self, owner: &Arc<dyn EntityBase>) {
        let entity = owner.get_entity();
        let Some(position) = entity.fire_teleport_event(self.position) else {
            return;
        };
        entity.velocity.store(Vector3::default());
        match entity.teleport_and_return(
            position,
            Some(entity.yaw.load()),
            Some(entity.pitch.load()),
            &self.world,
            TeleportCause::EnderPearl,
        ) {
            Some(Teleported::WithinWorld) => after_owner_teleport(owner.as_ref()),
            Some(Teleported::ToWorld(owner_after)) => after_owner_teleport(owner_after.as_ref()),
            None => {}
        }
        self.play_sound();
    }
}

/// Vanilla `ThrownEnderpearl.onHit`, applied only when `teleport` returned the owner.
/// The owner was teleported on its own, not as a passenger, so it leaves its vehicle
/// (vanilla `stopRiding` / `removeVehicle`).
fn after_owner_teleport(owner: &dyn EntityBase) {
    let entity = owner.get_entity();
    if let Some(vehicle) = entity.get_vehicle() {
        vehicle
            .get_entity()
            .remove_passenger_before_teleport(entity.entity_id);
    }
    owner.get_entity().fall_distance.store(0.0);
    if let Some(living) = owner.get_living_entity() {
        living.reset_current_impulse_context();
    }
}

/// A death drops the inventory where the owner arrived, so with region threading only the
/// region there may hurt him. `in_tick` is false on a thread that runs no tick.
fn hurt_owner(owner: &dyn EntityBase, in_tick: bool) {
    let entity = owner.get_entity();
    let world = entity.world.load();
    let is_here = || in_tick && world.is_ours(entity.chunk_pos.load());
    if !world.regions.is_threaded() || is_here() {
        owner.damage(owner, DAMAGE, DamageType::ENDER_PEARL);
    } else {
        let damage = RemoteEffect::Damage {
            amount: DAMAGE,
            damage_type: DamageType::ENDER_PEARL,
            source: None,
        };
        world.queue_remote_effect(entity, damage);
    }
}
