//! Copies a packet value by value and changes what is different in the other version.

use pumpkin_data::{
    Block,
    item::Item,
    particle::{Particle, ParticleField},
    potion::Potion,
};
use pumpkin_util::translation::{Locale, get_translation};

use crate::{ids, layout};

/// Nested items, components and recipes. Each level copies what is in it once more.
const MAX_DEPTH: u32 = 64;
/// The same in a packet of a client. The server itself takes 16 nested items.
const MAX_CLIENT_DEPTH: u32 = 24;
/// Nested tags, as many as vanilla reads.
const MAX_TAG_DEPTH: u32 = 512;
/// The components of an item in a packet of a client, as many as the server itself takes.
const MAX_CLIENT_COMPONENTS: usize = 256;
/// The replaced item in the custom data of its replacement.
const MARKER: &str = "phynix:item";
/// The same for the potion in an item.
const POTION_MARKER: &str = "phynix:potion";
/// Before the item in the [`MARKER`] when the replacement was named after it.
const NAMED: &str = "+";
/// The sound of 26.3 that is none.
const NO_SOUND: &str = "minecraft:intentionally_empty";

/// How a value lies in a packet of the current version.
#[derive(Clone, Copy)]
pub enum Kind {
    Bytes(usize),
    /// A `VarInt` or `VarLong`.
    Var,
    Str,
    Nbt,
    /// One id of a registry, of the replacement where 26.3 does not have the entry.
    Id(&'static Registry),
    /// An id that nothing can stand for: the part of the packet around it is left out.
    Exact(&'static Registry),
    State,
    /// A tag or a list of ids.
    Set(&'static Registry),
    /// A set of items that must not be empty.
    Ingredient,
    /// The same with ids that are equal in both versions.
    SameSet,
    /// A flag and the first value if it is set, else the second.
    Either(&'static Self, &'static Self),
    /// An id or, with a zero before it, the value itself.
    Holder(&'static Self),
    Sound,
    /// Optional, but 26.3 has [`NO_SOUND`] for none.
    LaterOptionalSound,
    /// Only in the current version, with the value for packets of 26.3.
    Later(&'static Self, &'static [u8]),
    Stack,
    /// A stack with the length before each component, as clients send it.
    LongStack,
    Template,
    /// The type of a component and its value.
    Component,
    Particle,
    Opt(&'static Self),
    List(&'static Self),
    Seq(&'static [Self]),
    /// A number and the value that belongs to it.
    Choice(&'static [Self]),
    Ref(&'static Self),
}

pub type Registry = std::sync::LazyLock<ids::Ids>;

/// `None` when the packet is not what the layout says.
pub type Read<T = ()> = Option<T>;

pub struct Walk<'a> {
    pub input: &'a [u8],
    pub out: Vec<u8>,
    /// From the current version to 26.3, else the other way.
    pub old: bool,
    /// Something had no counterpart since this was last reset.
    pub missing: bool,
    depth: u32,
    tag_depth: u32,
}

impl<'a> Walk<'a> {
    pub fn new(input: &'a [u8], old: bool) -> Self {
        Self {
            input,
            out: Vec::with_capacity(input.len() + 16),
            old,
            missing: false,
            depth: 0,
            tag_depth: 0,
        }
    }

    pub fn take(&mut self, count: usize) -> Read<&'a [u8]> {
        let (taken, rest) = self.input.split_at_checked(count)?;
        self.input = rest;
        Some(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Read<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn copy(&mut self, count: usize) -> Read {
        let taken = self.take(count)?;
        self.out.extend_from_slice(taken);
        Some(())
    }

    /// The rest as it is.
    pub fn finish(mut self) -> Vec<u8> {
        self.out.extend_from_slice(self.input);
        self.out
    }

    pub fn long_var(&mut self) -> Read<u64> {
        let mut value = 0;
        for shift in (0..70).step_by(7) {
            let byte = self.array::<1>()?[0];
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    pub fn var(&mut self) -> Read<i32> {
        Some(self.long_var()? as i32)
    }

    pub fn put_long_var(&mut self, mut value: u64) {
        while value > 0x7F {
            self.out.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.out.push(value as u8);
    }

    pub fn put_var(&mut self, value: i32) {
        self.put_long_var(u64::from(value as u32));
    }

    pub fn copy_var(&mut self) -> Read<i32> {
        let value = self.long_var()?;
        self.put_long_var(value);
        Some(value as i32)
    }

    /// The number of the elements that follow, each at least a byte or nothing at all.
    fn count(&mut self) -> Read<usize> {
        usize::try_from(self.var()?).ok()
    }

    pub fn str(&mut self) -> Read<&'a str> {
        let length = self.count()?;
        str::from_utf8(self.take(length)?).ok()
    }

    pub fn put_str(&mut self, text: &str) {
        self.put_var(text.len() as i32);
        self.out.extend_from_slice(text.as_bytes());
    }

    pub fn flag(&mut self) -> Read<bool> {
        Some(self.array::<1>()?[0] != 0)
    }

    pub fn copy_flag(&mut self) -> Read<bool> {
        let flag = self.flag()?;
        self.out.push(u8::from(flag));
        Some(flag)
    }

    fn id(&mut self, id: Option<i32>) {
        self.missing |= id.is_none();
        self.put_var(id.unwrap_or(0));
    }

    fn change_id(&self, registry: &Registry, id: i32) -> Option<i32> {
        if self.old {
            registry.old(id)
        } else {
            registry.current(id)
        }
    }

    pub fn change_exact(&self, registry: &Registry, id: i32) -> Option<i32> {
        if self.old {
            registry.exact(id)
        } else {
            registry.current(id)
        }
    }

    /// Runs `part` one level deeper.
    fn deeper<T>(&mut self, part: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        let most = if self.old {
            MAX_DEPTH
        } else {
            MAX_CLIENT_DEPTH
        };
        if self.depth == most {
            return None;
        }
        self.depth += 1;
        let result = part(self);
        self.depth -= 1;
        result
    }

    /// The same for what is in a tag.
    fn in_tag(&mut self, part: impl FnOnce(&mut Self) -> Read) -> Read {
        if self.tag_depth == MAX_TAG_DEPTH {
            return None;
        }
        self.tag_depth += 1;
        let result = part(self);
        self.tag_depth -= 1;
        result
    }

    /// Runs `part`. `false`, and nothing written, if something of it is missing.
    pub fn whole(&mut self, part: impl FnOnce(&mut Self) -> Read) -> Read<bool> {
        let (start, before) = (self.out.len(), self.missing);
        self.missing = false;
        part(self)?;
        let whole = !self.missing;
        if !whole {
            self.out.truncate(start);
        }
        self.missing = before;
        Some(whole)
    }

    /// Runs `part`, which returns the number of what it wrote, and puts that before it.
    fn counted(&mut self, part: impl FnOnce(&mut Self) -> Read<usize>) -> Read {
        let before = std::mem::take(&mut self.out);
        let count = part(self)?;
        let written = std::mem::replace(&mut self.out, before);
        self.put_var(i32::try_from(count).ok()?);
        self.out.extend_from_slice(&written);
        Some(())
    }

    /// The elements of a list that can be shown.
    fn elements(&mut self, count: usize, kind: Kind) -> Read<usize> {
        let mut kept = 0;
        for _ in 0..count {
            kept += usize::from(self.whole(|walk| walk.copy_as(kind))?);
        }
        Some(kept)
    }

    pub fn all(&mut self, kinds: &[Kind]) -> Read {
        kinds.iter().try_for_each(|kind| self.copy_as(*kind))
    }

    pub fn copy_as(&mut self, kind: Kind) -> Read {
        match kind {
            Kind::Bytes(count) => self.copy(count),
            Kind::Var => self.copy_var().map(drop),
            Kind::Str => {
                let text = self.str()?;
                self.put_str(text);
                Some(())
            }
            Kind::Nbt => self.nbt(),
            Kind::Id(registry) => {
                let id = self.var()?;
                self.id(self.change_id(registry, id));
                Some(())
            }
            Kind::Exact(registry) => {
                let id = self.var()?;
                self.id(self.change_exact(registry, id));
                Some(())
            }
            Kind::State => {
                let state = self.var()?;
                self.put_var(ids::old_state(state));
                Some(())
            }
            Kind::Set(registry) => self.set(|walk, id| walk.change_exact(registry, id)),
            Kind::Ingredient => self.ingredient(),
            Kind::SameSet => self.set(|_, id| Some(id)),
            Kind::Either(first, second) => {
                let kind = if self.copy_flag()? { first } else { second };
                self.copy_as(*kind)
            }
            Kind::Holder(direct) => {
                if self.copy_var()? == 0 {
                    self.copy_as(*direct)?;
                }
                Some(())
            }
            Kind::Sound => self.sound(),
            Kind::LaterOptionalSound => self.later_optional_sound(),
            Kind::Later(kind, default) => {
                if self.old {
                    let start = self.out.len();
                    self.copy_as(*kind)?;
                    self.out.truncate(start);
                } else {
                    self.out.extend_from_slice(default);
                }
                Some(())
            }
            Kind::Stack => self.deeper(|walk| walk.stack(false)),
            Kind::LongStack => self.deeper(|walk| walk.stack(true)),
            Kind::Template => self.deeper(|walk| {
                let item = walk.var()?;
                let count = walk.var()?;
                let (item, components) = walk.item(item, false)?;
                walk.put_var(item);
                walk.put_var(count);
                walk.out.extend_from_slice(&components);
                Some(())
            }),
            Kind::Component => self.deeper(|walk| {
                match walk.component(false)? {
                    Some((id, value)) => walk.put_component(id, &value, false),
                    None => walk.missing = true,
                }
                Some(())
            }),
            Kind::Particle => self.particle(),
            Kind::Opt(kind) => {
                if self.flag()? {
                    let start = self.out.len();
                    self.out.push(1);
                    if !self.whole(|walk| walk.copy_as(*kind))? {
                        self.out.truncate(start);
                        self.out.push(0);
                    }
                } else {
                    self.out.push(0);
                }
                Some(())
            }
            Kind::List(kind) => {
                let count = self.count()?;
                self.counted(|walk| walk.elements(count, *kind))
            }
            Kind::Seq(kinds) => self.all(kinds),
            Kind::Choice(kinds) => {
                let choice = self.copy_var()?;
                let kind = *kinds.get(usize::try_from(choice).ok()?)?;
                self.deeper(|walk| walk.copy_as(kind))
            }
            Kind::Ref(kind) => self.deeper(|walk| walk.copy_as(*kind)),
        }
    }

    /// If a client knows none of the items, one that a player never has takes their place.
    fn ingredient(&mut self) -> Read {
        let start = self.out.len();
        self.copy_as(Kind::Set(&ids::ITEM))?;
        if self.out[start..] == [1] {
            self.out.truncate(start);
            self.put_var(2);
            self.put_var(self.change_id(&ids::ITEM, Item::BARRIER.id.into())?);
        }
        Some(())
    }

    fn set(&mut self, change: impl Fn(&Self, i32) -> Option<i32>) -> Read {
        let Some(count) = self.var()?.checked_sub(1).filter(|count| *count >= 0) else {
            self.out.push(0);
            return self.copy_as(Kind::Str);
        };
        self.listed(count, 1, change)
    }

    /// `count` ids without the ones that have no counterpart, after their number plus `more`.
    pub fn listed<T: IntoIterator<Item = i32>>(
        &mut self,
        count: i32,
        more: i32,
        change: impl Fn(&Self, i32) -> T,
    ) -> Read {
        let mut kept = Vec::new();
        for _ in 0..count {
            let id = self.var()?;
            kept.extend(change(self, id));
        }
        self.put_var(i32::try_from(kept.len()).ok()? + more);
        for id in kept {
            self.put_var(id);
        }
        Some(())
    }

    /// Always with the name: the sounds are the ones with an own order in each version.
    fn sound(&mut self) -> Read {
        let id = self.var()?;
        let (name, range) = if id == 0 {
            let name = self.str()?;
            let range = self
                .flag()?
                .then(|| self.array::<4>())
                .map_or(Some(None), |range| range.map(Some))?;
            (name, range)
        } else if self.old {
            (ids::sound_name(id - 1)?, None)
        } else {
            // A client has no item with a sound that the server did not send by name.
            self.missing = true;
            (NO_SOUND, None)
        };
        self.put_sound(name, range);
        Some(())
    }

    pub fn put_no_sound(&mut self) {
        self.put_sound(NO_SOUND, None);
    }

    fn put_sound(&mut self, name: &str, range: Option<[u8; 4]>) {
        self.out.push(0);
        let name = if self.old { ids::old_sound(name) } else { name };
        self.put_str(name);
        self.out.push(u8::from(range.is_some()));
        self.out.extend(range.into_iter().flatten());
    }

    fn later_optional_sound(&mut self) -> Read {
        if !self.old {
            let start = self.out.len();
            self.out.push(1);
            self.sound()?;
            let mut without = Self::new(&[], false);
            without.put_sound(NO_SOUND, None);
            if self.out[start + 1..] == without.out {
                self.out.truncate(start);
                self.out.push(0);
            }
        } else if self.flag()? {
            self.sound()?;
        } else {
            self.put_sound(NO_SOUND, None);
        }
        Some(())
    }

    fn particle(&mut self) -> Read {
        let id = self.var()?;
        let changed = self.change_id(&ids::PARTICLE, id);
        self.id(changed);
        let particle =
            Particle::from_id(u16::try_from(if self.old { id } else { changed? }).ok()?)?;
        // 26.3 has these two without options.
        if matches!(particle, Particle::CurrentDown | Particle::BubbleColumnUp) {
            return self.copy_as(Kind::Later(&layout::FLOAT, &[0; 4]));
        }
        for field in particle.option_fields() {
            self.copy_as(match field {
                ParticleField::BlockState => Kind::State,
                ParticleField::Float | ParticleField::Int => layout::FLOAT,
                ParticleField::ItemStack => Kind::Template,
                ParticleField::PositionSource => layout::POSITION_SOURCE,
                ParticleField::VarInt => Kind::Var,
                ParticleField::Vec3 => layout::VEC3,
            })?;
        }
        Some(())
    }

    /// The current id of a component and its changed value; `None` for one that cannot stay.
    fn component(&mut self, long: bool) -> Read<Option<(i32, Vec<u8>)>> {
        let id = self.var()?;
        let id = if self.old {
            id
        } else {
            ids::COMPONENT.current(id)?
        };
        let kind = layout::component(id)?;
        let end = if long {
            let length = self.count()?;
            Some(self.input.len().checked_sub(length)?)
        } else {
            None
        };
        let before = std::mem::take(&mut self.out);
        let whole = self.whole(|walk| walk.copy_as(kind))?;
        let value = std::mem::replace(&mut self.out, before);
        if end.is_some_and(|end| end != self.input.len()) {
            return None;
        }
        let has_id = !self.old || ids::COMPONENT.exact(id).is_some();
        Some((whole && has_id).then_some((id, value)))
    }

    fn put_component(&mut self, id: i32, value: &[u8], long: bool) {
        let id = if self.old {
            ids::COMPONENT.exact(id)
        } else {
            Some(id)
        };
        self.id(id);
        if long {
            self.put_var(value.len() as i32);
        }
        self.out.extend_from_slice(value);
    }

    fn stack(&mut self, long: bool) -> Read {
        let count = self.var()?;
        if count <= 0 {
            self.put_var(0);
            return Some(());
        }
        let item = self.var()?;
        let (item, components) = self.item(item, long)?;
        self.put_var(count);
        self.put_var(item);
        self.out.extend_from_slice(&components);
        Some(())
    }

    /// The item in the other version and its components. A replacement carries the item it stands
    /// for, so that a player in creative mode does not turn one into the other.
    fn item(&mut self, item: i32, long: bool) -> Read<(i32, Vec<u8>)> {
        let mut changed = self.change_id(&ids::ITEM, item)?;
        let (added, removed) = (self.count()?, self.count()?);
        if !self.old && added.max(removed) > MAX_CLIENT_COMPONENTS {
            return None;
        }
        let mut components = Vec::new();
        let mut potion = None;
        for _ in 0..added {
            let before = self.input;
            let component = self.component(long)?;
            if self.old && matches!(component, Some((layout::POTION_CONTENTS, _))) {
                potion = later_potion(before);
            }
            components.extend(component);
        }
        let mut gone = Vec::new();
        for _ in 0..removed {
            let id = self.var()?;
            gone.extend(self.change_exact(&ids::COMPONENT, id));
        }
        if self.old && ids::ITEM.exact(item).is_none() {
            mark(item, &mut components)?;
        } else if !self.old
            && let Some(original) = unmark(&mut components)?
        {
            changed = original;
        }
        if let Some(potion) = potion {
            put_note(&mut components, POTION_MARKER, potion);
        }

        let before = std::mem::take(&mut self.out);
        self.put_var(i32::try_from(components.len()).ok()?);
        self.put_var(i32::try_from(gone.len()).ok()?);
        for (id, value) in &components {
            self.put_component(*id, value, long);
        }
        for id in gone {
            self.put_var(id);
        }
        Some((changed, std::mem::replace(&mut self.out, before)))
    }

    /// The items and components of a click, which come as hashes.
    pub fn hashed_stack(&mut self) -> Read {
        if !self.copy_flag()? {
            return Some(());
        }
        self.copy_as(Kind::Id(&ids::ITEM))?;
        self.copy_var()?;
        for hash in [4, 0] {
            for _ in 0..self.copy_var()? {
                self.copy_as(Kind::Exact(&ids::COMPONENT))?;
                self.copy(hash)?;
            }
        }
        Some(())
    }

    /// A tag without a name, or the zero byte for none.
    fn nbt(&mut self) -> Read {
        let kind = self.array::<1>()?[0];
        self.out.push(kind);
        if kind == nbt::END {
            Some(())
        } else {
            self.tag(kind, "")
        }
    }

    /// The value of a tag that is called `key`.
    fn tag(&mut self, kind: u8, key: &str) -> Read {
        match kind {
            nbt::BYTE => self.copy(1),
            nbt::SHORT => self.copy(2),
            nbt::INT | nbt::FLOAT => self.copy(4),
            nbt::LONG | nbt::DOUBLE => self.copy(8),
            nbt::STRING => {
                let bytes = self.nbt_bytes()?;
                let other = (self.old && key != "text")
                    .then(|| ids::old_name(key, str::from_utf8(bytes).ok()?))
                    .flatten();
                match other {
                    Some(other) => put_nbt_str(&mut self.out, &format!("minecraft:{other}")),
                    None => put_nbt_bytes(&mut self.out, bytes),
                }
                Some(())
            }
            nbt::BYTE_ARRAY | nbt::INT_ARRAY | nbt::LONG_ARRAY => {
                let size = match kind {
                    nbt::BYTE_ARRAY => 1,
                    nbt::INT_ARRAY => 4,
                    _ => 8,
                };
                let count = self.nbt_count()?;
                self.copy(count.checked_mul(size)?)
            }
            nbt::LIST => {
                let kind = self.array::<1>()?[0];
                self.out.push(kind);
                let count = self.nbt_count()?;
                if kind == nbt::END {
                    return Some(());
                }
                self.in_tag(|walk| (0..count).try_for_each(|_| walk.tag(kind, key)))
            }
            nbt::COMPOUND => self.in_tag(Self::compound),
            _ => None,
        }
    }

    fn compound(&mut self) -> Read {
        let mut text = None;
        let mut has_fallback = false;
        loop {
            let start = self.out.len();
            let kind = self.array::<1>()?[0];
            if kind == nbt::END {
                break;
            }
            let name = self.nbt_bytes()?;
            // Only names in plain letters matter. Java writes some others not as UTF-8.
            let key = str::from_utf8(name).unwrap_or_default();
            if self.old && key == "translate" && kind == nbt::STRING {
                let (length, rest) = self.input.split_first_chunk()?;
                text = str::from_utf8(rest.get(..u16::from_be_bytes(*length).into())?).ok();
            }
            has_fallback |= key == "fallback";
            self.out.push(kind);
            put_nbt_bytes(&mut self.out, name);
            self.tag(kind, key)?;
            if self.old && LATER_FIELDS.contains(&key) {
                self.out.truncate(start);
            }
        }
        if self.old
            && !has_fallback
            && let Some(english) = text.filter(|text| is_later_text(text)).and_then(english)
        {
            put_text_field(&mut self.out, "fallback", &english);
        }
        self.out.push(nbt::END);
        Some(())
    }

    fn nbt_bytes(&mut self) -> Read<&'a [u8]> {
        let length = u16::from_be_bytes(self.array()?);
        self.take(length.into())
    }

    fn nbt_count(&mut self) -> Read<usize> {
        let bytes = self.array()?;
        self.out.extend_from_slice(&bytes);
        Some(usize::try_from(i32::from_be_bytes(bytes)).unwrap_or(0))
    }
}

mod nbt {
    pub const END: u8 = 0;
    pub const BYTE: u8 = 1;
    pub const SHORT: u8 = 2;
    pub const INT: u8 = 3;
    pub const LONG: u8 = 4;
    pub const FLOAT: u8 = 5;
    pub const DOUBLE: u8 = 6;
    pub const BYTE_ARRAY: u8 = 7;
    pub const STRING: u8 = 8;
    pub const LIST: u8 = 9;
    pub const COMPOUND: u8 = 10;
    pub const INT_ARRAY: u8 = 11;
    pub const LONG_ARRAY: u8 = 12;
}

/// A component and an environment attribute that 26.3 does not accept.
const LATER_FIELDS: [&str; 2] = [
    "minecraft:dispense_behavior",
    "minecraft:visual/has_sky_occluder",
];

/// Whether 26.3 may have no text for the key. The English one goes along then.
fn is_later_text(key: &str) -> bool {
    const CHANGED: [&str; 5] = [
        "advancements.adventure.what_goes_around",
        "argument.",
        "commands.effect.",
        "commands.function.",
        "jukebox_song.",
    ];
    CHANGED.iter().any(|start| key.starts_with(start))
        || key.ends_with(".freezing")
        || key
            .rsplit_once('.')
            .is_some_and(|(_, name)| ids::is_later(name))
}

fn english(key: &str) -> Option<String> {
    let key = format!("minecraft:{key}").to_lowercase();
    let text = get_translation(&key, Locale::EnUs);
    (text != key).then_some(text)
}

fn put_nbt_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn put_nbt_str(out: &mut Vec<u8>, text: &str) {
    put_nbt_bytes(out, text.as_bytes());
}

fn put_text_field(out: &mut Vec<u8>, key: &str, text: &str) {
    out.push(nbt::STRING);
    put_nbt_str(out, key);
    put_nbt_str(out, text);
}

/// The name of the potion in a component of the current version if 26.3 lacks it.
fn later_potion(component: &[u8]) -> Option<&'static str> {
    let mut walk = Walk::new(component, true);
    walk.var()?;
    if !walk.flag()? {
        return None;
    }
    let id = walk.var()?;
    if ids::POTION.exact(id).is_some() {
        return None;
    }
    Some(Potion::from_id(u8::try_from(id).ok()?)?.name)
}

/// Puts the potion back whose replacement is in `component`.
fn restore_potion(component: &mut Vec<u8>, name: &str) -> Read {
    let id = Potion::from_name(name)?.id.into();
    let mut walk = Walk::new(component, false);
    if walk.flag()? && walk.var()? == ids::POTION.current(ids::POTION.old(id)?)? {
        walk.out.push(1);
        walk.put_var(id);
        *component = walk.finish();
    }
    Some(())
}

/// Writes a text into the custom data of an item.
fn put_note(components: &mut Vec<(i32, Vec<u8>)>, key: &str, text: &str) {
    let mut note = Vec::new();
    put_text_field(&mut note, key, text);
    if let Some((_, data)) = components
        .iter_mut()
        .find(|(id, _)| *id == layout::CUSTOM_DATA)
    {
        data.splice(1..1, note);
    } else {
        let mut data = vec![nbt::COMPOUND];
        data.append(&mut note);
        data.push(nbt::END);
        components.push((layout::CUSTOM_DATA, data));
    }
}

/// Names the replacement after the item and notes the item in it.
fn mark(item: i32, components: &mut Vec<(i32, Vec<u8>)>) -> Read {
    let name = Item::from_id(u16::try_from(item).ok()?)?.registry_key;
    let has_name = components.iter().any(|(id, _)| *id == layout::ITEM_NAME);
    let start = if has_name { "" } else { NAMED };
    put_note(components, MARKER, &format!("{start}{name}"));
    if !has_name {
        let kind = if Block::from_registry_key(name).is_some() {
            "block"
        } else {
            "item"
        };
        let key = format!("{kind}.minecraft.{name}");
        let mut text = vec![nbt::COMPOUND];
        put_text_field(&mut text, "translate", &key);
        if let Some(english) = english(&key) {
            put_text_field(&mut text, "fallback", &english);
        }
        text.push(nbt::END);
        components.push((layout::ITEM_NAME, text));
    }
    Some(())
}

/// Takes the notes out again, puts the potion back and returns the item.
fn unmark(components: &mut Vec<(i32, Vec<u8>)>) -> Read<Option<i32>> {
    let Some(at) = components
        .iter()
        .position(|(id, _)| *id == layout::CUSTOM_DATA)
    else {
        return Some(None);
    };
    let mut walk = Walk::new(&components[at].1, false);
    if walk.array()? != [nbt::COMPOUND] {
        return Some(None);
    }
    let (mut note, mut potion) = (None, None);
    let mut rest = vec![nbt::COMPOUND];
    loop {
        walk.out.clear();
        let kind = walk.array::<1>()?[0];
        if kind == nbt::END {
            break;
        }
        let key = walk.nbt_bytes()?;
        if key == MARKER.as_bytes() && kind == nbt::STRING {
            note = str::from_utf8(walk.nbt_bytes()?).ok();
            continue;
        }
        if key == POTION_MARKER.as_bytes() && kind == nbt::STRING {
            potion = str::from_utf8(walk.nbt_bytes()?).ok().map(str::to_owned);
            continue;
        }
        walk.tag(kind, "")?;
        rest.push(kind);
        put_nbt_bytes(&mut rest, key);
        rest.extend_from_slice(&walk.out);
    }
    let (item, named) = note.map_or((None, false), |note| {
        let name = note.strip_prefix(NAMED);
        let item = Item::from_registry_key(name.unwrap_or(note));
        (item, item.is_some() && name.is_some())
    });
    if item.is_none() && potion.is_none() {
        return Some(None);
    }
    if rest.len() == 1 {
        components.remove(at);
    } else {
        rest.push(nbt::END);
        components[at].1 = rest;
    }
    if named {
        components.retain(|(id, _)| *id != layout::ITEM_NAME);
    }
    if let Some(potion) = potion
        && let Some((_, value)) = components
            .iter_mut()
            .find(|(id, _)| *id == layout::POTION_CONTENTS)
    {
        // Somebody can have written any name.
        let _ = restore_potion(value, &potion);
    }
    Some(item.map(|item| item.id.into()))
}
