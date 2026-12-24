#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_set_jigsaw_block(
        &self,
        server: &Server,
        player: &Arc<Player>,
        jigsaw: &SSetJigsawBlock<'_>,
    ) {
        if !player.can_use_game_master_blocks() || !Self::may_use_command(server, player, "place") {
            return;
        }
        let pos = jigsaw.pos;
        let block_entity = player.world().get_block_entity(&pos);
        if let Some(block_entity) = block_entity {
            if block_entity.resource_location() != JigsawBlockEntity::ID {
                warn!("Client tried to change Jigsaw block but not Jigsaw block entity found");
                return;
            }

            let Some(jigsaw_block) = block_entity.as_any().downcast_ref::<JigsawBlockEntity>()
            else {
                return;
            };

            *jigsaw_block
                .name
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = jigsaw.name.to_string();
            *jigsaw_block
                .target
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = jigsaw.target.to_string();
            *jigsaw_block
                .pool
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = jigsaw.pool.to_string();
            *jigsaw_block
                .final_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                jigsaw.final_state.to_string();
            *jigsaw_block
                .joint
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                JigsawJointType::from_str(jigsaw.joint);
            jigsaw_block
                .selection_priority
                .store(jigsaw.selection_priority.0, Ordering::SeqCst);
            jigsaw_block
                .placement_priority
                .store(jigsaw.placement_priority.0, Ordering::SeqCst);
            jigsaw_block.dirty.store(true, Ordering::Relaxed);

            player.world().update_block_entity(&block_entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use pumpkin_config::CommandOverride;
    use pumpkin_data::dimension::Dimension;
    use pumpkin_util::{GameMode, math::position::BlockPos};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_jigsaw_block_obeys_the_settings_of_the_place_command()
    -> Result<(), Box<dyn std::error::Error>> {
        for enabled in [true, false] {
            let folder = tempfile::tempdir()?;
            let server = test_support::server_with(&folder, |config| {
                let setting = CommandOverride {
                    enabled,
                    ..Default::default()
                };
                config
                    .commands
                    .overrides
                    .insert("place".to_owned(), setting);
            })
            .await?;
            let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
            let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Builder")?;
            player.permission_lvl.store(PermissionLvl::Four);
            player.gamemode.store(GameMode::Creative);
            let pos = BlockPos::new(0, 64, 0);
            let block = Arc::new(JigsawBlockEntity::new(pos));
            world.add_block_entity(block.clone());

            let packet = SSetJigsawBlock {
                pos,
                name: "changed",
                target: "",
                pool: "",
                final_state: "",
                joint: "rollable",
                selection_priority: VarInt(0),
                placement_priority: VarInt(0),
            };
            let client = player.client.java().ok_or("no Java client")?;
            client.handle_set_jigsaw_block(&server, &player, &packet);
            let name = block.name.lock();
            let name = name.unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(*name == "changed", enabled);
            drop(name);
            server.shutdown().await;
        }
        Ok(())
    }
}
