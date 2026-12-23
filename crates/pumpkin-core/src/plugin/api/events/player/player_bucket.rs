use std::sync::Arc;

use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::{Hand, math::position::BlockPos};

use crate::{entity::player::Player, world::World};

/// How a player uses a bucket.
#[derive(Clone, Copy, Debug)]
pub struct BucketClick {
    pub position: BlockPos,
    pub face: BlockDirection,
    pub hand: Hand,
}

/// An event that occurs when a player empties a bucket.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerBucketEmptyEvent {
    pub world: Arc<World>,

    /// The player emptying the bucket.
    pub player: Arc<Player>,

    /// The target block position where the bucket is emptied.
    pub block_pos: BlockPos,

    /// The bucket item used.
    pub bucket: String,

    /// The block that the player has clicked, its side, and the hand with the bucket.
    pub clicked: BucketClick,
}

impl PlayerBucketEmptyEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        player: Arc<Player>,
        block_pos: BlockPos,
        bucket: String,
        clicked: BucketClick,
    ) -> Self {
        Self {
            world,
            player,
            block_pos,
            bucket,
            clicked,
            cancelled: false,
        }
    }
}

/// An event that occurs when a player fills a bucket.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerBucketFillEvent {
    pub world: Arc<World>,

    /// The player filling the bucket.
    pub player: Arc<Player>,

    /// The target block position being targeted for filling.
    pub block_pos: BlockPos,

    /// The filled bucket that the player gets.
    pub bucket: String,

    /// The block that the player has clicked, its side, and the hand with the bucket.
    pub clicked: BucketClick,
}

impl PlayerBucketFillEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        player: Arc<Player>,
        block_pos: BlockPos,
        bucket: String,
        clicked: BucketClick,
    ) -> Self {
        Self {
            world,
            player,
            block_pos,
            bucket,
            clicked,
            cancelled: false,
        }
    }
}
