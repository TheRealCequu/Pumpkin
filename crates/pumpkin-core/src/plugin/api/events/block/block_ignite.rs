use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;
use std::sync::Arc;

use crate::{entity::EntityBase, world::World};

/// What sets a block on fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgniteCause {
    Lava,
    /// By hand, by a dispenser or by a projectile that has no cause of its own.
    FlintAndSteel,
    /// From a fire next to it.
    Spread,
    Lightning,
    Fireball,
    EndCrystal,
    Explosion,
    Arrow,
}

/// An event that occurs when a fire starts, or when a campfire or a candle is lit.
#[cancellable]
#[derive(Event, Clone)]
pub struct BlockIgniteEvent {
    /// The world of the block.
    pub world: Arc<World>,

    /// The position of the fire or of the lit block.
    pub block_pos: BlockPos,

    /// What ignites the block.
    pub cause: IgniteCause,

    /// The block that ignites this block, if one does.
    pub igniting_block: Option<BlockPos>,

    /// The entity that ignites the block, if one does. For a projectile it is the shooter.
    pub igniting_entity: Option<Arc<dyn EntityBase>>,
}

impl BlockIgniteEvent {
    /// A block that is set on fire by another one.
    #[must_use]
    pub const fn by_block(
        world: Arc<World>,
        block_pos: BlockPos,
        cause: IgniteCause,
        igniting_block: BlockPos,
    ) -> Self {
        Self {
            world,
            block_pos,
            cause,
            igniting_block: Some(igniting_block),
            igniting_entity: None,
            cancelled: false,
        }
    }

    /// A block that is set on fire by an entity, or by an explosion that may have none.
    #[must_use]
    pub const fn by_entity(
        world: Arc<World>,
        block_pos: BlockPos,
        cause: IgniteCause,
        igniting_entity: Option<Arc<dyn EntityBase>>,
    ) -> Self {
        Self {
            world,
            block_pos,
            cause,
            igniting_block: None,
            igniting_entity,
            cancelled: false,
        }
    }
}
