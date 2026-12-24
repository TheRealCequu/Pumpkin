use super::BlockAttached;
use crate::entity::{Entity, EntityBase, can_have_a_leash_attached_to, living::LivingEntity};
use crate::entity::{MoverType, player::Player};
use crate::world::World;
use crate::world::entities::entity_limits::{Exemption, ExemptionScope};
use pumpkin_data::damage::DamageType;
use pumpkin_data::entity::EntityType;
use pumpkin_data::game_event::GameEvent;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::sound::{Sound, SoundCategory};
use pumpkin_data::tag::Taggable;
use pumpkin_util::math::boundingbox::{BoundingBox, EntityDimensions};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use std::sync::atomic::AtomicI32;
use std::sync::{Arc, OnceLock};

pub struct LeashKnotEntity {
    pub(crate) last_damage: std::sync::OnceLock<super::LastDamage>,
    entity: Entity,
    ticks_since_last_check: AtomicI32,
}

impl LeashKnotEntity {
    pub const OFFSET_Y: f64 = 0.375;

    pub const fn new(entity: Entity) -> Self {
        Self {
            last_damage: std::sync::OnceLock::new(),
            entity,
            ticks_since_last_check: AtomicI32::new(0),
        }
    }

    pub fn get_or_create(world: &Arc<World>, pos: BlockPos) -> Arc<dyn EntityBase> {
        Self::get_knot(world, pos).unwrap_or_else(|| Self::create_knot(world, pos))
    }

    pub fn get_knot(world: &Arc<World>, pos: BlockPos) -> Option<Arc<dyn EntityBase>> {
        let center = Vector3::new(
            f64::from(pos.0.x) + 0.5,
            f64::from(pos.0.y) + Self::OFFSET_Y,
            f64::from(pos.0.z) + 0.5,
        );

        let search_dim = EntityDimensions {
            width: 2.0,
            height: 2.0,
            eye_height: 1.0,
        };

        let search_box = BoundingBox::new_from_pos(center.x, center.y, center.z, &search_dim);
        world
            .get_entities_at_box(&search_box)
            .into_iter()
            .find(|entity| {
                let entity = entity.get_entity();
                entity.entity_type == &EntityType::LEASH_KNOT && entity.block_pos.load() == pos
            })
    }

    pub fn create_knot(world: &Arc<World>, pos: BlockPos) -> Arc<dyn EntityBase> {
        let raw_pos = Vector3::new(
            f64::from(pos.0.x) + 0.5,
            f64::from(pos.0.y) + Self::OFFSET_Y,
            f64::from(pos.0.z) + 0.5,
        );

        let entity = Entity::new(world.clone(), raw_pos, &EntityType::LEASH_KNOT);
        let knot: Arc<dyn EntityBase> = Arc::new(Self::new(entity));
        // The mobs only hold it weakly, without it their leashes come loose.
        let _exempt = ExemptionScope::enter(Exemption::All);
        world.spawn_entity(knot.clone());
        knot
    }

    pub fn play_placement_sound(entity: &Entity) {
        entity.world.load().play_sound(
            Sound::ItemLeadTied,
            SoundCategory::Neutral,
            &entity.pos.load(),
        );
    }
}

impl BlockAttached for LeashKnotEntity {
    fn last_damage(&self) -> &OnceLock<super::LastDamage> {
        &self.last_damage
    }

    fn ticks_since_last_check(&self) -> &AtomicI32 {
        &self.ticks_since_last_check
    }

    fn survives(&self, world: &World) -> bool {
        world
            .get_block(&self.entity.block_pos.load())
            .has_tag(&pumpkin_data::tag::Block::MINECRAFT_FENCES)
    }

    fn drop_broken(&self, _caused_by: Option<&dyn EntityBase>) {
        self.entity.world.load().play_sound(
            Sound::ItemLeadUntied,
            SoundCategory::Neutral,
            &self.entity.pos.load(),
        );
    }
}

use crate::server::Server;

impl EntityBase for LeashKnotEntity {
    fn on_lightning_strike(
        &self,
        _caller: &dyn EntityBase,
        _lightning: &crate::entity::lightning::LightningBoltEntity,
    ) {
    }

    fn ignore_explosion(
        &self,
        explosion: &crate::world::Explosion<'_>,
        world: &crate::world::World,
    ) -> bool {
        super::attachment_ignores_explosion(explosion, world)
    }

    fn get_entity(&self) -> &Entity {
        &self.entity
    }

    fn get_living_entity(&self) -> Option<&LivingEntity> {
        None
    }

    fn notify_leashee_removed(&self) {
        if self.entity.leashable_leashed_to().is_empty() {
            self.entity.remove();
        }
    }

    fn tick(&self, _caller: &dyn EntityBase, _server: &Server) {
        self.check_survival();
    }

    fn move_by(&self, _caller: &dyn EntityBase, _mover: MoverType, motion: Vector3<f64>) {
        if motion != Vector3::default() {
            self.break_by_move();
        }
    }

    fn skip_attack_interaction(&self, player: &Player) -> bool {
        self.skip_attack(player, &self.entity.block_pos.load())
    }

    fn interact(&self, player: &Arc<Player>, item_stack: &mut ItemStack) -> bool {
        let world = player.world();

        let Some(knot) = Self::get_knot(&world, self.entity.block_pos.load()) else {
            return false;
        };

        let hand = player.hand_with(item_stack);
        let player_entity = player.get_entity();
        let mut attached_mob = false;
        for leashable in player_entity.leashable_leashed_to() {
            if can_have_a_leash_attached_to(leashable.as_ref(), knot.as_ref())
                && leashable.get_entity().leash_to_if_held_by(
                    player_entity.entity_id,
                    &knot,
                    player,
                    hand,
                )
            {
                attached_mob = true;
            }
        }

        let mut any_dropped = false;
        if !attached_mob && !player_entity.is_sneaking() {
            let player_holder = player.clone() as Arc<dyn EntityBase>;
            for mob in self.entity.leashable_leashed_to() {
                if can_have_a_leash_attached_to(mob.as_ref(), player.as_ref())
                    && mob.get_entity().leash_to_if_held_by(
                        self.entity.entity_id,
                        &player_holder,
                        player,
                        hand,
                    )
                {
                    any_dropped = true;
                }
            }
        }

        if !attached_mob && !any_dropped {
            return false;
        }

        world.emit_game_event(GameEvent::BlockAttach.name(), self.entity.pos.load());
        Self::play_placement_sound(&self.entity);
        true
    }

    fn damage_with_context(
        &self,
        _caller: &dyn EntityBase,
        _amount: f32,
        damage_type: DamageType,
        _position: Option<Vector3<f64>>,
        source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool {
        self.hurt_attached(damage_type, source, cause)
    }

    fn can_hit(&self) -> bool {
        self.entity.is_alive()
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}
