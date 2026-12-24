//! Events that let plugins protect an area from everything that isn't a player with a block in the
//! hand. `ProtectionEvents.java` is the other half.

use std::sync::Arc;

use pumpkin_core::{
    entity::EntityBase,
    plugin::{
        api::events::world::{
            portal_create::{PortalCreateEvent, PortalCreateReason},
            structure_grow::StructureGrowEvent,
        },
        block::{
            block_grow::BlockGrowEvent, moisture_change::MoistureChangeEvent,
            sponge_absorb::SpongeAbsorbEvent,
        },
        entity::{
            entity_change_block::EntityChangeBlockEvent, entity_interact::EntityInteractEvent,
        },
    },
    world::World,
};
use pumpkin_data::{Block, BlockStateId, block_properties::FarmlandLikeProperties};
use pumpkin_util::math::position::BlockPos;

use super::{
    Connection, JavaEvent,
    block::{at, state_id},
    entity::find,
    listen,
};
use crate::{
    calls::entity::state,
    host::access::{finish_spawning, start_spawning},
    proto::patchbukkit::events::{self, Event, NewBlock, event::Data},
};

pub const EVENTS: &[Connection] = &[
    (
        "org.bukkit.event.block.BlockGrowEvent",
        listen::<BlockGrowEvent>,
    ),
    (
        "org.bukkit.event.block.MoistureChangeEvent",
        listen::<MoistureChangeEvent>,
    ),
    (
        "org.bukkit.event.block.SpongeAbsorbEvent",
        listen::<SpongeAbsorbEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityChangeBlockEvent",
        listen::<EntityChangeBlockEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityBreakDoorEvent",
        listen::<EntityChangeBlockEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityInteractEvent",
        listen::<EntityInteractEvent>,
    ),
    (
        "org.bukkit.event.world.PortalCreateEvent",
        listen::<PortalCreateEvent>,
    ),
    (
        "org.bukkit.event.world.StructureGrowEvent",
        listen::<StructureGrowEvent>,
    ),
];

fn new_block(world: &World, position: BlockPos, state: BlockStateId) -> NewBlock {
    NewBlock {
        block: Some(at(world, position)),
        state: state.as_u16().into(),
    }
}

fn new_blocks(world: &World, blocks: &[(BlockPos, BlockStateId)]) -> Vec<NewBlock> {
    blocks
        .iter()
        .map(|(position, state)| new_block(world, *position, *state))
        .collect()
}

fn world_of(entity: &Arc<dyn EntityBase>) -> Arc<World> {
    entity.get_entity().world.load_full()
}

impl JavaEvent for BlockGrowEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockGrow(events::BlockGrowEvent {
                grown: Some(new_block(&self.world, self.block_pos, self.new_state_id)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockGrow(data) = data
            && let Some(state) = data.grown.and_then(|block| state_id(block.state))
        {
            self.new_state_id = state;
            self.new_block = Block::from_state_id(state);
        }
    }
}

impl JavaEvent for EntityChangeBlockEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = match &self.entity {
            Some(entity) => {
                start_spawning(entity.clone());
                entity.clone()
            }
            None => find(None, self.entity_id)?,
        };
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityChangeBlock(events::EntityChangeBlockEvent {
                entity: Some(state(entity.as_ref())),
                changed: Some(new_block(
                    &world_of(&entity),
                    self.block_pos,
                    self.new_state_id,
                )),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }

    fn finish(&self) {
        if let Some(entity) = &self.entity {
            finish_spawning(entity.as_ref());
        }
    }
}

impl JavaEvent for EntityInteractEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = find(None, self.entity_id)?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityInteract(events::EntityInteractEvent {
                entity: Some(state(entity.as_ref())),
                block: Some(at(&world_of(&entity), self.block_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for MoistureChangeEvent {
    fn to_java(&self) -> Option<Event> {
        let (block, current) = self.world.get_block_and_state_id(&self.block_pos);
        if block != &Block::FARMLAND {
            return None;
        }
        let mut farmland = FarmlandLikeProperties::from_state_id(current);
        farmland.moisture = self.new_moisture.try_into().ok()?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::MoistureChange(events::MoistureChangeEvent {
                changed: Some(new_block(
                    &self.world,
                    self.block_pos,
                    farmland.to_state_id(block),
                )),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for SpongeAbsorbEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::SpongeAbsorb(events::SpongeAbsorbEvent {
                block: Some(at(&self.world, self.block_pos)),
                water: self
                    .blocks
                    .iter()
                    .map(|position| at(&self.world, *position))
                    .collect(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::SpongeAbsorb(data) = data {
            self.blocks = data
                .water
                .iter()
                .map(|block| BlockPos::new(block.x, block.y, block.z))
                .collect();
        }
    }
}

impl JavaEvent for PortalCreateEvent {
    fn to_java(&self) -> Option<Event> {
        let world = self.world.as_ref()?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PortalCreate(events::PortalCreateEvent {
                world_uuid: Some(world.uuid.into()),
                reason: match self.reason {
                    PortalCreateReason::Fire => "FIRE",
                    PortalCreateReason::NetherPair => "NETHER_PAIR",
                    PortalCreateReason::EndPlatform => "END_PLATFORM",
                }
                .to_owned(),
                entity: self
                    .entity_id
                    .and_then(|id| find(None, id))
                    .map(|entity| state(entity.as_ref())),
                blocks: new_blocks(world, &self.blocks),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for StructureGrowEvent {
    fn to_java(&self) -> Option<Event> {
        let world = self.world.as_ref()?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::StructureGrow(events::StructureGrowEvent {
                block: Some(at(world, self.block_pos)),
                feature: self.feature?.to_owned(),
                // Plugins only hear about the bone meal of a player, not of a dispenser.
                bone_meal: self.bone_meal && self.player.is_some(),
                player_uuid: self
                    .player
                    .as_ref()
                    .map(|player| player.gameprofile.id.into()),
                blocks: new_blocks(world, &self.blocks),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::StructureGrow(data) = data {
            self.blocks = data
                .blocks
                .into_iter()
                .filter_map(|new| {
                    let block = new.block?;
                    Some((
                        BlockPos::new(block.x, block.y, block.z),
                        state_id(new.state)?,
                    ))
                })
                .collect();
        }
    }
}
