//! The packets of the server.

use std::collections::HashMap;

use bytes::Bytes;
use pumpkin_data::{
    entity::EntityType,
    packet::clientbound::{config, login, play},
};

use crate::{
    Change, commands, ids,
    layout::{self, BOOL, FLOAT, POSITION, VEC3},
    walk::{
        Kind::{
            self, Bytes as Raw, Exact, Holder, Id, List, Nbt, Opt, Particle, Seq, Sound, Stack,
            State, Str, Var,
        },
        Read, Walk,
    },
};

/// The last entry of an entity's data.
const DATA_END: u8 = 0xFF;
/// The entry that 26.3 does not have, in the data of a [`Zombie`].
const DATA_FREEZING: u8 = 19;

/// The size of a section's block states and biomes from which on the ids are not in a palette.
const DIRECT_STATE_BITS: usize = 9;
const DIRECT_BIOME_BITS: usize = 9;
/// The blocks of a section.
const SECTION: usize = 4096;
/// The biomes of a section in 26.3, and how many different ones fit into a palette there.
const CELLS: usize = 64;
const MAX_BIOMES: usize = 8;

/// The flag of an advancement that has a background.
const HAS_BACKGROUND: i32 = 1;
/// More entries of the equipment follow.
const MORE_SLOTS: u8 = 0x80;

/// A zombie of the current version has an entry more in its data.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Zombie {
    /// With entries of its own after it.
    Villager,
    /// The replacement has none of the entries after it.
    Other,
}

/// What a client of 26.3 was told.
#[derive(Default)]
pub struct Shown {
    zombies: HashMap<i32, Zombie>,
    /// The window that is a jukebox, shown as a chest.
    jukebox: Option<i32>,
    /// A packet that has to follow the one that was just changed.
    pub next: Option<Bytes>,
}

impl Shown {
    pub fn play(&mut self, id: i32, body: &[u8]) -> Read<Change> {
        let mut walk = Walk::new(body, true);
        let mut new_id = if id > play::ADD_ENTITY_MOTION.0 {
            id - 1
        } else {
            id
        };
        if let Some(kinds) = layout(id) {
            walk.all(kinds)?;
        } else if id == play::ADD_ENTITY_MOTION {
            // An explosion can push a player in 26.3, but nothing else. The server sends no others.
            new_id = play::EXPLODE.0 - 1;
            push(&mut walk)?;
        } else if !self.play_by_hand(id, &mut walk)? {
            return Some(Change::Drop);
        }
        Some(packet(new_id, walk))
    }

    /// `false` for a packet that 26.3 cannot show.
    #[expect(clippy::too_many_lines, reason = "one arm for each packet")]
    fn play_by_hand(&mut self, id: i32, walk: &mut Walk) -> Read<bool> {
        const ADD_ENTITY: i32 = play::ADD_ENTITY.0;
        const REMOVE_ENTITIES: i32 = play::REMOVE_ENTITIES.0;
        const SET_ENTITY_DATA: i32 = play::SET_ENTITY_DATA.0;
        const SET_EQUIPMENT: i32 = play::SET_EQUIPMENT.0;
        const ENTITY_POSITION_SYNC: i32 = play::ENTITY_POSITION_SYNC.0;
        const MOVE_ENTITY_POS: i32 = play::MOVE_ENTITY_POS.0;
        const MOVE_ENTITY_POS_ROT: i32 = play::MOVE_ENTITY_POS_ROT.0;
        const LEVEL_CHUNK_WITH_LIGHT: i32 = play::LEVEL_CHUNK_WITH_LIGHT.0;
        const CHUNKS_BIOMES: i32 = play::CHUNKS_BIOMES.0;
        const SECTION_BLOCKS_UPDATE: i32 = play::SECTION_BLOCKS_UPDATE.0;
        const LEVEL_EVENT: i32 = play::LEVEL_EVENT.0;
        const EXPLODE: i32 = play::EXPLODE.0;
        const STOP_SOUND: i32 = play::STOP_SOUND.0;
        const LOGIN: i32 = play::LOGIN.0;
        const RESPAWN: i32 = play::RESPAWN.0;
        const START_CONFIGURATION: i32 = play::START_CONFIGURATION.0;
        const OPEN_SCREEN: i32 = play::OPEN_SCREEN.0;
        const CONTAINER_SET_DATA: i32 = play::CONTAINER_SET_DATA.0;
        const UPDATE_ADVANCEMENTS: i32 = play::UPDATE_ADVANCEMENTS.0;
        const COMMANDS: i32 = play::COMMANDS.0;
        const UPDATE_TAGS: i32 = play::UPDATE_TAGS.0;
        const TRANSFER: i32 = play::TRANSFER.0;

        match id {
            ADD_ENTITY => self.add_entity(walk)?,
            REMOVE_ENTITIES => {
                for _ in 0..walk.copy_var()? {
                    let entity = walk.copy_var()?;
                    self.zombies.remove(&entity);
                }
            }
            SET_ENTITY_DATA => self.entity_data(walk)?,
            SET_EQUIPMENT => {
                walk.copy_var()?;
                loop {
                    let slot = walk.array::<1>()?[0];
                    walk.out.push(slot);
                    walk.copy_as(Stack)?;
                    if slot & MORE_SLOTS == 0 {
                        break;
                    }
                }
            }
            ENTITY_POSITION_SYNC => {
                let entity = walk.copy_var()?;
                if walk.copy_var()? == 0 {
                    walk.copy(24)?;
                } else {
                    walk.copy_as(List(&Seq(&[VEC3, Var])))?;
                    walk.flag()?;
                }
                walk.copy(8)?;
                let head = f32::from_be_bytes(walk.array()?);
                self.next = Some(head_rotation(entity, head));
            }
            MOVE_ENTITY_POS | MOVE_ENTITY_POS_ROT => {
                walk.copy_var()?;
                if walk.copy_var()? >> 1 != 0 {
                    walk.flag()?;
                }
            }
            LEVEL_CHUNK_WITH_LIGHT => chunk(walk)?,
            CHUNKS_BIOMES => {
                for _ in 0..walk.copy_var()? {
                    walk.copy(8)?;
                    sections(walk, biomes)?;
                }
            }
            SECTION_BLOCKS_UPDATE => {
                walk.copy(8)?;
                for _ in 0..walk.copy_var()? {
                    let change = walk.long_var()?;
                    let state = ids::old_state(i32::try_from(change >> 12).ok()?);
                    walk.put_long_var((state as u64) << 12 | change & 0xFFF);
                }
            }
            LEVEL_EVENT => level_event(walk)?,
            EXPLODE => explosion(walk)?,
            STOP_SOUND => {
                let flags = walk.array::<1>()?[0];
                walk.out.push(flags);
                if flags & 1 != 0 {
                    walk.copy_var()?;
                }
                if flags & 2 != 0 {
                    let name = walk.str()?;
                    walk.put_str(ids::old_sound(name));
                }
            }
            LOGIN => {
                *self = Self::default();
                walk.all(&[Raw(5), List(&Str), Var, Var, Var, Raw(3)])?;
                spawn_info(walk)?;
            }
            // The client keeps the entities if it stays in the dimension.
            RESPAWN => spawn_info(walk)?,
            START_CONFIGURATION => *self = Self::default(),
            OPEN_SCREEN => {
                let window = walk.copy_var()?;
                let menu = walk.var()?;
                let is_jukebox = menu == ids::JUKEBOX_MENU;
                self.jukebox = is_jukebox.then_some(window);
                walk.put_var(ids::old_menu(menu));
                walk.copy_as(Nbt)?;
            }
            CONTAINER_SET_DATA => {
                let window = walk.copy_var()?;
                return Some(self.jukebox != Some(window));
            }
            UPDATE_ADVANCEMENTS => advancements(walk)?,
            COMMANDS => commands::tree(walk)?,
            UPDATE_TAGS => tags(walk)?,
            TRANSFER => transfer(walk)?,
            _ => {}
        }
        Some(true)
    }

    fn add_entity(&mut self, walk: &mut Walk) -> Read {
        let entity = walk.copy_var()?;
        walk.copy(16)?;
        let id = walk.var()?;
        let kind = EntityType::from_raw(u16::try_from(id).ok()?)?;
        walk.put_var(ids::ENTITY.old(id)?);
        let zombie = match kind.resource_name {
            "zombie_villager" => Some(Zombie::Villager),
            "drowned" | "frostbite" | "husk" | "zombie" | "zombified_piglin" => Some(Zombie::Other),
            _ => None,
        };
        match zombie {
            Some(zombie) => self.zombies.insert(entity, zombie),
            None => self.zombies.remove(&entity),
        };
        walk.copy(24)?;
        motion(walk)?;
        walk.copy(3)?;
        if kind.resource_name == "falling_block" {
            walk.copy_as(State)?;
        }
        Some(())
    }

    fn entity_data(&self, walk: &mut Walk) -> Read {
        let entity = walk.copy_var()?;
        let zombie = self.zombies.get(&entity).copied();
        loop {
            let index = walk.array::<1>()?[0];
            if index == DATA_END {
                walk.out.push(DATA_END);
                return Some(());
            }
            let index = match zombie {
                Some(Zombie::Villager) if index > DATA_FREEZING => Some(index - 1),
                Some(_) if index >= DATA_FREEZING => None,
                _ => Some(index),
            };
            walk.missing = index.is_none();
            let start = walk.out.len();
            walk.out.push(index.unwrap_or(0));
            let value = walk.copy_var()?;
            let kind = *layout::ENTITY_VALUES.get(usize::try_from(value).ok()?)?;
            walk.copy_as(kind)?;
            if walk.missing {
                walk.out.truncate(start);
            }
            walk.missing = false;
        }
    }
}

/// `None` for a packet that has nothing before the configuration to change.
pub fn login(id: i32, body: &[u8]) -> Read<Change> {
    Some(if id == login::APPLY_OPTIONS {
        Change::Drop
    } else if id == login::LOGIN_FINISHED {
        // The last byte tells whether the server enforces something that 26.3 does not know.
        packet(id, Walk::new(body.split_last()?.1, true))
    } else {
        Change::Same
    })
}

const LATER_REGISTRIES: [&str; 2] = ["minecraft:block_sound_set", "minecraft:dispense_behavior"];

pub fn configuration(id: i32, body: &[u8]) -> Read<Change> {
    let mut walk = Walk::new(body, true);
    if id == config::COMMANDS {
        return Some(Change::Drop);
    } else if id == config::UPDATE_TAGS {
        tags(&mut walk)?;
    } else if id == config::REGISTRY_DATA {
        let registry = walk.str()?;
        if LATER_REGISTRIES.contains(&registry) {
            return Some(Change::Drop);
        }
        walk.put_str(registry);
        // A name stays: ids of the other packets count the entries.
        walk.copy_as(List(&Seq(&[Str, Opt(&Nbt)])))?;
    } else if id == config::DISCONNECT || id == config::SHOW_DIALOG {
        walk.copy_as(Nbt)?;
    } else if id == config::TRANSFER {
        transfer(&mut walk)?;
    } else {
        return Some(Change::Same);
    }
    Some(packet(id, walk))
}

fn head_rotation(entity: i32, degrees: f32) -> Bytes {
    let mut packet = Walk::new(&[], true);
    packet.put_var(play::ROTATE_HEAD.0 - 1);
    packet.put_var(entity);
    packet
        .out
        .push((degrees * 256.0 / 360.0).floor() as i32 as u8);
    packet.out.into()
}

fn packet(id: i32, walk: Walk) -> Change {
    if walk.missing {
        return Change::Drop;
    }
    let mut packet = Walk::new(&[], true);
    packet.put_var(id);
    let mut packet = packet.out;
    packet.extend(walk.finish());
    Change::To(packet.into())
}

/// The start of a packet up to the last value that is different, if a list of values is enough.
fn layout(id: i32) -> Option<&'static [Kind]> {
    const TABLE: &[(i32, &[Kind])] = &[
        (play::ADD_TRANSIENT_BLOCK.0, &[POSITION, State]),
        (play::AWARD_STATS.0, layout::STATISTICS),
        (play::BLOCK_ENTITY_DATA.0, &[POSITION, Var, Nbt]),
        (play::BLOCK_EVENT.0, &[POSITION, Raw(2), Id(&ids::BLOCK)]),
        (play::BLOCK_UPDATE.0, &[POSITION, State]),
        (play::BOSS_EVENT.0, layout::BOSS_BAR),
        (
            play::CONTAINER_SET_CONTENT.0,
            &[Var, Var, List(&Stack), Stack],
        ),
        (play::CONTAINER_SET_SLOT.0, &[Var, Var, Raw(2), Stack]),
        (play::DISCONNECT.0, &[Nbt]),
        (play::DISGUISED_CHAT.0, &[Nbt, Var, Nbt, Opt(&Nbt)]),
        (play::LEVEL_PARTICLES.0, &[Particle]),
        (play::MERCHANT_OFFERS.0, layout::MERCHANT_OFFERS),
        (play::PLACE_GHOST_RECIPE.0, layout::GHOST_RECIPE),
        (play::PLAYER_CHAT.0, layout::PLAYER_CHAT),
        (play::PLAYER_COMBAT_KILL.0, &[Var, Nbt]),
        (play::RECIPE_BOOK_ADD.0, layout::RECIPE_BOOK_ADD),
        (play::REMOVE_MOB_EFFECT.0, &[Var, Exact(&ids::EFFECT)]),
        (play::SERVER_DATA.0, &[Nbt]),
        (play::SET_ACTION_BAR_TEXT.0, &[Nbt]),
        (play::SET_CURSOR_ITEM.0, &[Stack]),
        (play::SET_OBJECTIVE.0, layout::OBJECTIVE),
        (play::SET_PLAYER_INVENTORY.0, &[Var, Stack]),
        (play::SET_SCORE.0, layout::SCORE),
        (play::SET_SUBTITLE_TEXT.0, &[Nbt]),
        (play::SET_TITLE_TEXT.0, &[Nbt]),
        (play::SHOW_DIALOG.0, &[Holder(&Nbt)]),
        (play::SOUND.0, &[Sound]),
        (play::SOUND_ENTITY.0, &[Sound]),
        (play::SYSTEM_CHAT.0, &[Nbt]),
        (play::TAB_LIST.0, &[Nbt, Nbt]),
        (play::TAG_QUERY.0, &[Var, Nbt]),
        (play::UPDATE_MOB_EFFECT.0, &[Var, Exact(&ids::EFFECT)]),
        (play::UPDATE_RECIPES.0, layout::UPDATE_RECIPES),
    ];
    TABLE
        .iter()
        .find(|(of, _)| *of == id)
        .map(|(_, kinds)| *kinds)
}

/// A motion, which is a single zero byte if there is none.
fn motion(walk: &mut Walk) -> Read {
    const HAS_MORE: u8 = 4;
    let first = walk.array::<1>()?[0];
    walk.out.push(first);
    if first != 0 {
        walk.copy(5)?;
        if first & HAS_MORE != 0 {
            walk.copy_var()?;
        }
    }
    Some(())
}

/// Turns the motion that is added to the player into an explosion far below without sound.
fn push(walk: &mut Walk) -> Read {
    const BOTTOM: f64 = -30_000_000.0;
    walk.var()?;
    let motion = read_motion(walk)?;
    for coordinate in [0.0, BOTTOM, 0.0] {
        walk.out.extend_from_slice(&f64::to_be_bytes(coordinate));
    }
    // Neither a radius nor blocks.
    walk.out.extend_from_slice(&[0; 8]);
    walk.out.push(1);
    for value in motion {
        walk.out.extend_from_slice(&value.to_be_bytes());
    }
    put_no_effects(walk, true, true);
    walk.put_var(0);
    walk.out.push(0);
    Some(())
}

/// The particle and the sound that 26.3 needs in every explosion.
fn put_no_effects(walk: &mut Walk, particle: bool, sound: bool) {
    if particle {
        walk.put_var(ids::UNSEEN_PARTICLE);
    }
    if sound {
        walk.put_no_sound();
    }
}

fn read_motion(walk: &mut Walk) -> Read<[f64; 3]> {
    const HAS_MORE: u64 = 4;
    let first = walk.array::<1>()?[0];
    if first == 0 {
        return Some([0.0; 3]);
    }
    let middle = walk.array::<1>()?[0];
    let last = u32::from_be_bytes(walk.array()?);
    let bits = u64::from(last) << 16 | u64::from(middle) << 8 | u64::from(first);
    let mut scale = bits & 3;
    if bits & HAS_MORE != 0 {
        scale |= u64::from(walk.var()? as u32) << 2;
    }
    let part = |shift: u32| {
        let value = (bits >> shift & 0x7FFF).min(32766) as f64;
        value.mul_add(2.0 / 32766.0, -1.0) * scale as f64
    };
    Some([part(3), part(18), part(33)])
}

fn explosion(walk: &mut Walk) -> Read {
    walk.copy(24 + 8)?;
    // The push comes in a packet of its own.
    walk.out.push(0);
    if walk.flag()? {
        walk.copy_as(Particle)?;
    } else {
        put_no_effects(walk, true, false);
    }
    let has_sound = walk.flag()?;
    if has_sound {
        walk.copy_as(Sound)?;
    } else {
        put_no_effects(walk, false, true);
    }
    walk.copy_as(layout::EXPLOSION_BLOCKS)?;
    walk.out.push(u8::from(has_sound));
    Some(())
}

fn level_event(walk: &mut Walk) -> Read {
    const ZOMBIE_TO_DROWNED: i32 = 1040;
    const HUSK_TO_ZOMBIE: i32 = 1041;
    const POINTED_DRIPSTONE_LAND: i32 = 1045;
    const ICICLE_LAND: i32 = 1055;
    const ZOMBIE_TO_FROSTBITE: i32 = 1056;
    const FROSTBITE_TO_ZOMBIE: i32 = 1057;
    const DROWNED_TO_ZOMBIE: i32 = 1058;
    /// These have a block state as their value.
    const OF_BLOCKS: [i32; 3] = [2001, 2014, 3008];

    let event = i32::from_be_bytes(walk.array()?);
    let old = match event {
        ICICLE_LAND => POINTED_DRIPSTONE_LAND,
        ZOMBIE_TO_FROSTBITE => ZOMBIE_TO_DROWNED,
        FROSTBITE_TO_ZOMBIE | DROWNED_TO_ZOMBIE => HUSK_TO_ZOMBIE,
        _ => event,
    };
    walk.out.extend_from_slice(&old.to_be_bytes());
    walk.copy(8)?;
    let mut value = i32::from_be_bytes(walk.array()?);
    if OF_BLOCKS.contains(&event) {
        value = ids::old_state(value);
    }
    walk.out.extend_from_slice(&value.to_be_bytes());
    Some(())
}

/// Where the player is, with the seed for the look of the biomes and the flag of the debug world.
fn spawn_info(walk: &mut Walk) -> Read {
    walk.all(&[Var, Str])?;
    walk.out.extend_from_slice(&[0; 8]);
    walk.copy(2)?;
    walk.out.push(0);
    Some(())
}

fn transfer(walk: &mut Walk) -> Read {
    walk.all(&[Str, Var])?;
    walk.input = &[];
    Some(())
}

fn advancements(walk: &mut Walk) -> Read {
    walk.copy_flag()?;
    for _ in 0..walk.copy_var()? {
        walk.all(&[Str, Opt(&Str)])?;
        if walk.copy_flag()? {
            walk.all(layout::ADVANCEMENT_DISPLAY)?;
            let flags = i32::from_be_bytes(walk.array()?);
            walk.out.extend_from_slice(&flags.to_be_bytes());
            if flags & HAS_BACKGROUND != 0 {
                walk.copy_as(Str)?;
            }
        }
        walk.all(&[List(&List(&Str)), BOOL, FLOAT, FLOAT])?;
    }
    Some(())
}

/// The tags of each registry. Those of 26.3 that are gone stay empty.
fn tags(walk: &mut Walk) -> Read {
    const GONE: [&str; 2] = [
        "minecraft:freeze_immune_entity_types",
        "minecraft:ignores_poison_and_regen",
    ];
    let count = walk.var()?;
    let start = walk.out.len();
    let mut registries = 0;
    for _ in 0..count {
        let registry = walk.str()?;
        if LATER_REGISTRIES.contains(&registry) {
            let end = walk.out.len();
            walk.copy_as(List(&Seq(&[Str, List(&Var)])))?;
            walk.out.truncate(end);
            continue;
        }
        registries += 1;
        walk.put_str(registry);
        let ids = match registry {
            "minecraft:block" => Some(&ids::BLOCK),
            "minecraft:item" => Some(&ids::ITEM),
            "minecraft:entity_type" => Some(&ids::ENTITY),
            "minecraft:potion" => Some(&ids::POTION),
            _ => None,
        };
        let is_entity = registry == "minecraft:entity_type";
        let gone: &[&str] = if is_entity { &GONE } else { &[] };
        let count = walk.var()?;
        walk.put_var(count.checked_add(gone.len() as i32)?);
        for _ in 0..count {
            let name = walk.str()?;
            walk.put_str(name);
            let count = walk.var()?;
            if registry == "minecraft:fluid" {
                walk.listed(count, 0, |_, id| ids::old_fluids(id))?;
            } else {
                walk.listed(count, 0, |walk, id| {
                    ids.map_or(Some(id), |ids| walk.change_exact(ids, id))
                })?;
            }
        }
        for name in gone {
            walk.put_str(name);
            walk.put_var(0);
        }
    }
    let tags = walk.out.split_off(start);
    walk.put_var(registries);
    walk.out.extend(tags);
    Some(())
}

/// A chunk: its sections, whose length can change, and its block entities.
fn chunk(walk: &mut Walk) -> Read {
    walk.copy(8)?;
    walk.copy_as(List(&Seq(&[Var, List(&Raw(8))])))?;
    sections(walk, |section| {
        section.copy(4)?;
        states(section)?;
        biomes(section)
    })?;
    walk.copy_as(List(&Seq(&[Raw(3), Var, Nbt])))
}

/// The sections of a chunk, after the length of all together.
fn sections(walk: &mut Walk, change: impl Fn(&mut Walk) -> Read) -> Read {
    let length = usize::try_from(walk.var()?).ok()?;
    let mut sections = Walk::new(walk.take(length)?, true);
    while !sections.input.is_empty() {
        change(&mut sections)?;
    }
    walk.put_var(i32::try_from(sections.out.len()).ok()?);
    walk.out.extend_from_slice(&sections.out);
    Some(())
}

/// The biomes of a section, which are those of the blocks now and were those of cubes with an
/// edge of four before.
fn biomes(walk: &mut Walk) -> Read {
    let biomes = Palette::read(walk, DIRECT_BIOME_BITS)?;
    let mut palette = Vec::new();
    let mut cells = [0; CELLS];
    for (cell, index) in cells.iter_mut().enumerate() {
        let (x, z, y) = (cell % 4, cell / 4 % 4, cell / 16);
        // The block in the middle.
        let biome = biomes.get(((y * 4 + 2) * 16 + z * 4 + 2) * 16 + x * 4 + 2)?;
        *index = palette
            .iter()
            .position(|known| *known == biome)
            .unwrap_or_else(|| {
                // More than eight do not happen in so little space.
                if palette.len() == MAX_BIOMES {
                    return 0;
                }
                palette.push(biome);
                palette.len() - 1
            });
    }
    let bits = palette.len().next_power_of_two().trailing_zeros();
    walk.out.push(bits as u8);
    if bits == 0 {
        walk.put_var(palette[0]);
        return Some(());
    }
    walk.put_var(palette.len() as i32);
    for biome in palette {
        walk.put_var(biome);
    }
    let in_long = 64 / bits as usize;
    for cells in cells.chunks(in_long) {
        let mut indices = 0u64;
        for (at, index) in cells.iter().enumerate() {
            indices |= (*index as u64) << (at * bits as usize);
        }
        walk.out.extend_from_slice(&indices.to_be_bytes());
    }
    Some(())
}

/// The values of the blocks of a section.
struct Palette<'a> {
    bits: usize,
    /// Empty if the values are not in a palette.
    values: Vec<i32>,
    indices: &'a [u8],
}

impl<'a> Palette<'a> {
    /// From `direct` bits on there are no values apart.
    fn read(walk: &mut Walk<'a>, direct: usize) -> Read<Self> {
        let bits = usize::from(walk.array::<1>()?[0]);
        if bits > 32 {
            return None;
        }
        let mut values = Vec::new();
        if bits == 0 {
            values.push(walk.var()?);
        } else if bits < direct {
            for _ in 0..walk.var()? {
                values.push(walk.var()?);
            }
        }
        let longs = 64usize
            .checked_div(bits)
            .map_or(0, |in_long| SECTION.div_ceil(in_long));
        Some(Self {
            bits,
            values,
            indices: walk.take(longs * 8)?,
        })
    }

    fn get(&self, block: usize) -> Option<i32> {
        if self.bits == 0 {
            return self.values.first().copied();
        }
        let in_long = 64 / self.bits;
        let long = self.indices.get(block / in_long * 8..)?.first_chunk()?;
        let index = u64::from_be_bytes(*long) >> (block % in_long * self.bits);
        let index = (index & ((1 << self.bits) - 1)) as usize;
        if self.values.is_empty() {
            return i32::try_from(index).ok();
        }
        self.values.get(index).copied()
    }
}

/// The states of a section. From [`DIRECT_STATE_BITS`] on they are not in a palette.
fn states(walk: &mut Walk) -> Read {
    let bits = walk.array::<1>()?[0];
    walk.out.push(bits);
    if bits == 0 {
        return walk.copy_as(State);
    }
    if bits > 32 {
        return None;
    }
    let bits = usize::from(bits);
    let in_long = 64 / bits;
    let longs = SECTION.div_ceil(in_long);
    if bits < DIRECT_STATE_BITS {
        for _ in 0..walk.copy_var()? {
            walk.copy_as(State)?;
        }
        return walk.copy(longs * 8);
    }
    let mask = (1u64 << bits) - 1;
    for _ in 0..longs {
        let long = u64::from_be_bytes(walk.array()?);
        let changed = (0..in_long).fold(0, |changed, at| {
            let state = (long >> (at * bits) & mask) as i32;
            changed | (ids::old_state(state) as u64) << (at * bits)
        });
        walk.out.extend_from_slice(&changed.to_be_bytes());
    }
    Some(())
}
