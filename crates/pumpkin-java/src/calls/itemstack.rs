//! Items between the server and Java. Every event and every call with an item goes through here.
//! `Convert.item` is the other half.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "no call or event with an item is connected")
)]

use std::io::Cursor;

use pumpkin_data::item_stack::ItemStack;
use pumpkin_nbt::{Nbt, deserializer::NbtReadHelperJava};

use crate::{host::ffi::CallResult, proto::patchbukkit::itemstack};

/// The item with everything that is stored on it, the way a player file has it.
pub fn to_java(stack: &ItemStack) -> itemstack::ItemStack {
    let Some(item) = ItemStack::new(stack.item_count, stack.item).to_nbt() else {
        return itemstack::ItemStack::default();
    };
    itemstack::ItemStack {
        r#type: stack.item.registry_key.to_owned(),
        amount: u32::from(stack.item_count),
        item_nbt: Nbt::new(String::new(), item).write().to_vec(),
    }
}

pub fn from_java(item: &itemstack::ItemStack) -> CallResult<ItemStack> {
    if item.item_nbt.is_empty() {
        return Ok(ItemStack::EMPTY.clone());
    }
    let nbt = Nbt::read(&mut NbtReadHelperJava::new(Cursor::new(
        item.item_nbt.as_slice(),
    )))
    .map_err(|error| format!("an item can't be read: {error}"))?;
    ItemStack::read_item_stack(&nbt.root_tag)
        .ok_or_else(|| format!("there is no item {}", item.r#type).into())
}

#[cfg(test)]
mod tests {
    use pumpkin_data::item::Item;

    use super::*;

    #[test]
    fn an_item_keeps_what_is_stored_on_it() {
        let mut sword = ItemStack::new(1, &Item::DIAMOND_SWORD);
        sword.set_custom_name("Excalibur".to_owned());
        sword.set_damage(7);

        let back = from_java(&to_java(&sword)).expect("the item");
        assert!(back.are_items_and_components_equal(&sword));
        assert!(from_java(&to_java(ItemStack::EMPTY)).is_ok_and(|item| item.is_empty()));
    }
}
