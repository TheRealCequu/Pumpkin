use pumpkin_macros::{Event, cancellable};

/// What heals an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealReason {
    /// Over time, as animals do and as players do in peaceful.
    Regen,
    /// A player with enough food.
    Satiated,
    /// A player with a full food bar and saturation, who heals faster.
    FastSatiated,
    /// An animal that was fed.
    Eating,
    EnderCrystal,
    /// An instant effect.
    Magic,
    /// The regeneration effect.
    MagicRegen,
    WitherSpawn,
    /// A wither that killed something.
    Wither,
    Unknown,
}

/// An event that occurs when an entity regains health.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityRegainHealthEvent {
    /// The ID of the entity regaining health.
    pub entity_id: i32,

    /// The amount of health regained.
    pub amount: f32,

    pub reason: HealReason,
}

impl EntityRegainHealthEvent {
    #[must_use]
    pub const fn new(entity_id: i32, amount: f32, reason: HealReason) -> Self {
        Self {
            entity_id,
            amount,
            reason,
            cancelled: false,
        }
    }
}
