use crate::entity::{EntityBase, player::Player};
use pumpkin_data::{damage::DamageType, item_stack::ItemStack};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::text::TextComponent;
use std::sync::Arc;
use uuid::Uuid;

/// An event that occurs when an entity dies.
///
/// A cancelled one leaves the entity alive with `revive_health`. Players die anyway, and what they
/// drop is not here.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityDeathEvent {
    /// The ID of the entity that died.
    pub entity_id: i32,

    /// The amount of experience dropped by the entity.
    pub dropped_exp: i32,

    /// The items dropped by the entity.
    pub drops: Vec<ItemStack>,

    pub damage_type: Option<DamageType>,

    /// The entity that hit, for example an arrow.
    pub direct_entity: Option<Arc<dyn EntityBase>>,

    /// The entity behind the hit, for example the shooter of the arrow.
    pub causing_entity: Option<Arc<dyn EntityBase>>,

    /// The health the entity gets if the event is cancelled.
    pub revive_health: f32,
}

impl EntityDeathEvent {
    #[must_use]
    pub const fn new(entity_id: i32, dropped_exp: i32) -> Self {
        Self {
            entity_id,
            dropped_exp,
            drops: Vec::new(),
            damage_type: None,
            direct_entity: None,
            causing_entity: None,
            revive_health: 0.0,
            cancelled: false,
        }
    }
}

/// An event that occurs when a player dies, before anything is dropped.
///
/// If it is cancelled, the player lives on with `revive_health`.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerDeathEvent {
    /// The player that died.
    pub player: Arc<Player>,

    /// The death message to be broadcasted.
    pub death_message: TextComponent,

    /// The amount of experience dropped by the player.
    pub dropped_exp: i32,

    /// Whether the player keeps their inventory upon death.
    pub keep_inventory: bool,

    /// What falls to the ground, whether the inventory is kept or not.
    pub drops: Vec<ItemStack>,

    /// What the player keeps of an inventory that is not kept.
    pub kept_items: Vec<ItemStack>,

    /// Whether the player still has their experience after the respawn.
    pub keep_level: bool,

    /// The level and the points in it after the respawn, unless they are kept.
    pub new_level: i32,
    pub new_exp: i32,

    /// Whether anybody reads the message.
    pub show_message: bool,

    /// Whether the death can be heard.
    pub play_sound: bool,

    /// What the player died of, and who did it.
    pub damage_type: DamageType,
    pub direct_entity: Option<Uuid>,
    pub causing_entity: Option<Uuid>,

    pub revive_health: f32,
}
