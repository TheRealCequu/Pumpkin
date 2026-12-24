use std::sync::Arc;

use pumpkin_data::{
    damage::DamageType, data_component_impl::BlocksAttacksImpl, item_stack::ItemStack,
};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::vector3::Vector3;

use crate::{
    entity::{EntityBase, event_entity},
    world::World,
};

/// An event that occurs when an entity takes damage.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityDamageEvent {
    pub world: Arc<World>,

    /// The ID of the entity taking damage.
    pub entity_id: i32,

    /// The amount of damage taken.
    pub damage: f32,

    /// The damage type.
    pub damage_type: DamageType,

    /// The entity that hit, for example an arrow.
    pub direct_entity: Option<Arc<dyn EntityBase>>,

    /// The entity behind the hit, for example the shooter of the arrow.
    pub causing_entity: Option<Arc<dyn EntityBase>>,

    /// Where the damage comes from, if the source has a place of its own.
    pub position: Option<Vector3<f64>>,

    /// What the entity takes off the damage. `None` for entities without armor and effects.
    pub defense: Option<DamageDefense>,

    /// Added to what the hit costs in the end, after `defense` and absorption.
    pub adjustment: f32,
}

impl EntityDamageEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        entity_id: i32,
        damage_type: DamageType,
        damage_amount: f32,
    ) -> Self {
        Self {
            world,
            entity_id,
            damage: damage_amount,
            damage_type,
            direct_entity: None,
            causing_entity: None,
            position: None,
            defense: None,
            adjustment: 0.0,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn with_source(
        mut self,
        direct: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
        position: Option<Vector3<f64>>,
    ) -> Self {
        self.direct_entity = event_entity(direct);
        self.causing_entity = event_entity(cause);
        self.position = position;
        self
    }
}

/// Everything that makes a hit cost less health, or more. What does not work against the type of
/// the damage is left out.
#[derive(Clone)]
pub struct DamageDefense {
    /// The last hit, if the entity still recovers from it. Only what is above it lands.
    pub last_damage: f32,
    /// Freezing hurts some entities more.
    pub freezing_factor: f32,
    pub helmet_factor: f32,
    /// A raised shield, and the angle of the hit to where the entity looks.
    pub blocking: Option<(BlocksAttacksImpl, f64)>,
    pub armor: f32,
    pub armor_toughness: f32,
    /// The weapon, whose enchantments may get through armor.
    pub weapon: Option<ItemStack>,
    pub resistance_level: i32,
    /// The points of the protection enchantments.
    pub protection: f32,
    pub absorption: f32,
}

impl Default for DamageDefense {
    fn default() -> Self {
        Self {
            last_damage: 0.0,
            freezing_factor: 1.0,
            helmet_factor: 1.0,
            blocking: None,
            armor: 0.0,
            armor_toughness: 0.0,
            weapon: None,
            resistance_level: 0,
            protection: 0.0,
            absorption: 0.0,
        }
    }
}

impl DamageDefense {
    /// How much of `damage` a raised shield stops.
    #[must_use]
    pub fn blocked(&self, damage_type: &DamageType, damage: f32) -> f32 {
        self.blocking.as_ref().map_or(0.0, |(blocking, angle)| {
            blocking.resolve_blocked_damage(damage_type, damage, *angle)
        })
    }
}
