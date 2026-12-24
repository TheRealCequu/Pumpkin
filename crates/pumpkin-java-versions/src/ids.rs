//! The registry ids of 26.3.
//!
//! Every registry of 26.3 has the entries of the current version in the same order, without the
//! ones that came later. So the names of the later ones are enough to count its ids.

use std::{collections::HashMap, sync::LazyLock};

use pumpkin_data::{
    Block, BlockId, data_component::DataComponent, effect::StatusEffect, entity::EntityType,
    game_rules::GameRule, item::Item, particle::Particle, potion::Potion, screen::WindowType,
    sound::Sound,
};

/// Blocks 26.3 does not have, each with the block that is shown instead. Both have the same
/// states in the same order, but for the icicle: its first property is missing in the other one.
const BLOCKS: &[(&str, &str)] = &[
    ("snow_bricks", "snow_block"),
    ("snow_brick_slab", "smooth_quartz_slab"),
    ("snow_brick_stairs", "smooth_quartz_stairs"),
    ("snow_brick_wall", "diorite_wall"),
    ("packed_ice_bricks", "packed_ice"),
    ("packed_ice_brick_slab", "prismarine_brick_slab"),
    ("packed_ice_brick_stairs", "prismarine_brick_stairs"),
    ("packed_ice_brick_wall", "prismarine_wall"),
    ("chiseled_packed_ice", "packed_ice"),
    ("brittle_ice", "frosted_ice"),
    ("ice_crystal", "amethyst_cluster"),
    ("calcite_pillar", "quartz_pillar"),
    ("calcite_slab", "diorite_slab"),
    ("calcite_stairs", "diorite_stairs"),
    ("calcite_wall", "diorite_wall"),
    ("polished_calcite", "polished_diorite"),
    ("polished_calcite_slab", "polished_diorite_slab"),
    ("polished_calcite_stairs", "polished_diorite_stairs"),
    ("polished_calcite_wall", "diorite_wall"),
    ("polished_calcite_bricks", "quartz_bricks"),
    ("polished_calcite_brick_slab", "quartz_slab"),
    ("polished_calcite_brick_stairs", "quartz_stairs"),
    ("polished_calcite_brick_wall", "diorite_wall"),
    ("chiseled_soulshale", "chiseled_deepslate"),
    ("icicle", "pointed_dripstone"),
];

/// Items without a block of the same name, or with another replacement than the block has.
const ITEMS: &[(&str, &str)] = &[
    ("brittle_ice", "ice"),
    ("ice_ball", "snowball"),
    ("frostbite_spawn_egg", "stray_spawn_egg"),
    ("music_disc_flurry", "music_disc_13"),
];

/// The entity data of the replacement starts like the one of the entity.
const ENTITIES: &[(&str, &str)] = &[("frostbite", "zombie"), ("ice_ball", "snowball")];

const POTIONS: &[(&str, &str)] = &[("freezing", "slowness"), ("long_freezing", "long_slowness")];

const PARTICLES: &[(&str, &str)] = &[("freezing", "snowflake")];

/// The id of `item_snowball`, which only 26.3 has.
const GONE_PARTICLE: u16 = 64;

const COMPONENTS: &[(&str, &str)] = &[("dispense_behavior", "")];

const SOUNDS: &[(&str, &str)] = &[
    ("block.blue_ice.break", "block.glass.break"),
    ("block.blue_ice.fall", "block.glass.fall"),
    ("block.blue_ice.hit", "block.glass.hit"),
    ("block.blue_ice.place", "block.glass.place"),
    ("block.blue_ice.step", "block.glass.step"),
    ("block.brittle_ice.break", "block.glass.break"),
    ("block.brittle_ice.crack", "block.glass.hit"),
    ("block.brittle_ice.fall", "block.glass.fall"),
    ("block.brittle_ice.hit", "block.glass.hit"),
    ("block.brittle_ice.place", "block.glass.place"),
    ("block.brittle_ice.step", "block.glass.step"),
    ("block.chiseled_soulshale.break", "block.deepslate.break"),
    ("block.chiseled_soulshale.fall", "block.deepslate.fall"),
    ("block.chiseled_soulshale.hit", "block.deepslate.hit"),
    ("block.chiseled_soulshale.place", "block.deepslate.place"),
    ("block.chiseled_soulshale.step", "block.deepslate.step"),
    ("block.frosted_ice.break", "block.glass.break"),
    ("block.frosted_ice.fall", "block.glass.fall"),
    ("block.frosted_ice.hit", "block.glass.hit"),
    ("block.frosted_ice.place", "block.glass.place"),
    ("block.frosted_ice.step", "block.glass.step"),
    ("block.ice.ambient", "block.amethyst_block.chime"),
    ("block.ice.break", "block.glass.break"),
    ("block.ice.fall", "block.glass.fall"),
    ("block.ice.hit", "block.glass.hit"),
    ("block.ice.place", "block.glass.place"),
    ("block.ice.step", "block.glass.step"),
    ("block.ice_crystal.ambient", "block.amethyst_block.chime"),
    ("block.ice_crystal.break", "block.amethyst_cluster.break"),
    ("block.ice_crystal.fall", "block.amethyst_cluster.fall"),
    ("block.ice_crystal.hit", "block.amethyst_cluster.hit"),
    ("block.ice_crystal.place", "block.amethyst_cluster.place"),
    ("block.ice_crystal.step", "block.amethyst_cluster.step"),
    ("block.icicle.break", "block.glass.break"),
    ("block.icicle.fall", "block.glass.fall"),
    ("block.icicle.hit", "block.glass.hit"),
    ("block.icicle.land", "block.pointed_dripstone.land"),
    ("block.icicle.place", "block.glass.place"),
    ("block.icicle.step", "block.glass.step"),
    ("block.packed_ice.break", "block.glass.break"),
    ("block.packed_ice.fall", "block.glass.fall"),
    ("block.packed_ice.hit", "block.glass.hit"),
    ("block.packed_ice.place", "block.glass.place"),
    ("block.packed_ice.step", "block.glass.step"),
    ("entity.chicken_picky.step", "entity.chicken.step"),
    (
        "entity.drowned.converted_to_zombie",
        "entity.husk.converted_to_zombie",
    ),
    ("entity.frostbite.ambient", "entity.zombie.ambient"),
    (
        "entity.frostbite.converted_to_zombie",
        "entity.husk.converted_to_zombie",
    ),
    ("entity.frostbite.death", "entity.zombie.death"),
    ("entity.frostbite.hurt", "entity.zombie.hurt"),
    ("entity.frostbite.step", "entity.zombie.step"),
    ("entity.frostbite.throw", "entity.snowball.throw"),
    ("entity.ice_ball.break", "block.glass.break"),
    ("entity.ice_ball.throw", "entity.snowball.throw"),
    (
        "entity.parrot.imitate.frostbite",
        "entity.parrot.imitate.zombie",
    ),
    (
        "entity.zombie.converted_to_frostbite",
        "entity.zombie.converted_to_drowned",
    ),
    ("entity.zombie_nautilus.riding", "entity.nautilus.riding"),
    ("event.mob_effect.freezing", "entity.player.hurt_freeze"),
    ("music_disc.flurry", "music_disc.13"),
];

/// A jukebox of 26.3 has no `playlist_mode`, the last of the two properties.
const JUKEBOX: &str = "jukebox";

/// Where the ids of one registry are in 26.3.
pub struct Ids {
    /// By the current id. The second part tells that 26.3 has a replacement only.
    old: Vec<Option<(u16, bool)>>,
    /// By the id of 26.3.
    current: Vec<Option<u16>>,
}

impl Ids {
    fn new<'a>(
        names: impl IntoIterator<Item = &'a str>,
        later: &[(&str, &str)],
        gone: &[u16],
    ) -> Self {
        let names: Vec<_> = names.into_iter().map(bare).collect();
        let later: HashMap<_, _> = later.iter().copied().collect();
        let mut current = Vec::with_capacity(names.len());
        let mut ids = HashMap::new();
        for (id, name) in names.iter().enumerate() {
            if gone.contains(&(current.len() as u16)) {
                current.push(None);
            }
            if !later.contains_key(name) {
                ids.insert(*name, current.len() as u16);
                current.push(Some(id as u16));
            }
        }
        let old = names
            .iter()
            .map(|name| {
                let other = later.get(name);
                let id = ids.get(other.unwrap_or(name))?;
                Some((*id, other.is_some()))
            })
            .collect();
        Self { old, current }
    }

    /// The id in 26.3, of the replacement if there is one.
    pub fn old(&self, id: i32) -> Option<i32> {
        Some(i32::from(
            self.old.get(usize::try_from(id).ok()?)?.as_ref()?.0,
        ))
    }

    /// The id in 26.3 if it has the entry itself.
    pub fn exact(&self, id: i32) -> Option<i32> {
        let (id, replaced) = (*self.old.get(usize::try_from(id).ok()?)?)?;
        (!replaced).then_some(i32::from(id))
    }

    pub fn current(&self, id: i32) -> Option<i32> {
        let id = (*self.current.get(usize::try_from(id).ok()?)?)?;
        Some(i32::from(id))
    }
}

/// A name without the default namespace.
fn bare(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn blocks() -> impl Iterator<Item = &'static Block> {
    (0..BlockId::COUNT).filter_map(|id| BlockId::new(id).map(Block::from_id))
}

fn items() -> impl Iterator<Item = &'static Item> {
    (0..).map_while(Item::from_id)
}

pub static BLOCK: LazyLock<Ids> =
    LazyLock::new(|| Ids::new(blocks().map(|block| block.name), BLOCKS, &[]));

pub static ITEM: LazyLock<Ids> = LazyLock::new(|| {
    let later: Vec<_> = BLOCKS.iter().chain(ITEMS).copied().collect();
    Ids::new(items().map(|item| item.registry_key), &later, &[])
});

pub static ENTITY: LazyLock<Ids> = LazyLock::new(|| {
    let types = (0..).map_while(EntityType::from_raw);
    Ids::new(types.map(|entity| entity.resource_name), ENTITIES, &[])
});

/// The only later effect is the last one.
pub static EFFECT: LazyLock<Ids> = LazyLock::new(|| {
    let count = u16::from(StatusEffect::FREEZING.id);
    Ids {
        old: (0..count).map(|id| Some((id, false))).collect(),
        current: (0..count).map(Some).collect(),
    }
});

pub static POTION: LazyLock<Ids> = LazyLock::new(|| {
    let potions = (0..).map_while(Potion::from_id);
    Ids::new(potions.map(|potion| potion.name), POTIONS, &[])
});

pub static PARTICLE: LazyLock<Ids> = LazyLock::new(|| {
    let particles = (0..).map_while(Particle::from_id).collect::<Vec<_>>();
    Ids::new(
        particles.iter().map(Particle::to_name),
        PARTICLES,
        &[GONE_PARTICLE],
    )
});

pub static COMPONENT: LazyLock<Ids> = LazyLock::new(|| {
    let components = (0..).map_while(DataComponent::try_from_id);
    Ids::new(components.map(DataComponent::to_name), COMPONENTS, &[])
});

/// The state in 26.3 by the current one.
static STATE: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let later: HashMap<_, _> = BLOCKS.iter().copied().collect();
    let mut first = HashMap::new();
    let mut next = 0;
    for block in blocks().filter(|block| !later.contains_key(bare(block.name))) {
        let count = old_states(block);
        first.insert(bare(block.name), (next, count));
        next += count;
    }
    let mut states = Vec::new();
    for block in blocks() {
        let name = bare(block.name);
        let (first, count) = first
            .get(later.get(name).copied().unwrap_or(name))
            .copied()
            .unwrap_or((0, 1));
        for offset in 0..block.states.len() as u16 {
            let offset = if name == JUKEBOX {
                offset / 2
            } else {
                offset % count
            };
            states.push(first + offset);
        }
    }
    states
});

fn old_states(block: &Block) -> u16 {
    let states = block.states.len() as u16;
    if bare(block.name) == JUKEBOX {
        states / 2
    } else {
        states
    }
}

/// The block state in 26.3. Its first state, air, for one that is not known.
pub fn old_state(state: i32) -> i32 {
    usize::try_from(state)
        .ok()
        .and_then(|state| STATE.get(state))
        .map_or(0, |state| i32::from(*state))
}

static LATER_SOUNDS: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| SOUNDS.iter().copied().collect());

/// The sound that 26.3 plays, without the default namespace.
pub fn old_sound(name: &str) -> &str {
    let name = bare(name);
    LATER_SOUNDS.get(name).copied().unwrap_or(name)
}

pub fn sound_name(id: i32) -> Option<&'static str> {
    Sound::slice()
        .get(usize::try_from(id).ok()?)
        .map(Sound::to_name)
}

/// Later names and what stands for them where 26.3 reads a name instead of an id.
static NAMES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    // The last one counts.
    [SOUNDS, BLOCKS, ENTITIES, POTIONS, ITEMS]
        .into_iter()
        .flatten()
        .copied()
        .collect()
});

/// What 26.3 has instead of a name like `minecraft:icicle` in the field `key`. Where only names
/// are expected, `icicle` is the same.
pub fn old_name(key: &str, name: &str) -> Option<&'static str> {
    const NAMES_ONLY: [&str; 6] = ["Name", "block", "id", "item", "potion", "type"];
    let name = name
        .strip_prefix("minecraft:")
        .or_else(|| NAMES_ONLY.contains(&key).then_some(name))?;
    // Some names are those of two things with different replacements.
    let first = match key {
        "Name" | "block" => BLOCKS,
        "type" => PARTICLES,
        _ => &[],
    };
    first
        .iter()
        .find(|(later, _)| *later == name)
        .map(|(_, other)| *other)
        .or_else(|| NAMES.get(name).copied())
}

/// Whether the current version has the name and 26.3 does not.
pub fn is_later(name: &str) -> bool {
    NAMES.contains_key(name)
}

/// The fluids of 26.3, which has the flowing ones apart.
pub fn old_fluids(id: i32) -> Vec<i32> {
    const WATER: i32 = 1;
    const LAVA: i32 = 2;
    match id {
        WATER => vec![1, 2],
        LAVA => vec![3, 4],
        _ => vec![id],
    }
}

pub const JUKEBOX_MENU: i32 = WindowType::Jukebox as i32;

/// The menu in 26.3. A jukebox has the slots of a chest with three rows.
pub const fn old_menu(id: i32) -> i32 {
    match id {
        JUKEBOX_MENU => WindowType::Generic9x3 as i32,
        _ if id > JUKEBOX_MENU => id - 1,
        _ => id,
    }
}

/// A bubble, which is gone at once outside of water.
pub const UNSEEN_PARTICLE: i32 = Particle::Bubble.to_id() as i32;

/// The number of the game rule that clients before 26.4.1 send by name.
pub fn game_rule(name: &str) -> Option<i32> {
    let rule = bare(name);
    let number = GameRule::all()
        .iter()
        .position(|of| of.to_string() == rule)?;
    i32::try_from(number).ok()
}
