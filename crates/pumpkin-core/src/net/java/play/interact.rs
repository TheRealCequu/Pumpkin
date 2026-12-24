#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    #[expect(clippy::too_many_lines)]
    pub fn handle_interact(
        &self,
        player: &Arc<Player>,
        interact: &SInteract,
        server: &Arc<Server>,
    ) {
        if !player.can_act() {
            return;
        }
        player.update_last_action_time();
        let entity_id = interact.entity_id;
        let Ok(hand) = Hand::from_packet_id(interact.hand.map_or(0, |hand| hand.0)) else {
            return;
        };

        let sneaking = interact.sneaking;
        let player_entity = &player.get_entity();
        if player_entity.is_sneaking() != sneaking {
            player_entity.set_sneaking(sneaking);
        }
        let Ok(action) = ActionType::try_from(interact.r#type.0) else {
            self.try_kick(&TextComponent::text("Invalid action type"));
            return;
        };

        // Resolve the target entity for the event
        let world = player_entity.world.load_full();
        let player_target = world.get_player_by_id(entity_id.0);
        let target: Option<Arc<dyn EntityBase>> = player_target
            .as_ref()
            .map(|p| Arc::clone(p) as Arc<dyn EntityBase>)
            .or_else(|| world.get_entity_or_part(entity_id.0));

        if let Some(target) = target {
            if !player.can_interact_with_entity(target.as_ref(), 1.0) {
                return;
            }
            if player.gamemode.load() == GameMode::Spectator {
                player.camera_target_id.store(Some(entity_id.0));
                player.try_send_client_packet(&CSetCamera::new(entity_id));
                return;
            }
            send_cancellable_blocking! {{
                server;
                PlayerInteractEntityEvent::new(
                    player,
                    Arc::clone(&target),
                    action,
                    interact.target_position,
                    sneaking,
                    hand,
                );

                'cancelled: {
                    if action != ActionType::Attack {
                        undo_refused_interaction(player, event.target.as_ref(), interact);
                    }
                }

                'after: {
                    if event.target.get_entity().is_removed() {
                        return;
                    }
                    match event.action {
                        ActionType::Attack => {
                            let config = &server.advanced_config.pvp;

                            if entity_id.0 == player.entity_id() {
                                self.try_kick(&TextComponent::translate_cross(translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, []));
                                return;
                            }

                            if let Some(player_victim) = &player_target {
                                if player_victim.living_entity.health.load() <= 0.0 {
                                    return;
                                }
                                if config.protect_creative
                                    && player_victim.gamemode.load() == GameMode::Creative
                                {
                                    world
                                        .play_sound(
                                            Sound::EntityPlayerAttackNodamage,
                                            SoundCategory::Players,
                                            &player_victim.position(),
                                        )
                                        ;
                                    return;
                                }
                            }
                            player.attack(&event.target);
                        }
                        ActionType::Interact | ActionType::InteractAt => {
                            if event.action == ActionType::InteractAt
                                && let Some(pos) = interact.target_position
                            {
                                let mut at_event = crate::plugin::api::events::player::player_interact_at_entity::PlayerInteractAtEntityEvent::new(
                                    player.clone(),
                                    entity_id.0,
                                    pos.x,
                                    pos.y,
                                    pos.z,
                                    u8::from(interact.hand.map_or(0, |h| h.0) != 0),
                                );
                                at_event = server.plugin_manager.fire_blocking(server, at_event);
                                if at_event.cancelled {
                                    undo_refused_interaction(player, event.target.as_ref(), interact);
                                    return;
                                }
                            }
                            let mut stack = player.inventory().get_stack_in_hand(hand);
                            let group = stack
                                .get_use_cooldown()
                                .and_then(|c| c.cooldown_group.clone())
                                .unwrap_or_else(|| stack.item.registry_key.to_string());
                            if player.is_on_cooldown(&group) {
                                return;
                            }
                            let before = stack.clone();
                            let location = interact
                                .target_position
                                .unwrap_or_default();
                            let native_interaction =
                                event.target.interact_at(player, &mut stack, hand, location);
                            let mut interacted = native_interaction
                                .unwrap_or_else(|| event.target.interact(player, &mut stack));
                            let item_id = before.item.id;
                            if !interacted {
                                interacted = server
                                    .item_registry
                                    .use_on_entity(&mut stack, player, event.target.clone());
                            }
                            if interacted || !stack.are_equal(&before) {
                                player.trigger_interacted_with_entity(
                                    event.target.get_entity(),
                                    &before,
                                );
                            }
                            if native_interaction.is_none() && !stack.are_equal(&before) {
                                player.increment_stat(StatisticCategory::Used, item_id as i32, 1);
                                if before.is_damageable() && stack.is_empty() {
                                    player.increment_stat(
                                        StatisticCategory::Broken,
                                        item_id as i32,
                                        1,
                                    );
                                    player.world().send_entity_status(
                                        player.get_entity(),
                                        crate::entity::equipment_break_status(
                                            &crate::entity::hand_equipment_slot(hand),
                                        ),
                                        ActorEventID::None,
                                    );
                                }
                            }
                            // A listener may have edited or emptied the hand in the meantime.
                            let inventory = player.inventory();
                            let current = inventory.get_stack_in_hand(hand);
                            if let Some(used) = Player::used_hand_stack(&current, &before, &stack) {
                                inventory.replace_stack_in_hand(hand, &current, used);
                            }
                        }
                    }
                }
                'cancelled: {
                    // The client has already used the item.
                    player.sync_hand(hand);
                }
            }}
        } else {
            // Entity not found
            send_cancellable_blocking! {{
                server;
                PlayerInteractUnknownEntityEvent::new(player, entity_id.0, action);

                'after: {
                    if event.action == ActionType::Attack {
                        error!(
                            "Player id {} interacted with entity id {}, which was not found.",
                            player.entity_id(),
                            event.entity_id
                        );
                        self.try_kick(&TextComponent::translate_cross(translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, []));
                    }
                }
            }}
        }
    }
}

fn undo_refused_interaction(player: &Arc<Player>, target: &dyn EntityBase, packet: &SInteract) {
    if let Ok(hand) = Hand::from_packet_id(packet.hand.map_or(0, |hand| hand.0)) {
        player.undo_interaction(target, &player.inventory().get_stack_in_hand(hand));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{Entity, ai::test_support, living::LivingEntity};
    use pumpkin_data::{dimension::Dimension, entity::EntityType};

    /// Uses up one item while a listener renames the stack in the hand.
    struct TakesOne(Entity);

    impl EntityBase for TakesOne {
        fn interact(&self, player: &Arc<Player>, stack: &mut ItemStack) -> bool {
            let mut renamed = stack.clone();
            renamed.set_custom_name("Plugin".to_string());
            player.inventory().set_held_item(renamed);
            stack.decrement(1);
            true
        }
        fn get_entity(&self) -> &Entity {
            &self.0
        }
        fn get_living_entity(&self) -> Option<&LivingEntity> {
            None
        }
        fn cast_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_of_the_hand_does_not_make_the_item_free()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Feeder")?;
        let client = player.client.java().ok_or("expected a Java client")?;
        player.set_client_loaded(true);
        player
            .inventory()
            .set_held_item(ItemStack::new(2, &Item::WHEAT));
        let entity = Entity::new(world.clone(), player.position(), &EntityType::COW);
        let entity = Arc::new(TakesOne(entity));
        assert!(world.add_entity_silent(entity.clone()));

        let touch = SInteract {
            entity_id: VarInt(entity.0.entity_id),
            r#type: VarInt(ActionType::Interact as i32),
            target_position: None,
            hand: Some(VarInt(0)),
            sneaking: false,
        };
        client.handle_interact(&player, &touch, &server);
        let held = player.inventory().held_item();
        assert_eq!(held.item_count, 1);
        assert!(held.get_custom_name().is_some());
        server.shutdown().await;
        Ok(())
    }
}
