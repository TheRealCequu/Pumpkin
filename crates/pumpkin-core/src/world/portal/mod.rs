use std::sync::Arc;

use crate::block::entities::end_gateway::{EndGatewayBlockEntity, GatewayExit};
use pumpkin_data::Block;
use pumpkin_data::block_properties::{HorizontalAxis, NetherPortalLikeProperties};
use pumpkin_data::dimension::Dimension;
use pumpkin_util::math::boundingbox::EntityDimensions;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::math::vector3::Vector3;

use super::{PendingArrival, World};

pub mod end;
pub mod nether;
pub mod poi;

use nether::CREATE_RADIUS;
pub(crate) use nether::NewPortal;
pub use nether::{NetherPortal, PortalSearchResult};
pub use poi::PortalPoiStorage;

#[derive(Clone)]
pub struct SourcePortalInfo {
    pub lower_corner: BlockPos,
    pub axis: HorizontalAxis,
    pub width: u32,
    pub height: u32,
}

impl From<&PortalSearchResult> for SourcePortalInfo {
    fn from(result: &PortalSearchResult) -> Self {
        Self {
            lower_corner: result.lower_corner,
            axis: result.axis,
            width: result.width,
            height: result.height,
        }
    }
}

/// How a traveller entered a Nether portal.
pub(crate) struct NetherEntry {
    /// The same place in the other dimension.
    pub target: BlockPos,
    pub position: Vector3<f64>,
    pub dimensions: EntityDimensions,
    pub axis: HorizontalAxis,
    pub source_portal: Option<SourcePortalInfo>,
}

impl NetherEntry {
    pub(crate) fn transition(
        &self,
        dest_world: Arc<World>,
        exit_portal: &PortalSearchResult,
    ) -> TeleportTransition {
        let relative_offset = self.source_portal.as_ref().map_or_else(
            || Vector3::new(0.5, 0.0, 0.0),
            |source| {
                let source_result = PortalSearchResult {
                    lower_corner: source.lower_corner,
                    axis: source.axis,
                    width: source.width,
                    height: source.height,
                };
                source_result.entity_pos_in_portal(self.position, &self.dimensions)
            },
        );
        let target_pos = exit_portal.calculate_exit_position(relative_offset, &self.dimensions);
        TeleportTransition {
            position: exit_portal.find_open_position(&dest_world, target_pos, &self.dimensions),
            new_world: dest_world,
            yaw: Some(exit_portal.teleport_yaw_turn(self.axis)),
            pitch: None,
            relative_rotation: true,
            missing_respawn_block: false,
        }
    }
}

/// What has to be in place before a traveller arrives. The region that owns the place builds it.
pub(crate) enum ArrivalSite {
    EndPlatform(TeleportTransition),
    NetherPortal(NetherEntry, NewPortal),
}

impl ArrivalSite {
    /// Whoever owns this block builds all of it.
    pub(crate) const fn anchor(&self) -> BlockPos {
        match self {
            Self::EndPlatform(_) => end::EndPortal::END_SPAWN_POINT,
            Self::NetherPortal(_, portal) => portal.lower_corner,
        }
    }

    pub(crate) fn chunks(&self) -> Vec<Vector2<i32>> {
        match self {
            Self::EndPlatform(_) => end::EndPortal::platform_chunks().to_vec(),
            Self::NetherPortal(_, portal) => portal.chunks().to_vec(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PortalType {
    Nether,
    End,
    EndGateway,
}

pub(crate) enum PortalDestination {
    Ready(TeleportTransition),
    /// To the End, where the platform is in place.
    OnPlatform(TeleportTransition),
    Gateway(Arc<()>, Option<GatewayExit>),
}

impl PortalType {
    pub fn get_portal_transition_time(
        &self,
        current_world: &World,
        entity: &dyn crate::entity::EntityBase,
    ) -> u32 {
        match self {
            Self::End | Self::EndGateway => 0,
            Self::Nether => {
                let entity_type = entity.get_entity().entity_type;
                let level_info = current_world.level_info.load();
                match entity_type.id {
                    id if id == pumpkin_data::entity::EntityType::PLAYER.id => (current_world
                        .get_player_by_id(entity.get_entity().entity_id))
                    .map_or(80, |player| match player.gamemode.load() {
                        pumpkin_util::GameMode::Creative => {
                            level_info.game_rules.players_nether_portal_creative_delay as u32
                        }
                        _ => level_info.game_rules.players_nether_portal_default_delay as u32,
                    }),
                    _ => 0,
                }
            }
        }
    }

    pub(crate) async fn end_destination(
        current_level: &World,
        dest_world: Arc<World>,
        caller: &dyn crate::entity::EntityBase,
    ) -> Option<TeleportTransition> {
        if current_level.dimension != Dimension::THE_END {
            let spawn = end::EndPortal::END_SPAWN_POINT;
            for chunk in end::EndPortal::platform_chunks() {
                dest_world
                    .level
                    .try_get_or_fetch_chunk(chunk, |_| ())
                    .await?;
            }
            let mut position = spawn.to_f64();
            if caller.get_player().is_some() {
                position.y -= 1.;
            }
            return Some(TeleportTransition::absolute(
                dest_world,
                position,
                Some(90.),
                None,
            ));
        }
        let player = caller.get_player();
        let mut missing_respawn_block = false;
        // Vanilla `findRespawnPositionAndUseSpawnBlock(false)`: the respawn
        // point while its block is valid, without using up an anchor charge.
        // One in a world that is not loaded counts as none.
        if let Some(player) = player
            && let Some(server) = current_level.server.upgrade()
        {
            let respawn_dimension = player
                .respawn_point
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map(|point| point.dimension.clone());
            if let Some(dimension) = respawn_dimension
                && server.get_loaded_world(&dimension).is_some()
            {
                if let Some(respawn) = player.calculate_respawn_point(false).await
                    && let Some(respawn_world) = server.get_loaded_world(&respawn.dimension)
                {
                    return Some(TeleportTransition {
                        new_world: respawn_world,
                        position: respawn.position,
                        yaw: Some(respawn.yaw),
                        pitch: Some(respawn.pitch),
                        relative_rotation: false,
                        missing_respawn_block: false,
                    });
                }
                missing_respawn_block = true;
            }
        }

        let (mut spawn, yaw, pitch) = dest_world.get_spawn_location();
        if player.is_some() {
            spawn = end::EndPortal::find_player_spawn(&dest_world, spawn).await?;
        } else {
            spawn.0.y = dest_world
                .level
                .try_get_or_fetch_chunk(spawn.chunk_position(), |chunk| {
                    chunk
                        .heightmap
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get(
                            pumpkin_world::chunk::ChunkHeightmapType::MotionBlockingNoLeaves,
                            spawn.0.x,
                            spawn.0.z,
                            dest_world.dimension.min_y,
                        )
                        + 1
                })
                .await?;
        }
        Some(TeleportTransition {
            new_world: dest_world,
            position: spawn.to_f64(),
            yaw: Some(yaw),
            pitch: Some(pitch),
            relative_rotation: player.is_none(),
            missing_respawn_block,
        })
    }

    /// `None` when there is nowhere to go, or when the exit has to be built first.
    pub(crate) async fn get_portal_destination(
        &self,
        current_level: &Arc<World>,
        dest_world: Arc<World>,
        caller: &dyn crate::entity::EntityBase,
        entry_pos: BlockPos,
        source_portal: Option<&SourcePortalInfo>,
        gateway_request: Option<Arc<()>>,
    ) -> Option<PortalDestination> {
        match self {
            Self::End => Self::end_destination(current_level, dest_world, caller)
                .await
                .map(PortalDestination::Ready),
            Self::EndGateway => Some(PortalDestination::Gateway(
                gateway_request?,
                EndGatewayBlockEntity::prepare_exit(&dest_world, entry_pos).await,
            )),
            Self::Nether => {
                let pos = caller.get_entity().pos.load();
                let dimensions = caller.get_entity().entity_dimension.load();
                let scale_factor_new = dest_world.dimension.coordinate_scale;
                let scale_factor_current = current_level.dimension.coordinate_scale;

                let teleportation_scale = scale_factor_current / scale_factor_new;
                let (clamped_x, clamped_z) = {
                    let worldborder = dest_world
                        .worldborder
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    worldborder.clamp_block(
                        (pos.x * teleportation_scale).floor() as i32,
                        (pos.z * teleportation_scale).floor() as i32,
                    )
                };

                let approximate_exit_pos =
                    BlockPos::new(clamped_x, pos.y.floor() as i32, clamped_z);
                // Vanilla `getExitPortal`: the axis of the block the entity entered by,
                // as it is now, or X if that is no longer a portal.
                let (entry_block, entry_state) = current_level.get_block_and_state_id(&entry_pos);
                let source_portal_axis = if entry_block == &Block::NETHER_PORTAL {
                    NetherPortalLikeProperties::from_state_id(entry_state).axis
                } else {
                    HorizontalAxis::X
                };

                let entry = NetherEntry {
                    target: approximate_exit_pos,
                    position: pos,
                    dimensions,
                    axis: source_portal_axis,
                    source_portal: source_portal.cloned(),
                };
                if let Some(exit) =
                    NetherPortal::search_for_portal(&dest_world, approximate_exit_pos).await
                {
                    let transition = entry.transition(dest_world, &exit);
                    return Some(PortalDestination::Ready(transition));
                }

                // The frame reaches two blocks further than the search.
                let reach = CREATE_RADIUS + 2;
                let chunks = |center: i32| (center - reach) >> 4..=(center + reach) >> 4;
                for x in chunks(approximate_exit_pos.0.x) {
                    for z in chunks(approximate_exit_pos.0.z) {
                        dest_world
                            .level
                            .try_get_or_fetch_chunk(Vector2::new(x, z), |_| ())
                            .await?;
                    }
                }
                let portal = NetherPortal::find_safe_location(
                    &dest_world,
                    approximate_exit_pos,
                    source_portal_axis,
                );
                dest_world.prepare_arrival(PendingArrival {
                    source_world: current_level.clone(),
                    entity_id: caller.get_entity().entity_id,
                    site: ArrivalSite::NetherPortal(entry, portal),
                });
                None
            }
        }
    }
}

pub struct TeleportTransition {
    pub new_world: Arc<World>,
    pub position: Vector3<f64>,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    /// Vanilla `Relative.ROTATION`: `yaw` and `pitch` turn the rotation the entity has at teleport.
    pub relative_rotation: bool,
    pub missing_respawn_block: bool,
}

impl TeleportTransition {
    pub(crate) const fn absolute(
        new_world: Arc<World>,
        position: Vector3<f64>,
        yaw: Option<f32>,
        pitch: Option<f32>,
    ) -> Self {
        Self {
            new_world,
            position,
            yaw,
            pitch,
            relative_rotation: false,
            missing_respawn_block: false,
        }
    }
}

pub struct PortalProcessor {
    pub portal_type: PortalType,
    pub entry_position: BlockPos,
    pub portal_time: u32,
    pub inside_portal_this_tick: bool,
    pub destination_world: Arc<World>,
    pub source_portal: Option<SourcePortalInfo>,
    // Each lookup owns a distinct allocation, even for repeated use of the same gateway.
    pub(crate) gateway_request: Option<Arc<()>>,
}

impl PortalProcessor {
    pub const fn new(
        portal_type: PortalType,
        entry_position: BlockPos,
        destination_world: Arc<World>,
    ) -> Self {
        Self {
            portal_type,
            entry_position,
            portal_time: 0,
            inside_portal_this_tick: true,
            destination_world,
            source_portal: None,
            gateway_request: None,
        }
    }

    pub const fn set_source_portal(&mut self, info: SourcePortalInfo) {
        self.source_portal = Some(info);
    }

    pub fn process_portal_teleportation(
        &mut self,
        current_world: &World,
        entity: &dyn crate::entity::EntityBase,
        allowed_to_teleport: bool,
    ) -> bool {
        if self.inside_portal_this_tick {
            self.inside_portal_this_tick = false;
            if allowed_to_teleport {
                self.portal_time += 1;
                let transition_time = self
                    .portal_type
                    .get_portal_transition_time(current_world, entity);
                self.portal_time >= transition_time
            } else {
                false
            }
        } else {
            self.decay_tick();
            false
        }
    }

    pub const fn decay_tick(&mut self) {
        self.portal_time = self.portal_time.saturating_sub(4);
    }

    #[must_use]
    pub const fn has_expired(&self) -> bool {
        self.portal_time == 0
    }
}
