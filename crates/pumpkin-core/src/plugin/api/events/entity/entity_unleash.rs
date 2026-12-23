use pumpkin_macros::{Event, cancellable};

/// Why a leash comes off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnleashReason {
    /// Who held the leash is dead or gone.
    HolderGone,
    /// The leashed entity is dead or gone.
    LeashedGone,
    PlayerUnleash,
    /// The leash became too long.
    Distance,
    Unknown,
}

impl UnleashReason {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::HolderGone => "HOLDER_GONE",
            Self::LeashedGone => "LEASHED_GONE",
            Self::PlayerUnleash => "PLAYER_UNLEASH",
            Self::Distance => "DISTANCE",
            Self::Unknown => "UNKNOWN",
        }
    }
}

/// An event that occurs when an entity is unleashed.
///
/// A [`PlayerUnleashEntityEvent`] follows when a player did it, with the reason `PLAYER_UNLEASH`.
///
/// [`PlayerUnleashEntityEvent`]: crate::plugin::api::events::player::PlayerUnleashEntityEvent
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityUnleashEvent {
    /// Entity ID being unleashed.
    pub entity_id: i32,
    /// The name of an [`UnleashReason`].
    pub reason: String,
    /// Whether the lead drops as an item.
    pub drop_leash: bool,
}

impl EntityUnleashEvent {
    #[must_use]
    pub fn new(entity_id: i32, reason: UnleashReason, drop_leash: bool) -> Self {
        Self {
            entity_id,
            reason: reason.name().to_string(),
            drop_leash,
            cancelled: false,
        }
    }
}
