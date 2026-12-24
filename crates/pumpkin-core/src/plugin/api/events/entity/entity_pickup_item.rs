use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};

use crate::entity::EntityBase;

/// An event that occurs when an entity picks up an item stack.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityPickupItemEvent {
    /// The ID of the picking entity.
    pub entity_id: i32,

    /// The registry name of the item.
    pub item_name: String,

    /// The count of items picked up.
    pub count: u8,

    /// The item that lies there, if it is one and no arrow or experience orb.
    pub item: Option<Arc<dyn EntityBase>>,

    /// How many of the stack stay on the ground.
    pub remaining: u8,
}

impl EntityPickupItemEvent {
    #[must_use]
    pub const fn new(entity_id: i32, item_name: String, count: u8) -> Self {
        Self {
            entity_id,
            item_name,
            count,
            item: None,
            remaining: 0,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn with_item(mut self, item: Option<Arc<dyn EntityBase>>, remaining: u8) -> Self {
        self.item = item;
        self.remaining = remaining;
        self
    }
}
