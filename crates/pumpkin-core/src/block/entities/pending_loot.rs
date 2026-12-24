use pumpkin_data::data_component_impl::ContainerLootImpl;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_nbt::compound::NbtCompound;
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};

use crate::block::entities::BlockEntity;
use crate::world::loot::place_items_in_slots;

/// The loot table that fills a container when somebody first looks into it, and its seed.
#[derive(Default)]
pub struct PendingLoot(Mutex<Option<(String, i64)>>);

impl PendingLoot {
    fn lock(&self) -> MutexGuard<'_, Option<(String, i64)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn from_nbt(nbt: &NbtCompound) -> Self {
        let seed = nbt.get_long("LootTableSeed").unwrap_or(0);
        let key = nbt.get_string("LootTable");
        Self(Mutex::new(key.map(|key| (key.to_owned(), seed))))
    }

    pub fn write_nbt(&self, nbt: &mut NbtCompound) {
        if let Some((key, seed)) = self.lock().as_ref() {
            nbt.put_string("LootTable", key.clone());
            if *seed != 0 {
                nbt.put_long("LootTableSeed", *seed);
            }
        }
    }

    pub fn apply_item_components(&self, stack: &ItemStack) {
        if let Some(loot) = stack.get_data_component::<ContainerLootImpl>() {
            *self.lock() = Some((loot.loot_table.clone(), loot.seed));
        }
    }

    #[must_use]
    pub fn key(&self) -> Option<String> {
        self.lock().as_ref().map(|(key, _)| key.clone())
    }

    /// Vanilla `RandomizableContainer.unpackLootTable`. Returns whether there was loot to unpack.
    ///
    /// Takes the key first, so that nobody unpacks it twice, and runs `generate` without a lock.
    /// Only slots that are still empty then are filled.
    // TODO vanilla `LootTable.fill` shuffles empty slots with the loot-context RNG after `getRandomItems`,
    // not a fresh generator from the same seed.
    pub fn unpack(
        &self,
        items: &RwLock<[ItemStack]>,
        generate: impl FnOnce(String, i64) -> Vec<ItemStack>,
    ) -> bool {
        let Some((key, seed)) = self.lock().take() else {
            return false;
        };
        let generated = generate(key, seed);
        let mut slots = items.write().unwrap_or_else(PoisonError::into_inner);
        place_items_in_slots(&mut slots, generated, seed);
        true
    }
}

/// Takes the items out of `nbt` if it gives a container without pending loot a new loot table.
///
/// Vanilla `RandomizableContainer.tryLoadLootTable` never reads items next to a loot table. Here
/// they are read, because a plugin can put some into a container that nobody opened.
pub fn replace_items_with_loot(container: &dyn BlockEntity, nbt: &mut NbtCompound) {
    if nbt.has("LootTable") && !container.has_loot_table() {
        nbt.child_tags.remove("Items");
        nbt.child_tags.remove("item");
    }
}

/// The loot part of [`super::BlockEntity`] for a container with the fields `loot` and `items`.
#[macro_export]
macro_rules! impl_pending_loot {
    () => {
        fn unpack_loot_table_with(&self, generate: &mut dyn FnMut(String, i64) -> Vec<ItemStack>) {
            if self.loot.unpack(&self.items, generate) {
                pumpkin_inventory::Inventory::mark_dirty(self);
            }
        }

        fn loot_table_key(&self) -> Option<String> {
            self.loot.key()
        }
    };
}

#[cfg(test)]
mod tests {
    use super::replace_items_with_loot;
    use crate::block::entities::hopper::HopperBlockEntity;
    use crate::block::entities::{BlockEntity, block_entity_from_nbt};
    use crate::entity::ai::test_support;
    use crate::world::BlockFlags;
    use pumpkin_data::Block;
    use pumpkin_data::data_component_impl::ContainerImpl;
    use pumpkin_data::item::Item;
    use pumpkin_data::item_stack::ItemStack;
    use pumpkin_nbt::compound::NbtCompound;
    use pumpkin_util::math::{boundingbox::BoundingBox, position::BlockPos};
    use pumpkin_world::chunk::ChunkData;
    use std::sync::Arc;

    const POS: BlockPos = BlockPos::new(8, 64, 8);

    fn unopened(id: &str) -> Arc<dyn BlockEntity> {
        let mut nbt = NbtCompound::new();
        nbt.put_string("id", format!("minecraft:{id}"));
        nbt.put_int("x", POS.0.x);
        nbt.put_int("y", POS.0.y);
        nbt.put_int("z", POS.0.z);
        nbt.put_string("LootTable", "minecraft:chests/simple_dungeon".into());
        nbt.put_long("LootTableSeed", 7);
        block_entity_from_nbt(&nbt).unwrap()
    }

    fn saved(entity: &dyn BlockEntity) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        entity.write_internal(&mut nbt);
        nbt
    }

    #[tokio::test]
    async fn an_unopened_container_keeps_its_loot() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);
        world
            .level
            .loaded_chunks
            .insert(POS.chunk_position(), ChunkData::empty_sync(0, 0));
        for (id, block) in [
            ("barrel", &Block::BARREL),
            ("dispenser", &Block::DISPENSER),
            ("dropper", &Block::DROPPER),
            ("hopper", &Block::HOPPER),
            ("crafter", &Block::CRAFTER),
            ("shulker_box", &Block::SHULKER_BOX),
        ] {
            let place = || {
                world.set_block_state(&POS, block.default_state.id, BlockFlags::NOTIFY_ALL);
                world.add_block_entity(unopened(id));
            };
            place();
            let entity = world.get_block_entity(&POS).ok_or(id)?;
            // What a chunk saves for a block entity that has just woken up
            world.update_block_entity(&entity);
            // Nothing for a hopper, where only the block entity itself is saved
            let stored = {
                let chunk = world.level.loaded_chunks.get(&POS.chunk_position());
                let chunk = chunk.ok_or(id)?;
                let stored = chunk.pending_block_entities.lock().unwrap();
                stored.get(&POS).cloned()
            };
            for nbt in stored.into_iter().chain([saved(entity.as_ref())]) {
                let key = nbt.get_string("LootTable");
                assert_eq!(key, Some("minecraft:chests/simple_dungeon"), "{id}");
                assert_eq!(nbt.get_long("LootTableSeed"), Some(7), "{id}");
            }

            let container = HopperBlockEntity::get_container_at(&world, &POS).ok_or(id)?;
            assert!(!container.is_empty(), "{id}");
            assert_eq!(saved(entity.as_ref()).get_string("LootTable"), None, "{id}");

            place();
            world.break_block(&POS, None, BlockFlags::NOTIFY_ALL);
            let around = BoundingBox::from_block(&POS).expand(4.0, 4.0, 4.0);
            let mut loot = 0;
            for drop in world.get_entities_at_box(&around) {
                let stack = drop.get_item_entity().ok_or(id)?.get_item_stack();
                let stack = stack.lock().unwrap().clone();
                if let Some(contents) = stack.get_data_component::<ContainerImpl>() {
                    loot += contents.items.len();
                } else if Block::from_item_id(stack.item.id) != Some(block) {
                    loot += 1;
                }
                world.remove_entity(drop.as_ref());
            }
            assert!(loot > 0, "{id}");
        }
        world.level.shutdown().await;
        Ok(())
    }

    #[test]
    fn a_new_loot_table_replaces_the_items() {
        let container = unopened("chest");
        let inventory = container.clone().get_inventory().unwrap();
        inventory.set_stack(0, ItemStack::new(3, &Item::DIAMOND));
        let mut nbt = saved(container.as_ref());
        replace_items_with_loot(container.as_ref(), &mut nbt);
        assert!(nbt.has("Items"));

        container.unpack_loot_table_with(&mut |_, _| Vec::new());
        replace_items_with_loot(container.as_ref(), &mut nbt);
        assert!(!nbt.has("Items"));
    }

    #[test]
    fn items_put_into_an_unopened_container_are_saved() {
        for id in ["chest", "barrel", "decorated_pot"] {
            let entity = unopened(id);
            let inventory = entity.clone().get_inventory().unwrap();
            inventory.set_stack(0, ItemStack::new(3, &Item::DIAMOND));
            let loaded = block_entity_from_nbt(&saved(entity.as_ref())).unwrap();
            assert!(loaded.has_loot_table(), "{id}");
            let stack = loaded.get_inventory().unwrap().get_stack(0);
            assert_eq!(
                (stack.item.id, stack.item_count),
                (Item::DIAMOND.id, 3),
                "{id}"
            );
        }
    }
}
