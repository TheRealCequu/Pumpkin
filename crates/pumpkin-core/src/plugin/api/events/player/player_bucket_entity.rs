use pumpkin_data::item_stack::ItemStack;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;
use std::sync::Arc;

use super::PlayerEvent;
use crate::entity::player::Player;

/// An event that occurs when a player captures an entity with a bucket.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerBucketEntityEvent {
    /// The player using the bucket.
    pub player: Arc<Player>,

    /// The ID of the captured entity.
    pub entity_id: i32,

    /// The resulting bucket item name.
    pub bucket_item: String,

    /// The bucket in the hand.
    pub original_bucket: ItemStack,

    /// The bucket with the entity. A listener may change it.
    pub entity_bucket: ItemStack,

    /// The hand it is done with.
    pub hand: Hand,
}

impl PlayerEvent for PlayerBucketEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
