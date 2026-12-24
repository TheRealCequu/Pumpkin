use std::sync::Arc;

use crate::entity::player::Player;
use pumpkin_data::{Block, BlockDirection};
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};

use super::PlayerEvent;

/// Event that is triggered when a player interacts with a block or air.
///
/// This event includes information about the player, the action performed,
/// the item in the player's hand, the block interacted with, and the position clicked (if any).
/// It can be cancelled to prevent the default interaction behavior.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerInteractEvent {
    /// The player who performed the interaction.
    pub player: Arc<Player>,

    /// The type of action the player performed.
    pub action: InteractAction,

    /// The position of the block that was clicked, if any.
    pub clicked_pos: Option<BlockPos>,

    /// The block face that was clicked, if any.
    pub clicked_face: Option<BlockDirection>,

    /// The hand used to perform the interaction.
    pub hand: Hand,

    /// The block that was interacted with.
    pub block: &'static Block,

    /// Where on the block the click was, from its lower corner.
    pub cursor: Option<Vector3<f32>>,

    /// Whether the block may react. A cancelled event denies both, whatever stands here.
    pub use_block: UseDecision,

    /// Whether the item may be used.
    pub use_item: UseDecision,
}

/// What a listener decided about one half of an interaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum UseDecision {
    #[default]
    Default,
    Allow,
    Deny,
}

impl PlayerInteractEvent {
    /// Creates a new instance of `PlayerInteractEvent`.
    pub fn new(
        player: &Arc<Player>,
        action: InteractAction,
        block: &'static Block,
        clicked_pos: Option<BlockPos>,
        clicked_face: Option<BlockDirection>,
        hand: Hand,
    ) -> Self {
        Self {
            player: Arc::clone(player),
            action,
            block,
            clicked_pos,
            clicked_face,
            hand,
            cursor: None,
            use_block: UseDecision::Default,
            use_item: UseDecision::Default,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn denies_block(&self) -> bool {
        self.cancelled || self.use_block == UseDecision::Deny
    }

    #[must_use]
    pub fn denies_item(&self) -> bool {
        self.cancelled || self.use_item == UseDecision::Deny
    }
}

/// Enum representing possible player interaction actions.
#[derive(Clone, PartialEq, Eq)]
pub enum InteractAction {
    /// Left-clicking a block
    LeftClickBlock,

    /// Left-clicking the air
    LeftClickAir,

    /// Right-clicking the air
    RightClickAir,

    /// Right-clicking a block
    RightClickBlock,

    /// Stepping on a block or touching it, e.g. a pressure plate. There is no face, and the hand
    /// means nothing.
    Physical,
}

impl InteractAction {
    /// Gets whether this action is a result of a left click.
    #[must_use]
    #[inline]
    pub fn is_left_click(&self) -> bool {
        Self::LeftClickAir.eq(self) || Self::LeftClickBlock.eq(self)
    }

    /// Gets whether this action is a result of a right click.
    #[must_use]
    #[inline]
    pub fn is_right_click(&self) -> bool {
        Self::RightClickAir.eq(self) || Self::RightClickBlock.eq(self)
    }
}

impl PlayerEvent for PlayerInteractEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
