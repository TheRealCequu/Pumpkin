use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::entity::EntityBase;
use crate::entity::player::Player;
use crate::item::{ItemBehaviour, ItemMetadata};
use crate::plugin::api::events::player::player_name_entity::PlayerNameEntityEvent;
use pumpkin_data::data_component_impl::CustomNameImpl;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;

pub struct NameTagItem;

impl ItemMetadata for NameTagItem {
    fn ids() -> Box<[u16]> {
        [Item::NAME_TAG.id].into()
    }
}

impl ItemBehaviour for NameTagItem {
    fn use_on_entity(
        &self,
        item: &mut ItemStack,
        player: &Player,
        entity: Arc<dyn EntityBase>,
    ) -> bool {
        let raw_entity = entity.get_entity();
        if let Some(living) = entity.get_living_entity()
            && raw_entity.entity_type.saveable
            && living.entity.is_alive()
            && let Some(name) = item.get_data_component::<CustomNameImpl>()
        {
            let world = raw_entity.world.load();
            let event = world
                .get_player_by_uuid(player.gameprofile.id)
                .and_then(|player| {
                    world.plugin_event(|| PlayerNameEntityEvent {
                        player,
                        entity_id: raw_entity.entity_id,
                        name: name.name.clone(),
                        persistent: true,
                        cancelled: false,
                    })
                });
            let (name, persistent) = match event {
                Some(event) if event.cancelled => return false,
                Some(event) => (event.name, event.persistent),
                None => (name.name.clone(), true),
            };
            entity.set_custom_name(name);
            if persistent && let Some(mob) = entity.get_mob() {
                mob.get_mob_entity()
                    .persistence_required
                    .store(true, Ordering::Relaxed);
            }
            item.decrement_unless_creative(player.gamemode.load(), 1);
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
