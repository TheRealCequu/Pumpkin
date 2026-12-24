use std::sync::Arc;

use pumpkin_macros::{Event, cancellable};
use pumpkin_util::Hand;

use crate::entity::player::Player;

/// Why an entity loses its leash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnleashReason {
    /// A player takes it off or cuts it.
    PlayerUnleash,
    HolderGone,
    LeashedGone,
    /// It got too long.
    Distance,
    Unknown,
}

impl UnleashReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PlayerUnleash => "player_unleash",
            Self::HolderGone => "holder_gone",
            Self::LeashedGone => "leashed_gone",
            Self::Distance => "distance",
            Self::Unknown => "unknown",
        }
    }
}

/// An event that occurs when an entity is unleashed.
///
/// A [`PlayerUnleashEntityEvent`] follows when a player did it.
///
/// [`PlayerUnleashEntityEvent`]: crate::plugin::api::events::player::PlayerUnleashEntityEvent
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityUnleashEvent {
    /// Entity ID being unleashed.
    pub entity_id: i32,
    pub reason: UnleashReason,
    /// The player that takes the leash off.
    pub player: Option<Arc<Player>>,
    /// The hand of that player.
    pub hand: Hand,
    /// Whether the lead is dropped.
    pub drop_leash: bool,
}

impl EntityUnleashEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        reason: UnleashReason,
        player: Option<Arc<Player>>,
        drop_leash: bool,
    ) -> Self {
        Self {
            entity_id,
            reason,
            player,
            hand: Hand::Right,
            drop_leash,
            cancelled: false,
        }
    }
}
