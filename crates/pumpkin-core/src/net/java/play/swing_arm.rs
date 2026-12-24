#[allow(clippy::wildcard_imports)]
use super::*;
use crate::entity::projectile::entities_in;

impl JavaClient {
    pub fn handle_swing_arm(
        &self,
        server: &Arc<Server>,
        player: &Arc<Player>,
        swing_arm: &SSwingArm,
    ) {
        player.update_last_action_time();
        let Ok(hand) = Hand::from_packet_id(swing_arm.hand.0) else {
            self.try_kick(&TextComponent::text("Invalid hand"));
            return;
        };

        if let Some(event) = missed_click(player, hand)
            && server.plugin_manager.fire_blocking(server, event).cancelled
        {
            return;
        }

        let mut anim_event = crate::plugin::api::events::player::player_animation::PlayerAnimationEvent::new(
            player.clone(),
            match hand {
                Hand::Left => crate::plugin::api::events::player::player_animation::PlayerAnimationType::ArmSwingOff,
                Hand::Right => crate::plugin::api::events::player::player_animation::PlayerAnimationType::ArmSwingMain,
            },
        );
        anim_event = server.plugin_manager.fire_blocking(server, anim_event);
        if anim_event.cancelled {
            return;
        }

        player.swing_hand(hand, false);
    }
}

/// The left click that no other packet tells of: into the air, or on a block that the game mode
/// keeps the client from mining.
fn missed_click(player: &Arc<Player>, hand: Hand) -> Option<PlayerInteractEvent> {
    let world = player.world();
    let eyes = player.eye_position();
    let (yaw, pitch) = player.rotation();
    let look = Vector3::rotation_vector(f64::from(pitch), f64::from(yaw));
    let reach = player.entity_interaction_range();
    let hit = world.clip(&pumpkin_world::clip::ClipContext::new(
        eyes,
        eyes + look * player.block_interaction_range().max(reach),
        pumpkin_world::clip::ClipBlock::Outline,
        pumpkin_world::clip::ClipFluid::None,
    ));
    let entity = player.get_entity();
    let path = look * reach;
    let end = if hit.is_hit() && (hit.location - eyes).length() < reach {
        hit.location
    } else {
        eyes + path
    };
    let search_box = entity
        .bounding_box
        .load()
        .expand_towards(path.x, path.y, path.z)
        .expand_all(1.0);
    let hits_entity = entities_in(&world, &search_box).iter().any(|target| {
        let target_entity = target.get_entity();
        target_entity.entity_id != entity.entity_id
            && target.can_hit()
            && player.can_see(&target_entity.entity_uuid)
            && !entity.is_passenger_of_same_vehicle(target_entity)
            && target_entity.bounding_box.load().clip(eyes, end).is_some()
    });
    if hits_entity {
        return None;
    }
    if hit.is_miss {
        return Some(PlayerInteractEvent::new(
            player,
            InteractAction::LeftClickAir,
            &Block::AIR,
            None,
            None,
            hand,
        ));
    }
    (player.gamemode.load() == GameMode::Adventure).then(|| {
        PlayerInteractEvent::new(
            player,
            InteractAction::LeftClickBlock,
            world.get_block(&hit.block_pos),
            Some(hit.block_pos),
            Some(hit.direction),
            hand,
        )
    })
}
