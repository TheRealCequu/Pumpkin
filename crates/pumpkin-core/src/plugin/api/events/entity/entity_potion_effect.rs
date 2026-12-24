use pumpkin_data::potion::Effect;
use pumpkin_macros::{Event, cancellable};

/// Why an entity gets or loses an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectCause {
    AreaEffectCloud,
    Arrow,
    Attack,
    Axolotl,
    Beacon,
    Command,
    Conduit,
    Conversion,
    Death,
    Dolphin,
    Expiration,
    Food,
    Illusion,
    Milk,
    Nautilus,
    PatrolCaptain,
    Plugin,
    PotionDrink,
    PotionSplash,
    SpiderSpawn,
    Totem,
    TurtleHelmet,
    VillagerTrade,
    Warden,
    WitherRose,
    Unknown,
}

/// An event that occurs when a potion status effect is applied to an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityPotionEffectEvent {
    /// The ID of the entity.
    pub entity_id: i32,
    /// Effect name.
    pub effect_name: String,
    /// Duration in ticks.
    pub duration: i32,
    /// Amplifier.
    pub amplifier: u8,
    /// The effect with everything it has. `None` if a plugin fired the event.
    pub effect: Option<Effect>,
    /// The effect of this type that the entity already has.
    pub old_effect: Option<Effect>,
    /// Whether the effect takes the place of the old one. A weaker one only waits behind it.
    pub overrides: bool,
    /// The ID of the entity that gave the effect.
    pub source_id: Option<i32>,
    pub cause: EffectCause,
}

impl EntityPotionEffectEvent {
    #[must_use]
    pub const fn new(entity_id: i32, effect_name: String, duration: i32, amplifier: u8) -> Self {
        Self {
            entity_id,
            effect_name,
            duration,
            amplifier,
            effect: None,
            old_effect: None,
            overrides: true,
            source_id: None,
            cause: EffectCause::Unknown,
            cancelled: false,
        }
    }
}

/// An event that occurs when an entity is about to lose an effect.
///
/// Cancelling it keeps the effect. One that has run out asks again in every tick.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityEffectRemoveEvent {
    /// The ID of the entity.
    pub entity_id: i32,
    pub effect: Effect,
    pub cause: EffectCause,
    /// Whether all effects are removed at once.
    pub all: bool,
}
