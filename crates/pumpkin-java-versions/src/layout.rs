//! How the values in packets are laid out, as the stream codecs of vanilla write them.

use std::sync::LazyLock;

use pumpkin_data::data_component::DataComponent;

use crate::{ids, walk::Kind};
use Kind::{
    Bytes, Choice, Component, Either, Exact, Holder, Id, Ingredient, Later, LaterOptionalSound,
    List, Nbt, Opt, Particle, Ref, SameSet, Seq, Set, Sound, State, Str, Template, Var,
};

pub const ITEM_NAME: i32 = DataComponent::ItemName.to_id() as i32;
pub const POTION_CONTENTS: i32 = DataComponent::PotionContents.to_id() as i32;
pub const CUSTOM_DATA: i32 = DataComponent::CustomData.to_id() as i32;

pub const BOOL: Kind = Bytes(1);
pub const FLOAT: Kind = Bytes(4);
const INT: Kind = Bytes(4);
const LONG: Kind = Bytes(8);
const UUID: Kind = Bytes(16);
pub const VEC3: Kind = Bytes(24);
const NOTHING: Kind = Seq(&[]);

/// A position in the world is one number, one in a dimension has its name before it.
pub const POSITION: Kind = LONG;
const GLOBAL_POSITION: Kind = Seq(&[Str, POSITION]);
pub const POSITION_SOURCE: Kind = Choice(&[POSITION, Seq(&[Var, FLOAT])]);

static EFFECT_DETAILS: Kind = Seq(&[Var, Var, BOOL, BOOL, BOOL, Opt(&Ref(&EFFECT_DETAILS))]);
const EFFECT: Kind = Seq(&[Exact(&ids::EFFECT), Ref(&EFFECT_DETAILS)]);

const CONSUME_EFFECT: Kind = Choice(&[
    Seq(&[List(&EFFECT), FLOAT]),
    Set(&ids::EFFECT),
    NOTHING,
    Seq(&[FLOAT, BOOL]),
    Sound,
]);

const PROPERTIES: Kind = List(&Seq(&[Str, Str, Opt(&Str)]));
const PROFILE: Kind = Seq(&[
    Either(
        &Seq(&[UUID, Str, PROPERTIES]),
        &Seq(&[Opt(&Str), Opt(&UUID), PROPERTIES]),
    ),
    Opt(&Str),
    Opt(&Str),
    Opt(&Str),
    Opt(&BOOL),
]);

const BLOCK_PREDICATE: Kind = Seq(&[
    Opt(&Set(&ids::BLOCK)),
    Opt(&List(&Seq(&[
        Str,
        Either(&Str, &Seq(&[Opt(&Str), Opt(&Str)])),
    ]))),
    Opt(&Nbt),
    COMPONENTS,
    List(&Seq(&[Either(&Var, &Exact(&ids::COMPONENT)), Nbt])),
]);
/// The components that something has to have.
pub const COMPONENTS: Kind = List(&Component);

const ENTITY_DATA: Kind = Seq(&[Id(&ids::ENTITY), Nbt]);
const INT_OR_NAME: Kind = Either(&INT, &Str);
const FUEL: Kind = Seq(&[INT_OR_NAME, INT_OR_NAME]);
const SOUND: Kind = Opt(&Sound);
const COLORS: Kind = List(&INT);
const FIREWORK: Kind = Seq(&[Var, COLORS, COLORS, BOOL, BOOL]);
const KINETIC_CONDITION: Kind = Opt(&Seq(&[Var, FLOAT, FLOAT]));
const TEXT_LINES: Kind = Seq(&[Nbt, Nbt, Nbt, Nbt]);
const POT_SIDE: Kind = Opt(&Template);
const TRIM_MATERIAL: Kind = Holder(&Seq(&[Str, Nbt]));
pub const TRIM_PATTERN: Kind = Holder(&Seq(&[Str, Nbt, BOOL]));
pub const PAINTING: Kind = Holder(&Seq(&[Var, Var, Str, Opt(&Nbt), Opt(&Nbt)]));

/// The components that are more than a number, a color or the variant of an animal.
const COMPONENT_KINDS: &[(&[&str], Kind)] = &[
    (
        &["creative_slot_lock", "glider", "unbreakable", "waxed"],
        NOTHING,
    ),
    (&["enchantment_glint_override"], BOOL),
    (
        &[
            "dyed_color",
            "minimum_attack_charge",
            "potion_duration_scale",
        ],
        FLOAT,
    ),
    (&["item_model", "note_block_sound", "tooltip_style"], Str),
    // These have no layout of their own.
    (
        &[
            "bucket_entity_data",
            "container_loot",
            "custom_data",
            "custom_name",
            "debug_stick_state",
            "dispense_behavior",
            "intangible_projectile",
            "item_name",
            "lock",
            "map_decorations",
            "recipes",
        ],
        Nbt,
    ),
    (&["lore"], List(&Nbt)),
    (&["can_break", "can_place_on"], List(&BLOCK_PREDICATE)),
    (
        &["attack_animation", "interact_animation"],
        Seq(&[Var, Var]),
    ),
    (&["attack_range"], Bytes(24)),
    (
        &["attribute_modifiers"],
        List(&Seq(&[
            Var,
            Str,
            Bytes(8),
            Var,
            Var,
            Choice(&[NOTHING, NOTHING, Nbt]),
        ])),
    ),
    (
        &["banner_patterns"],
        List(&Seq(&[Holder(&Seq(&[Str, Str])), Var])),
    ),
    (&["bees"], List(&Seq(&[ENTITY_DATA, Var, Var]))),
    (&["block_entity_data"], Seq(&[Var, Nbt])),
    (&["block_state"], List(&Seq(&[Str, Str]))),
    (
        &["blocks_attacks"],
        Seq(&[
            FLOAT,
            FLOAT,
            List(&Seq(&[FLOAT, Opt(&SameSet), FLOAT, FLOAT])),
            Bytes(12),
            Opt(&SameSet),
            SOUND,
            SOUND,
        ]),
    ),
    (&["break_sound"], Sound),
    (&["brewing_fuel", "cooking_fuel"], FUEL),
    (&["bundle_contents", "charged_projectiles"], List(&Template)),
    (&["compostable"], INT_OR_NAME),
    (
        &["consumable"],
        Seq(&[FLOAT, Var, LaterOptionalSound, BOOL, List(&CONSUME_EFFECT)]),
    ),
    (&["container"], List(&Opt(&Template))),
    (
        &["custom_model_data"],
        Seq(&[List(&FLOAT), List(&BOOL), List(&Str), List(&INT)]),
    ),
    (&["damage_resistant", "provides_banner_patterns"], SameSet),
    (&["death_protection"], List(&CONSUME_EFFECT)),
    (
        &["enchantments", "stored_enchantments"],
        List(&Seq(&[Var, Var])),
    ),
    (&["entity_data"], ENTITY_DATA),
    (
        &["equippable"],
        Seq(&[
            Var,
            LaterOptionalSound,
            Opt(&Str),
            Opt(&Str),
            Opt(&Set(&ids::ENTITY)),
            Bytes(5),
            LaterOptionalSound,
        ]),
    ),
    (&["firework_explosion"], FIREWORK),
    (&["fireworks"], Seq(&[Var, List(&FIREWORK)])),
    (&["food"], Seq(&[Var, FLOAT, BOOL])),
    (
        &["instrument"],
        Holder(&Seq(&[Sound, FLOAT, FLOAT, Var, Nbt])),
    ),
    (
        &["jukebox_playable"],
        Holder(&Seq(&[Sound, Nbt, FLOAT, Var])),
    ),
    (
        &["kinetic_weapon"],
        Seq(&[
            Var,
            Var,
            KINETIC_CONDITION,
            KINETIC_CONDITION,
            KINETIC_CONDITION,
            FLOAT,
            FLOAT,
            SOUND,
            SOUND,
        ]),
    ),
    (&["lodestone_tracker"], Seq(&[Opt(&GLOBAL_POSITION), BOOL])),
    (&["mob_visibility"], Seq(&[Set(&ids::ENTITY), FLOAT])),
    (&["painting/variant"], PAINTING),
    (&["piercing_weapon"], Seq(&[BOOL, BOOL, SOUND, SOUND])),
    (
        &["pot_decorations"],
        Seq(&[POT_SIDE, POT_SIDE, POT_SIDE, POT_SIDE]),
    ),
    (
        &["potion_contents"],
        Seq(&[Opt(&Id(&ids::POTION)), Opt(&INT), List(&EFFECT), Opt(&Str)]),
    ),
    (&["profile"], PROFILE),
    (&["provides_trim_material"], TRIM_MATERIAL),
    (&["repairable"], Set(&ids::ITEM)),
    (
        &["sign_text_back", "sign_text_front"],
        Seq(&[TEXT_LINES, Opt(&TEXT_LINES), Var, BOOL]),
    ),
    (&["sulfur_cube_content", "use_remainder"], Template),
    (
        &["suspicious_stew_effects"],
        List(&Seq(&[Exact(&ids::EFFECT), Var])),
    ),
    (
        &["tool"],
        Seq(&[
            List(&Seq(&[Set(&ids::BLOCK), Opt(&FLOAT), Opt(&BOOL)])),
            FLOAT,
            Var,
            BOOL,
        ]),
    ),
    (
        &["tooltip_display"],
        Seq(&[Later(&BOOL, &[1]), BOOL, List(&Exact(&ids::COMPONENT))]),
    ),
    (&["trim"], Seq(&[TRIM_MATERIAL, TRIM_PATTERN])),
    (&["use_cooldown"], Seq(&[FLOAT, Opt(&Str)])),
    (&["use_effects"], Seq(&[BOOL, BOOL, FLOAT])),
    (&["weapon"], Seq(&[Var, FLOAT])),
    (&["writable_book_content"], List(&Seq(&[Str, Opt(&Str)]))),
    (
        &["written_book_content"],
        Seq(&[
            Str,
            Opt(&Str),
            Str,
            Var,
            List(&Seq(&[Nbt, Opt(&Nbt)])),
            BOOL,
        ]),
    ),
];

fn component_kind(name: &str) -> Kind {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    COMPONENT_KINDS
        .iter()
        .find(|(names, _)| names.contains(&name))
        .map_or(Var, |(_, kind)| *kind)
}

/// The value of the component with this id in the current version.
pub fn component(id: i32) -> Option<Kind> {
    static KINDS: LazyLock<Vec<Kind>> = LazyLock::new(|| {
        (0..)
            .map_while(DataComponent::try_from_id)
            .map(|component| component_kind(component.to_name()))
            .collect()
    });
    KINDS.get(usize::try_from(id).ok()?).copied()
}

static SLOT_DISPLAY: Kind = Choice(&[
    NOTHING,
    NOTHING,
    Ref(&SLOT_DISPLAY),
    Seq(&[Ref(&SLOT_DISPLAY), Exact(&ids::COMPONENT)]),
    Id(&ids::ITEM),
    Template,
    Set(&ids::ITEM),
    Seq(&[Ref(&SLOT_DISPLAY), Ref(&SLOT_DISPLAY)]),
    Seq(&[Ref(&SLOT_DISPLAY), Ref(&SLOT_DISPLAY), TRIM_PATTERN]),
    Seq(&[Ref(&SLOT_DISPLAY), Ref(&SLOT_DISPLAY)]),
    List(&Ref(&SLOT_DISPLAY)),
]);
const SLOT: Kind = Ref(&SLOT_DISPLAY);

const RECIPE: Kind = Choice(&[
    Seq(&[List(&SLOT), SLOT, SLOT]),
    Seq(&[Var, Var, List(&SLOT), SLOT, SLOT]),
    Seq(&[SLOT, SLOT, SLOT, SLOT, Var, FLOAT]),
    Seq(&[SLOT, SLOT, SLOT]),
    Seq(&[SLOT, SLOT, SLOT, SLOT, SLOT]),
]);

/// The value of an entity data entry by the number of its serializer.
pub const ENTITY_VALUES: &[Kind] = &[
    BOOL,
    Var,
    Var,
    FLOAT,
    Str,
    Nbt,
    Opt(&Nbt),
    Kind::Stack,
    BOOL,
    Bytes(12),
    POSITION,
    Opt(&POSITION),
    Var,
    Opt(&UUID),
    State,
    // Zero for none, and air is zero in both versions.
    State,
    Particle,
    List(&Particle),
    Seq(&[Var, Var, Var]),
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Var,
    Opt(&GLOBAL_POSITION),
    PAINTING,
    Var,
    Var,
    Var,
    Var,
    Bytes(12),
    Bytes(16),
    PROFILE,
    Var,
    Var,
];

const COST: Kind = Seq(&[Id(&ids::ITEM), Var, COMPONENTS]);
pub const MERCHANT_OFFERS: &[Kind] =
    &[Var, List(&Seq(&[COST, Kind::Stack, Opt(&COST), Bytes(25)]))];

pub const RECIPE_BOOK_ADD: &[Kind] = &[List(&Seq(&[
    Var,
    RECIPE,
    Var,
    Var,
    Opt(&List(&Ingredient)),
    BOOL,
]))];
pub const GHOST_RECIPE: &[Kind] = &[Var, RECIPE];
pub const UPDATE_RECIPES: &[Kind] = &[
    List(&Seq(&[Str, List(&Exact(&ids::ITEM))])),
    List(&Seq(&[Ingredient, SLOT])),
];

const STATISTIC: Kind = Seq(&[
    Choice(&[
        Exact(&ids::BLOCK),
        Exact(&ids::ITEM),
        Exact(&ids::ITEM),
        Exact(&ids::ITEM),
        Exact(&ids::ITEM),
        Exact(&ids::ITEM),
        Exact(&ids::ENTITY),
        Exact(&ids::ENTITY),
        Var,
    ]),
    Var,
]);
pub const STATISTICS: &[Kind] = &[List(&STATISTIC)];

/// Up to the flags, which tell whether a background follows.
pub const ADVANCEMENT_DISPLAY: &[Kind] = &[Nbt, Nbt, Template, Var];

pub const PLAYER_CHAT: &[Kind] = &[
    Var,
    UUID,
    Var,
    Opt(&Bytes(256)),
    Seq(&[Str, LONG, LONG, List(&Holder(&Bytes(256)))]),
    Opt(&Nbt),
    Choice(&[NOTHING, NOTHING, List(&LONG)]),
    // Every chat type is in the registry.
    Var,
    Nbt,
    Opt(&Nbt),
];
pub const BOSS_BAR: &[Kind] = &[
    UUID,
    Choice(&[Nbt, NOTHING, NOTHING, Nbt, NOTHING, NOTHING]),
];
pub const OBJECTIVE: &[Kind] = &[Str, Choice(&[Nbt, NOTHING, Nbt])];
pub const SCORE: &[Kind] = &[Str, Str, Var, Opt(&Nbt)];
pub const EXPLOSION_BLOCKS: Kind = List(&Seq(&[Particle, FLOAT, FLOAT, Var]));
