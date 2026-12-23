use pumpkin_util::math::vector2::Vector2;
use std::{num::NonZero, sync::Arc};

use pumpkin_protocol::{
    bedrock::client::{
        chunk_radius_updated::CChunkRadiusUpdated,
        network_chunk_publisher_update::CNetworkChunkPublisherUpdate,
    },
    codec::var_int::VarInt,
    java::client::play::{CCenterChunk, CSetChunkCacheRadius, CSetSimulationDistance},
};
use pumpkin_world::cylindrical_chunk_iterator::Cylindrical;

use crate::{
    entity::{
        EntityBase,
        player::{HeldChunkTickets, Player},
    },
    net::ClientPlatform,
    server::Server,
    world::World,
};

/// The view distances a player can have.
#[derive(Clone, Copy)]
pub struct ViewDistanceLimits {
    min: NonZero<u8>,
    java: NonZero<u8>,
    bedrock: NonZero<u8>,
}

impl ViewDistanceLimits {
    #[must_use]
    pub fn of(world: &World) -> Self {
        let min = NonZero::new(2).unwrap_or(NonZero::<u8>::MIN);
        let (java, bedrock) = world.server.upgrade().map_or((min, min), |server| {
            let networking = &server.advanced_config.networking;
            (
                networking.java.view_distance,
                networking.bedrock.view_distance,
            )
        });
        Self { min, java, bedrock }
    }

    pub fn view_distance(self, player: &Player) -> NonZero<u8> {
        let max = match player.client.as_ref() {
            ClientPlatform::Java(_) => self.java,
            ClientPlatform::Bedrock(_) => self.bedrock,
            ClientPlatform::SimulatedPlayer(_) => self.min,
        };
        player.config.load().view_distance.clamp(self.min, max)
    }
}

pub fn get_view_distance(player: &Player) -> NonZero<u8> {
    ViewDistanceLimits::of(&player.world()).view_distance(player)
}

// Checks if the target chunk is within Chebyshev distance (L_infinity) of the center chunk.
#[must_use]
#[inline]
pub fn is_within_chebyshev_distance(
    center: Vector2<i32>,
    target: Vector2<i32>,
    distance: i32,
) -> bool {
    (target.x - center.x).abs().max((target.y - center.y).abs()) <= distance
}

/// Follows a change of the view or simulation distance in the settings. The tick of the player
/// calls it, so it runs where the player is.
pub fn follow_settings(player: &Player, server: &Server) {
    let networking = &server.advanced_config.networking;
    let view_distance = match player.client.as_ref() {
        ClientPlatform::Java(_) => networking.java.view_distance,
        ClientPlatform::Bedrock(_) => networking.bedrock.view_distance,
        ClientPlatform::SimulatedPlayer(_) => return,
    };
    let new = (view_distance, networking.java.simulation_distance);
    let old = player.known_distances.load();
    if old == Some(new) {
        return;
    }
    let Some(player) = player.world().get_player_by_uuid(player.gameprofile.id) else {
        return;
    };
    player.known_distances.store(Some(new));
    // The packets of the login have told a new player.
    let Some(old) = old else {
        return;
    };
    match player.client.as_ref() {
        ClientPlatform::Java(client) => {
            if old.0 != new.0 {
                client.try_send_packet(&CSetChunkCacheRadius::new(VarInt(new.0.get().into())));
            }
            if old.1 != new.1 {
                client.try_send_packet(&CSetSimulationDistance::new(VarInt(new.1.get().into())));
            }
        }
        ClientPlatform::Bedrock(client) => {
            client.try_enqueue_client_packet(&CChunkRadiusUpdated {
                chunk_radius: VarInt(get_view_distance(&player).get().into()),
            });
        }
        ClientPlatform::SimulatedPlayer(_) => {}
    }
    update_chunks(&player, true);
}

pub fn update_position(player: &Arc<Player>) {
    update_chunks(player, false);
}

/// Loads the chunks around the player and gives up those that are too far away now.
/// `renew_tickets` is for a change that only the tickets show.
#[allow(clippy::too_many_lines)]
fn update_chunks(player: &Arc<Player>, renew_tickets: bool) {
    if matches!(player.client.as_ref(), ClientPlatform::SimulatedPlayer(_)) {
        return;
    }
    let entity = &player.get_entity();
    let new_chunk_center = entity.chunk_pos.load();
    let old_cylindrical = player.watched_section.load();

    // Vanilla `ChunkMap.move` -> re-pair on every move, not only on a view change.
    let world = player.world();
    world.entity_tracker.update_player_position(player, &world);

    // This does break when a new player spawns
    // if old_cylindrical.center == new_chunk_center {
    //     return;
    // }

    let view_distance = get_view_distance(player);
    let new_cylindrical = Cylindrical::new(new_chunk_center, view_distance);

    if old_cylindrical == new_cylindrical && !renew_tickets {
        return;
    }

    match player.client.as_ref() {
        ClientPlatform::Java(java_client) => {
            java_client.try_send_packet(&CCenterChunk {
                chunk_x: new_chunk_center.x.into(),
                chunk_z: new_chunk_center.y.into(),
            });
        }
        ClientPlatform::Bedrock(bedrock_client) => {
            if let Ok(data) = bedrock_client.serialize_packet(&CNetworkChunkPublisherUpdate::new(
                player.get_entity().block_pos.load(),
                u32::from(view_distance.get()) * 16,
            )) {
                bedrock_client.try_enqueue_packet(data);
            }
        }
        ClientPlatform::SimulatedPlayer(_) => {}
    }
    let (loading_iter, unloading_iter) =
        Cylindrical::changed_chunks(old_cylindrical, new_cylindrical);
    let loading_chunks: Vec<_> = loading_iter.collect();
    let unloading_chunks: Vec<_> = unloading_iter.collect();

    let level = &world.level;
    let mut held_tickets = player
        .held_chunk_tickets
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let is_spectator = player.is_spectator();
    let spectators_generate_chunks = world
        .level_info
        .load()
        .game_rules
        .spectators_generate_chunks;

    let new_view_level = (!is_spectator || spectators_generate_chunks).then(|| {
        pumpkin_world::chunk_system::ChunkLoading::get_level_from_view_distance(
            u8::from(view_distance) + 1,
        )
    });

    let new_sim_level = (!is_spectator || spectators_generate_chunks).then(|| {
        let sim_dist = world.server.upgrade().map_or(16, |s| {
            s.advanced_config.networking.java.simulation_distance.get()
        });
        pumpkin_world::chunk_system::ChunkLoading::get_level_from_simulation_distance(sim_dist)
    });

    let new_tickets = HeldChunkTickets {
        level: level.clone(),
        center: new_chunk_center,
        ticket_levels: [new_view_level, new_sim_level],
    };
    let mut loading = level
        .chunk_loading
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    new_tickets.add_to(&mut loading);
    let mut old_tickets = held_tickets.replace(new_tickets);
    if let Some(old_tickets) = old_tickets.take_if(|old| Arc::ptr_eq(&old.level, level)) {
        old_tickets.remove_from(&mut loading);
    }
    loading.send_change();
    drop(loading);
    drop(held_tickets);
    if let Some(tickets_in_another_world) = old_tickets {
        tickets_in_another_world.release();
    }

    {
        let mut sender = player
            .chunk_sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for pos in &unloading_chunks {
            sender.unload_chunk(&player.client, *pos);
        }
        for pos in &loading_chunks {
            sender.enqueue_chunk(*pos);
        }
    }
    player.watched_section.store(new_cylindrical);

    // Make sure the watched section and the chunk watcher updates are async atomic. We want to
    // ensure what we unload when the player disconnects is correct.
    if !loading_chunks.is_empty() || !unloading_chunks.is_empty() {
        let level = world.level.clone();
        let world_clone = world.clone();
        let loading_chunks_clone = loading_chunks.clone();
        let unloading_chunks_clone = unloading_chunks;

        if let Some(server) = world.server.upgrade() {
            server.spawn_task(async move {
                level.mark_chunks_as_newly_watched(&loading_chunks_clone);
                let mut chunks_to_clean = level.mark_chunks_as_not_watched(&unloading_chunks_clone);
                world_clone.retain_active_raid_entity_chunks(&mut chunks_to_clean);

                if !chunks_to_clean.is_empty() {
                    world_clone
                        .remove_entities_in_chunks(&chunks_to_clean)
                        .await;
                    world_clone.level.clean_entity_chunks(&chunks_to_clean);
                }
            });
        }
    }

    if !loading_chunks.is_empty() {
        world.spawn_world_entity_chunks(player.clone(), loading_chunks);
    }
}
