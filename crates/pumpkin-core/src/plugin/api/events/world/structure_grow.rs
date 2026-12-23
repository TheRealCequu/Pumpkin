use std::sync::Arc;

use pumpkin_data::BlockStateId;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::math::position::BlockPos;

use crate::{entity::player::Player, world::World};

/// The type of structure growing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeType {
    Oak,
    Spruce,
    Birch,
    Jungle,
    Acacia,
    DarkOak,
    Mangrove,
    Cherry,
    Poplar,
    Azalea,
    BrownMushroom,
    RedMushroom,
    Custom,
}

/// An event that occurs when a structure (like a tree or mushroom) grows.
#[cancellable]
#[derive(Event, Clone)]
pub struct StructureGrowEvent {
    /// The origin block position where growth started.
    pub block_pos: BlockPos,

    /// The type of structure growing.
    pub species: TreeType,
    /// The name of the feature that grows, more exact than the species: a tall or bent oak.
    pub feature: Option<&'static str>,

    /// Whether bone meal was used.
    pub bone_meal: bool,
    /// `None` only in an event that a plugin has made.
    pub world: Option<Arc<World>>,
    /// The player with the bone meal.
    pub player: Option<Arc<Player>>,
    /// What grows, not in the world yet. A plugin can take blocks from the list.
    pub blocks: Vec<(BlockPos, BlockStateId)>,
}

impl StructureGrowEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        block_pos: BlockPos,
        species: TreeType,
        feature: Option<&'static str>,
        bone_meal: bool,
        player: Option<Arc<Player>>,
        blocks: Vec<(BlockPos, BlockStateId)>,
    ) -> Self {
        Self {
            block_pos,
            species,
            feature,
            bone_meal,
            world: Some(world),
            player,
            blocks,
            cancelled: false,
        }
    }
}
