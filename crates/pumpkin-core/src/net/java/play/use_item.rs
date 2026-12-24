#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::api::events::player::player_interact_event::UseDecision;
use pumpkin_util::version::JavaMinecraftVersion;

impl JavaClient {
    pub fn handle_use_item(&self, player: &Arc<Player>, use_item: &SUseItem, server: &Arc<Server>) {
        if !player.can_act() {
            return;
        }
        player.update_last_action_time();

        let inventory = player.inventory();
        let Ok(hand) = Hand::from_packet_id(use_item.hand.0) else {
            self.try_kick(&TextComponent::text("InvalidHand"));
            return;
        };
        if self.version.load() >= JavaMinecraftVersion::V_1_21
            && (!use_item.yaw.is_finite() || !use_item.pitch.is_finite())
        {
            self.try_kick(&TextComponent::text("Invalid item use rotation"));
            return;
        }
        self.update_sequence(use_item.sequence.0);

        let item_in_hand = inventory.get_stack_in_hand(hand);

        let hit = player.world().clip(&pumpkin_world::clip::ClipContext::new(
            player.eye_position(),
            player.eye_position().add(
                &(Vector3::rotation_vector(f64::from(use_item.pitch), f64::from(use_item.yaw))
                    * player.block_interaction_range()),
            ),
            pumpkin_world::clip::ClipBlock::Outline,
            pumpkin_world::clip::ClipFluid::None,
        ));

        // A click on a block sends both packets, and listeners decide once about both.
        let used_on = (!hit.is_miss)
            .then(|| {
                player
                    .last_use_on
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
            })
            .flatten()
            .filter(|used| {
                used.position == hit.block_pos
                    && used.hand == hand
                    && used.item.are_items_and_components_equal(&item_in_hand)
            });
        let denied = if let Some(used) = used_on {
            used.denies_item
        } else {
            let mut event = if hit.is_miss {
                PlayerInteractEvent::new(
                    player,
                    InteractAction::RightClickAir,
                    &Block::AIR,
                    None,
                    None,
                    hand,
                )
            } else {
                PlayerInteractEvent::new(
                    player,
                    InteractAction::RightClickBlock,
                    player.world().get_block(&hit.block_pos),
                    Some(hit.block_pos),
                    Some(hit.direction),
                    hand,
                )
            };
            // The block was not clicked, it is only behind the hand.
            event.use_block = UseDecision::Deny;
            server
                .plugin_manager
                .fire_blocking(server, event)
                .denies_item()
        };
        if denied {
            player.living_entity.clear_active_hand();
            player.sync_hand(hand);
            return;
        }

        // The event may have changed the hand.
        let mut item_in_hand = inventory.get_stack_in_hand(hand);
        if item_in_hand.is_empty() {
            return;
        }
        crate::item::record_item_use(player, item_in_hand.item);
        let stack_for_use = item_in_hand.clone();
        let (use_yaw, use_pitch) = if self.version.load() >= JavaMinecraftVersion::V_1_21 {
            (use_item.yaw, use_item.pitch)
        } else {
            player.rotation()
        };
        Self::prepare_hand_item_for_use(player, hand, &mut item_in_hand);

        server
            .item_registry
            .on_use_with_rotation(&stack_for_use, player, use_yaw, use_pitch, hand);
    }

    fn prepare_hand_item_for_use(player: &Arc<Player>, hand: Hand, held: &mut ItemStack) {
        let group = held
            .get_use_cooldown()
            .and_then(|c| c.cooldown_group.clone())
            .unwrap_or_else(|| held.item.registry_key.to_string());
        if player.is_on_cooldown(&group) {
            return;
        }

        if held.get_data_component::<ConsumableImpl>().is_some()
            || held.get_data_component::<BlocksAttacksImpl>().is_some()
            || held
                .get_data_component::<pumpkin_data::data_component_impl::KineticWeaponImpl>()
                .is_some()
        {
            // If its food we want to make sure we can actually consume it
            if let Some(food) = held.get_data_component::<FoodImpl>() {
                if player.can_eat(food.can_always_eat) {
                    player.living_entity.set_active_hand(
                        hand,
                        held.clone(),
                        held.get_max_use_time(),
                    );
                }
            } else {
                player
                    .living_entity
                    .set_active_hand(hand, held.clone(), held.get_max_use_time());
            }
        }
        player.equip_from_hand(hand, held);
    }
}
