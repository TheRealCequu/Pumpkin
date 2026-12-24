use std::sync::Arc;

use pumpkin_data::BlockStateId;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::world::World;

/// The type of portal created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalType {
    Nether,
    End,
    Custom,
}

/// Why a portal is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalCreateReason {
    /// Somebody or something lights a frame.
    Fire,
    /// The other side of a portal that an entity goes through.
    NetherPair,
    EndPlatform,
}

/// An event that occurs when a nether or end portal frame/block is created.
#[cancellable]
#[derive(Event, Clone)]
pub struct PortalCreateEvent {
    /// The block position of the portal creation.
    pub block_pos: BlockPos,

    /// The type of portal created.
    pub portal_type: PortalType,
    pub reason: PortalCreateReason,
    /// `None` only in an event that a plugin has made.
    pub world: Option<Arc<World>>,
    /// The entity that lights the portal or goes through it.
    pub entity_id: Option<i32>,
    /// The blocks of the portal, which are not in the world yet.
    pub blocks: Vec<(BlockPos, BlockStateId)>,
}

impl PortalCreateEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        portal_type: PortalType,
        reason: PortalCreateReason,
        entity_id: Option<i32>,
        blocks: Vec<(BlockPos, BlockStateId)>,
    ) -> Self {
        Self {
            block_pos,
            portal_type,
            reason,
            world: Some(world),
            entity_id,
            blocks,
            cancelled: false,
        }
    }
}
