use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use pumpkin_nbt::compound::NbtCompound;
use pumpkin_nbt::tag::NbtTag;

use super::ItemStack;
use crate::data_component::DataComponent;
use crate::data_component_impl::{CustomDataImpl, DataComponentImpl, get, read_data};

type Patch = Vec<(DataComponent, Option<Box<dyn DataComponentImpl>>)>;

/// Where the custom data of an item holds the components that this server can't read, so that they
/// are copied, compared and sent around with everything else.
const UNREAD_COMPONENTS: &str = "phynix:unread_components";

/// More names than this are not logged.
const MAX_LOGGED: usize = 100;

thread_local! {
    static KEEP_ASIDE: Cell<bool> = const { Cell::new(false) };
}

/// Runs `write` for a reader that refuses items with components it doesn't know. They stay in the
/// custom data then, where [`read_components`] finds them again.
pub fn keep_unread_aside<T>(write: impl FnOnce() -> T) -> T {
    let outer = KEEP_ASIDE.replace(true);
    let written = write();
    KEEP_ASIDE.set(outer);
    written
}

/// Reads vanilla `DataComponentPatch`. A component that can't be read, and an enchantment that
/// nobody knows, is put aside and written back by [`write_components`].
#[must_use]
pub fn read_components(components: &NbtCompound) -> Patch {
    let mut patch = Patch::with_capacity(components.child_tags.len());
    let mut unread = NbtCompound::new();
    for (name, data) in &components.child_tags {
        read_component(name, data, &mut patch, &mut unread);
    }
    // Something may know now what nobody could read the last time.
    if let Some(NbtTag::Compound(earlier)) =
        update_custom_data(&mut patch, |data| data.child_tags.remove(UNREAD_COMPONENTS))
    {
        for (name, data) in &earlier.child_tags {
            let id = DataComponent::try_from_name(name.strip_prefix('!').unwrap_or(name));
            let is_replaced = id.is_some_and(|id| patch.iter().any(|(known, _)| *known == id));
            if is_replaced && !id.is_some_and(is_enchantments) {
                continue;
            }
            read_component(name, data, &mut patch, &mut unread);
        }
    }
    if !unread.is_empty() {
        update_custom_data(&mut patch, |data| {
            data.put_compound(UNREAD_COMPONENTS, unread);
        });
    }
    patch
}

impl ItemStack {
    fn unread_components(&self) -> Option<&NbtCompound> {
        self.get_data_component::<CustomDataImpl>()?
            .data
            .get_compound(UNREAD_COMPONENTS)
    }

    /// Whether it has enchantments that nobody here knows.
    #[must_use]
    pub fn has_unread_enchantments(&self) -> bool {
        self.unread_components().is_some_and(|unread| {
            [
                DataComponent::Enchantments,
                DataComponent::StoredEnchantments,
            ]
            .iter()
            .any(|id| unread.has(id.to_name()))
        })
    }

    /// The custom data without what [`read_components`] put aside.
    #[must_use]
    pub fn raw_custom_data(&self) -> Option<NbtCompound> {
        let mut data = self.get_data_component::<CustomDataImpl>()?.data.clone();
        let had_unread = data.child_tags.remove(UNREAD_COMPONENTS).is_some();
        (!had_unread || !data.is_empty()).then_some(data)
    }

    /// Replaces [`Self::raw_custom_data`].
    pub fn set_raw_custom_data(&mut self, mut data: NbtCompound) {
        data.child_tags.remove(UNREAD_COMPONENTS);
        if let Some(unread) = self.unread_components() {
            data.put_compound(UNREAD_COMPONENTS, unread.clone());
        }
        self.set_data_component(CustomDataImpl { data });
    }

    /// A client can call anything unread. What this server can read shows up as the real component,
    /// so that nobody hides it from checks.
    #[must_use]
    pub fn with_hidden_components_shown(self) -> Self {
        fn hides_any(tag: &NbtTag) -> bool {
            match tag {
                NbtTag::Compound(compound) => {
                    compound.has(UNREAD_COMPONENTS) || compound.child_tags.values().any(hides_any)
                }
                NbtTag::List(list) => list.iter().any(hides_any),
                _ => false,
            }
        }
        self.to_nbt_without_unread()
            .filter(|nbt| nbt.child_tags.values().any(hides_any))
            .and_then(|nbt| Self::read_item_stack(&nbt))
            .unwrap_or(self)
    }
}

const fn is_enchantments(id: DataComponent) -> bool {
    matches!(
        id,
        DataComponent::Enchantments | DataComponent::StoredEnchantments
    )
}

fn read_component(name: &str, data: &NbtTag, patch: &mut Patch, unread: &mut NbtCompound) {
    let removed = name.strip_prefix('!');
    let id = DataComponent::try_from_name(removed.unwrap_or(name));
    if id.is_some_and(|id| !id.is_persistent()) {
        return;
    }
    let value = match (id, removed) {
        (Some(id), Some(_)) => Some((id, None)),
        (Some(id), None) => read_data(id, data).map(|value| (id, Some(value))),
        (None, _) => None,
    };
    if let Some(value) = value {
        patch.push(value);
        return;
    }
    if let Some(id) = id.filter(|id| is_enchantments(*id))
        && let Some(levels) = data.extract_compound()
    {
        read_enchantments(id, levels, patch, unread);
        return;
    }
    log_unread(name);
    unread.put(name, data.clone());
}

/// Keeps the enchantments that are known in use, and only puts the others aside.
fn read_enchantments(
    id: DataComponent,
    levels: &NbtCompound,
    patch: &mut Patch,
    unread: &mut NbtCompound,
) {
    let levels = levels.get_compound("levels").unwrap_or(levels);
    let mut known = NbtCompound::new();
    let mut unknown = match unread.child_tags.remove(id.to_name()) {
        Some(NbtTag::Compound(unknown)) => unknown,
        _ => NbtCompound::new(),
    };
    let present = patch.iter().position(|(present, _)| *present == id);
    if let Some((_, value)) = present.map(|index| &patch[index]) {
        // The enchantments were taken off the item since.
        let Some(value) = value else {
            return;
        };
        if let NbtTag::Compound(present) = value.write_data() {
            known = present;
        }
    }
    for (name, level) in &levels.child_tags {
        let mut single = NbtCompound::new();
        single.put(name, level.clone());
        if read_data(id, &NbtTag::Compound(single)).is_none() {
            log_unread(name);
            unknown.put(name, level.clone());
        } else if !known.has(name) {
            known.put(name, level.clone());
        }
    }
    if !unknown.is_empty() {
        unread.put_compound(id.to_name(), unknown);
    }
    if known.is_empty() && present.is_none() {
        return;
    }
    let known = read_data(id, &NbtTag::Compound(known));
    match present {
        Some(index) => patch[index].1 = known,
        None => patch.push((id, known)),
    }
}

/// Changes the custom data, and removes it if nothing is left.
fn update_custom_data<T>(patch: &mut Patch, change: impl FnOnce(&mut NbtCompound) -> T) -> T {
    let index = patch
        .iter()
        .position(|(id, _)| *id == DataComponent::CustomData);
    let mut data = index
        .and_then(|index| patch[index].1.as_deref())
        .map(|value| get::<CustomDataImpl>(value).data.clone())
        .unwrap_or_default();
    let was_empty = data.is_empty();
    let result = change(&mut data);
    if data.is_empty() {
        if let Some(index) = index.filter(|_| !was_empty) {
            patch.remove(index);
        }
        return result;
    }
    let value = Some(CustomDataImpl { data }.to_dyn());
    match index {
        Some(index) => patch[index].1 = value,
        None => patch.push((DataComponent::CustomData, value)),
    }
    result
}

/// Writes vanilla `DataComponentPatch`, with what [`read_components`] put aside in its old place.
#[must_use]
pub fn write_components(
    patch: &[(DataComponent, Option<Box<dyn DataComponentImpl>>)],
) -> NbtCompound {
    let mut components = NbtCompound::new();
    let mut unread = None;
    for (id, value) in patch {
        if !id.is_persistent() {
            continue;
        }
        let Some(value) = value else {
            components.put(&format!("!{}", id.to_name()), NbtCompound::new());
            continue;
        };
        let mut data = value.write_data();
        if *id == DataComponent::CustomData
            && !KEEP_ASIDE.get()
            && let NbtTag::Compound(custom) = &mut data
            && let Some(NbtTag::Compound(aside)) = custom.child_tags.remove(UNREAD_COMPONENTS)
        {
            unread = Some(aside);
            if custom.is_empty() {
                continue;
            }
        }
        components.put(id.to_name(), data);
    }
    for (name, data) in unread.into_iter().flat_map(|unread| unread.child_tags) {
        let id = DataComponent::try_from_name(&name);
        let known = id.map_or(&*name, |id| id.to_name());
        let is_removed = components.has(&format!("!{known}"));
        match (components.child_tags.get_mut(known), data) {
            (Some(NbtTag::Compound(levels)), NbtTag::Compound(unknown))
                if id.is_some_and(is_enchantments) =>
            {
                for (enchantment, level) in unknown.child_tags {
                    levels.put(&enchantment, level);
                }
            }
            // A plugin or player has given the item a new value since.
            (Some(_), _) => {}
            (None, data) if !is_removed => components.put(&name, data),
            (None, _) => {}
        }
    }
    components
}

fn log_unread(name: &str) {
    static LOGGED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    if logged.len() < MAX_LOGGED && logged.insert(name.to_owned()) {
        tracing::warn!("Items have {name}, which can't be read. They keep it, but it does nothing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_component_impl::{
        BundleContentsImpl, ContainerImpl, EnchantmentsImpl, JukeboxPlayableImpl,
    };
    use crate::item::Item;
    use crate::item_stack::ItemStack;

    /// A sword with a known and an unknown enchantment, a song of a data pack and a component
    /// that doesn't exist.
    fn sword() -> NbtCompound {
        let mut levels = NbtCompound::new();
        levels.put_int("minecraft:sharpness", 5);
        levels.put_int("mypack:lifesteal", 2);
        let mut custom = NbtCompound::new();
        custom.put_int("kills", 7);
        let mut components = NbtCompound::new();
        components.put_compound("minecraft:enchantments", levels);
        components.put_compound("minecraft:custom_data", custom);
        components.put_string("minecraft:jukebox_playable", "mypack:anthem".into());
        components.put_string("mypack:rank", "legendary".into());
        let mut sword = NbtCompound::new();
        sword.put_string("id", "minecraft:diamond_sword".into());
        sword.put_int("count", 1);
        sword.put_compound("components", components);
        sword
    }

    #[test]
    fn an_item_keeps_what_cannot_be_read() {
        let sword = sword();
        let stack = ItemStack::read_item_stack(&sword).unwrap();
        let enchantments = stack.get_data_component::<EnchantmentsImpl>().unwrap();
        assert_eq!(enchantments.enchantment.len(), 1);
        assert_eq!(stack.to_nbt().unwrap(), sword);

        let mut plain = sword.clone();
        let Some(NbtTag::Compound(components)) = plain.child_tags.get_mut("components") else {
            panic!("no components");
        };
        components.child_tags.remove("mypack:rank");
        let plain = ItemStack::read_item_stack(&plain).unwrap();
        assert!(!stack.are_items_and_components_equal(&plain));
    }

    #[test]
    fn items_inside_of_items_keep_what_cannot_be_read() {
        let stack = ItemStack::read_item_stack(&sword()).unwrap();
        let mut bundle = ItemStack::new(1, &Item::BUNDLE);
        bundle.set_data_component(BundleContentsImpl {
            items: vec![stack].into(),
            selected_item: -1,
        });
        let mut shulker_box = ItemStack::new(1, &Item::SHULKER_BOX);
        shulker_box.set_data_component(ContainerImpl {
            items: vec![(3, bundle)].into(),
        });
        let saved = shulker_box.to_nbt().unwrap();
        assert!(format!("{saved:?}").contains("mypack:lifesteal"));
        let loaded = ItemStack::read_item_stack(&saved).unwrap();
        assert_eq!(loaded.to_nbt().unwrap(), saved);

        // A reader that refuses unknown components only sees custom data, at every depth.
        let aside = shulker_box.to_nbt_without_unread().unwrap();
        assert_ne!(aside, saved);
        let back = ItemStack::read_item_stack(&aside).unwrap();
        assert_eq!(back.to_nbt().unwrap(), saved);
    }

    #[test]
    fn a_new_value_replaces_what_could_not_be_read() {
        let mut stack = ItemStack::read_item_stack(&sword()).unwrap();
        stack.set_data_component(JukeboxPlayableImpl { song: "cat" });
        stack.set_data_component(EnchantmentsImpl::default());
        for saved in [stack.to_nbt(), stack.to_nbt_without_unread()] {
            let stack = ItemStack::read_item_stack(&saved.unwrap()).unwrap();
            let saved = stack.to_nbt().unwrap();
            let components = saved.get_compound("components").unwrap();
            let song = components.get_string("minecraft:jukebox_playable");
            assert_eq!(song, Some("minecraft:cat"));
            let levels = components.get_compound("minecraft:enchantments").unwrap();
            assert_eq!(levels.get_int("mypack:lifesteal"), Some(2));
            assert!(!levels.has("minecraft:sharpness"));
        }
    }
}
