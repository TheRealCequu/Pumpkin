use crate::entity::EntityBase;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;
use std::sync::Arc;

/// An event that occurs when an entity shoots a bow or crossbow.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityShootBowEvent {
    /// The ID of the shooting entity.
    pub entity_id: i32,

    /// The registry name of the weapon item.
    pub weapon_name: String,

    /// The shot force/velocity factor.
    pub force: f32,
    /// The weapon, empty if unknown.
    pub weapon: ItemStack,
    /// What is shot, empty if unknown.
    pub ammunition: ItemStack,
    /// The projectile, which isn't in the world yet.
    pub projectile: Option<Arc<dyn EntityBase>>,
    /// The hand that holds the weapon.
    pub hand: Hand,
}

impl EntityShootBowEvent {
    #[must_use]
    pub fn new(entity_id: i32, weapon_name: String, force: f32) -> Self {
        Self {
            entity_id,
            weapon_name,
            force,
            weapon: ItemStack::EMPTY.clone(),
            ammunition: ItemStack::EMPTY.clone(),
            projectile: None,
            hand: Hand::Right,
            cancelled: false,
        }
    }
}
