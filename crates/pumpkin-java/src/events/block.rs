//! Events of blocks, and of what players and explosions do with them. `BlockEvents.java` is the
//! other half.

use std::{
    collections::HashSet,
    sync::{Arc, MutexGuard},
};

use pumpkin_core::{
    entity::{EntityBase, item::ItemEntity},
    plugin::{
        block::{
            block_break::BlockBreakEvent,
            block_burn::BlockBurnEvent,
            block_damage::BlockDamageEvent,
            block_dispense::BlockDispenseEvent,
            block_dispense_armor::BlockDispenseArmorEvent,
            block_drop_item::BlockDropItemEvent,
            block_exp::BlockExpEvent,
            block_explode::BlockExplodeEvent,
            block_fade::BlockFadeEvent,
            block_fertilize::BlockFertilizeEvent,
            block_form::BlockFormEvent,
            block_from_to::BlockFromToEvent,
            block_ignite::{BlockIgniteEvent, IgniteCause},
            block_physics::BlockPhysicsEvent,
            block_piston::{BlockPistonExtendEvent, BlockPistonRetractEvent},
            block_place::BlockPlaceEvent,
            block_redstone::BlockRedstoneEvent,
            block_spread::BlockSpreadEvent,
            cauldron_level_change::{CauldronChangeReason, CauldronLevelChangeEvent},
            entity_block_form::EntityBlockFormEvent,
            leaves_decay::LeavesDecayEvent,
            sign_change::SignChangeEvent,
        },
        entity::entity_explode::EntityExplodeEvent,
        player::{
            player_bucket::{PlayerBucketEmptyEvent, PlayerBucketFillEvent},
            player_open_sign::{PlayerOpenSignEvent, SignOpenCause},
        },
    },
    world::{BlockInteraction, World},
};
use pumpkin_data::{BlockDirection, BlockId, BlockStateId, item_stack::ItemStack};
use pumpkin_util::{
    Hand,
    math::{position::BlockPos, vector3::Vector3},
};

use super::{Connection, JavaEvent, listen};
use crate::{
    calls::{entity::state, itemstack, message, world},
    host::{
        access::{finish_spawning, start_spawning},
        lock,
    },
    proto::patchbukkit::{
        common,
        events::{self, BlockAt, EntityAt, Event, ExplosionResult, event::Data},
    },
};

pub const EVENTS: &[Connection] = &[
    (
        "org.bukkit.event.block.BlockBreakEvent",
        listen::<BlockBreakEvent>,
    ),
    (
        "org.bukkit.event.block.BlockBurnEvent",
        listen::<BlockBurnEvent>,
    ),
    (
        "org.bukkit.event.block.BlockDamageEvent",
        listen::<BlockDamageEvent>,
    ),
    // Whoever hears of what a dispenser throws also hears of what it puts on somebody.
    ("org.bukkit.event.block.BlockDispenseEvent", || {
        listen::<BlockDispenseEvent>();
        listen::<BlockDispenseArmorEvent>();
    }),
    (
        "org.bukkit.event.block.BlockDispenseArmorEvent",
        listen::<BlockDispenseArmorEvent>,
    ),
    (
        "org.bukkit.event.block.BlockDropItemEvent",
        listen::<BlockDropItemEvent>,
    ),
    (
        "org.bukkit.event.block.BlockRedstoneEvent",
        listen::<BlockRedstoneEvent>,
    ),
    // A break is also an event about experience.
    ("org.bukkit.event.block.BlockExpEvent", || {
        listen::<BlockExpEvent>();
        listen::<BlockBreakEvent>();
    }),
    (
        "org.bukkit.event.block.BlockExplodeEvent",
        listen::<BlockExplodeEvent>,
    ),
    (
        "org.bukkit.event.block.BlockFadeEvent",
        listen::<BlockFadeEvent>,
    ),
    (
        "org.bukkit.event.block.BlockFertilizeEvent",
        listen::<BlockFertilizeEvent>,
    ),
    ("org.bukkit.event.block.BlockFormEvent", || {
        listen::<BlockFormEvent>();
        listen::<EntityBlockFormEvent>();
    }),
    (
        "org.bukkit.event.block.EntityBlockFormEvent",
        listen::<EntityBlockFormEvent>,
    ),
    (
        "org.bukkit.event.block.BlockFromToEvent",
        listen::<BlockFromToEvent>,
    ),
    (
        "org.bukkit.event.block.BlockIgniteEvent",
        listen::<BlockIgniteEvent>,
    ),
    (
        "org.bukkit.event.block.BlockPistonExtendEvent",
        listen::<BlockPistonExtendEvent>,
    ),
    (
        "org.bukkit.event.block.BlockPistonRetractEvent",
        listen::<BlockPistonRetractEvent>,
    ),
    (
        "org.bukkit.event.block.BlockPhysicsEvent",
        listen::<BlockPhysicsEvent>,
    ),
    (
        "org.bukkit.event.block.BlockPlaceEvent",
        listen::<BlockPlaceEvent>,
    ),
    (
        "org.bukkit.event.block.BlockMultiPlaceEvent",
        listen::<BlockPlaceEvent>,
    ),
    (
        "org.bukkit.event.block.BlockSpreadEvent",
        listen::<BlockSpreadEvent>,
    ),
    (
        "org.bukkit.event.block.CauldronLevelChangeEvent",
        listen::<CauldronLevelChangeEvent>,
    ),
    (
        "org.bukkit.event.block.LeavesDecayEvent",
        listen::<LeavesDecayEvent>,
    ),
    (
        "org.bukkit.event.block.SignChangeEvent",
        listen::<SignChangeEvent>,
    ),
    (
        "org.bukkit.event.entity.EntityExplodeEvent",
        listen::<EntityExplodeEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerBucketEmptyEvent",
        listen::<PlayerBucketEmptyEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerBucketFillEvent",
        listen::<PlayerBucketFillEvent>,
    ),
    (
        "io.papermc.paper.event.player.PlayerOpenSignEvent",
        listen::<PlayerOpenSignEvent>,
    ),
];

pub(super) fn at(world: &World, pos: BlockPos) -> BlockAt {
    BlockAt {
        world: Some(world.uuid.into()),
        x: pos.0.x,
        y: pos.0.y,
        z: pos.0.z,
    }
}

fn all_at(world: &World, blocks: &[BlockPos]) -> Vec<BlockAt> {
    blocks.iter().map(|pos| at(world, *pos)).collect()
}

fn positions(blocks: &[BlockAt]) -> Vec<BlockPos> {
    blocks
        .iter()
        .map(|block| BlockPos::new(block.x, block.y, block.z))
        .collect()
}

/// The blocks of an explosion. The air that it has reached isn't one for the plugins.
fn exploding(world: &World, blocks: &[BlockPos]) -> Vec<BlockAt> {
    blocks
        .iter()
        .filter(|pos| !world.get_block_state(pos).is_air())
        .map(|pos| at(world, *pos))
        .collect()
}

/// The blocks that the plugins left, and the air they weren't asked about: fire comes there, too.
fn exploded(world: &World, before: &[BlockPos], left: &[BlockAt]) -> Vec<BlockPos> {
    let air = before
        .iter()
        .filter(|pos| world.get_block_state(pos).is_air())
        .copied();
    let mut blocks = positions(left);
    let known: HashSet<_> = blocks.iter().copied().collect();
    blocks.extend(air.filter(|pos| !known.contains(pos)));
    blocks
}

fn entity_at(entity: &dyn EntityBase) -> EntityAt {
    let entity = entity.get_entity();
    EntityAt {
        id: entity.entity_id,
        uuid: Some(entity.entity_uuid.into()),
        r#type: entity.entity_type.resource_name.to_owned(),
        world_uuid: Some(entity.world.load().uuid.into()),
        position: Some(vec3(entity.pos.load())),
    }
}

pub(super) const fn vec3(vector: Vector3<f64>) -> common::Vec3 {
    common::Vec3 {
        x: vector.x,
        y: vector.y,
        z: vector.z,
    }
}

pub(super) fn state_id(id: i32) -> Option<BlockStateId> {
    u16::try_from(id).ok().and_then(BlockStateId::new)
}

const fn result(interaction: BlockInteraction) -> ExplosionResult {
    match interaction {
        BlockInteraction::Keep => ExplosionResult::Keep,
        BlockInteraction::Destroy => ExplosionResult::Destroy,
        BlockInteraction::DestroyWithDecay => ExplosionResult::DestroyWithDecay,
        BlockInteraction::TriggerBlock => ExplosionResult::TriggerBlock,
    }
}

/// The core names the side that a piston faces.
fn facing(direction: &str) -> Option<i32> {
    BlockDirection::all()
        .into_iter()
        .find(|side| format!("{side:?}") == direction)
        .map(|side| side.to_index().into())
}

impl JavaEvent for BlockBreakEvent {
    fn to_java(&self) -> Option<Event> {
        // In Bukkit only players break blocks.
        let player = self.player.as_ref()?;
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockBreak(events::BlockBreakEvent {
                player_uuid: Some(player.gameprofile.id.into()),
                world_uuid: Some(self.world.uuid.into()),
                x: self.block_position.0.x,
                y: self.block_position.0.y,
                z: self.block_position.0.z,
                exp: self.exp,
                // Plugins may forbid the drops. That there are none anyway is not theirs to see.
                drop: true,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockBreak(data) = data {
            self.exp = data.exp;
            self.drop &= data.drop;
            self.drop_contents &= data.drop;
        }
    }
}

impl JavaEvent for BlockPlaceEvent {
    fn to_java(&self) -> Option<Event> {
        let world = self.player.world();
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockPlace(events::BlockPlaceEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&world, self.block_position)),
                against: Some(at(&world, self.clicked_position)),
                replaced_state: self.replaced.as_u16().into(),
                item: Some(itemstack::to_java(
                    &self.player.inventory().get_stack_in_hand(self.hand),
                )),
                off_hand: self.hand == Hand::Left,
                can_build: self.can_build,
                second: self.second_half.map(|(position, _)| at(&world, position)),
                second_replaced_state: self
                    .second_half
                    .map_or(0, |(_, state)| state.as_u16().into()),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockPlace(data) = data {
            self.can_build = data.can_build;
        }
    }
}

impl JavaEvent for BlockDamageEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockDamage(events::BlockDamageEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&self.player.world(), self.block_pos)),
                face: self.face.to_index().into(),
                item: Some(itemstack::to_java(&self.player.inventory().held_item())),
                insta_break: self.insta_break,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockDamage(data) = data {
            self.insta_break = data.insta_break;
        }
    }
}

impl JavaEvent for BlockDispenseEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockDispense(events::BlockDispenseEvent {
                block: Some(at(&self.world, self.block_pos)),
                item: Some(itemstack::to_java(&self.item)),
                velocity: Some(vec3(self.velocity)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockDispense(data) = data {
            if let Some(Ok(item)) = data.item.as_ref().map(itemstack::from_java) {
                self.item = item;
            }
            if let Some(velocity) = data.velocity {
                self.velocity = Vector3::new(velocity.x, velocity.y, velocity.z);
            }
        }
    }
}

impl JavaEvent for BlockDispenseArmorEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockDispenseArmor(events::BlockDispenseArmorEvent {
                block: Some(at(&self.world, self.block_pos)),
                item: Some(itemstack::to_java(&self.item)),
                target: Some(state(self.target.as_ref())),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockDispenseArmor(data) = data
            && let Some(Ok(item)) = data.item.as_ref().map(itemstack::from_java)
        {
            self.item = item;
        }
    }
}

/// The stack of a dropped item.
fn stack(item: &Arc<dyn EntityBase>) -> Option<MutexGuard<'_, ItemStack>> {
    let item = item.cast_any().downcast_ref::<ItemEntity>()?;
    Some(lock(item.get_item_stack()))
}

impl JavaEvent for BlockDropItemEvent {
    fn to_java(&self) -> Option<Event> {
        // In Bukkit it is about what players get out of blocks.
        let player = self.player.as_ref()?;
        let broken_state = self.broken_state?.as_u16().into();
        for (entity, item) in self.entities.iter().zip(&self.items) {
            if let Some(mut stack) = stack(entity) {
                *stack = item.clone();
            }
            start_spawning(Arc::clone(entity));
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockDropItem(events::BlockDropItemEvent {
                block: Some(at(&self.world, self.block_pos)),
                broken_state,
                player_uuid: Some(player.gameprofile.id.into()),
                items: self
                    .entities
                    .iter()
                    .map(|item| state(item.as_ref()))
                    .collect(),
                refused: Vec::new(),
                broken_entity: self.broken_entity.clone().map(world::block_entity_to_java),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        let Data::BlockDropItem(data) = data else {
            return;
        };
        for (index, (entity, item)) in (0..).zip(self.entities.iter().zip(&mut self.items)) {
            if data.refused.contains(&index) {
                *item = ItemStack::EMPTY.clone();
            } else if let Some(stack) = stack(entity) {
                *item = stack.clone();
            }
        }
    }

    fn finish(&self) {
        for item in &self.entities {
            finish_spawning(item.as_ref());
        }
    }
}

/// Bukkit calls the event for none of these.
const WITHOUT_CURRENT: [BlockId; 4] = [
    BlockId::CRAFTER,
    BlockId::DISPENSER,
    BlockId::DROPPER,
    BlockId::HOPPER,
];

impl JavaEvent for BlockRedstoneEvent {
    fn to_java(&self) -> Option<Event> {
        if WITHOUT_CURRENT.contains(&self.block_state_id.to_block().id) {
            return None;
        }
        Some(Event {
            cancelled: false,
            data: Some(Data::BlockRedstone(events::BlockRedstoneEvent {
                block: Some(at(&self.world, self.block_pos)),
                old_current: self.old_current,
                new_current: self.new_current,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, data: Data) {
        if let Data::BlockRedstone(data) = data {
            self.new_current = data.new_current;
        }
    }
}

impl JavaEvent for BlockExpEvent {
    fn to_java(&self) -> Option<Event> {
        // Java's event of a break is one about experience, too.
        if self.from_break {
            return None;
        }
        Some(Event {
            cancelled: false,
            data: Some(Data::BlockExp(events::BlockExpEvent {
                block: Some(at(&self.world, self.block_pos)),
                exp: self.exp,
            })),
        })
    }

    fn apply(&mut self, _cancelled: bool, data: Data) {
        if let Data::BlockExp(data) = data {
            self.exp = data.exp;
        }
    }
}

impl JavaEvent for BlockExplodeEvent {
    fn to_java(&self) -> Option<Event> {
        // An explosion that leaves the blocks alone has none for the plugins.
        if self.interaction == BlockInteraction::Keep {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockExplode(events::BlockExplodeEvent {
                block: Some(at(&self.world, self.block_pos)),
                exploded_state: self.exploded.map(|state| state.as_u16().into()),
                blocks: exploding(&self.world, &self.affected_blocks),
                yield_rate: self.yield_rate,
                result: result(self.interaction).into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockExplode(data) = data {
            self.affected_blocks = exploded(&self.world, &self.affected_blocks, &data.blocks);
            self.yield_rate = data.yield_rate;
        }
    }
}

impl JavaEvent for EntityExplodeEvent {
    fn to_java(&self) -> Option<Event> {
        if self.interaction == BlockInteraction::Keep {
            return None;
        }
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityExplode(events::EntityExplodeEvent {
                entity_id: self.entity_id,
                entity_uuid: Some(self.entity_uuid.into()),
                entity_type: self.entity_type.resource_name.to_owned(),
                entity: self
                    .world
                    .get_entity_by_id(self.entity_id)
                    .map(|entity| state(entity.as_ref())),
                world_uuid: Some(self.world.uuid.into()),
                position: Some(vec3(self.position)),
                blocks: exploding(&self.world, &self.affected_blocks),
                yield_rate: self.yield_rate,
                result: result(self.interaction).into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityExplode(data) = data {
            self.affected_blocks = exploded(&self.world, &self.affected_blocks, &data.blocks);
            self.yield_rate = data.yield_rate;
        }
    }
}

impl JavaEvent for BlockFormEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockForm(events::BlockFormEvent {
                block: Some(at(&self.world, self.block_pos)),
                new_state: self.new_state_id.as_u16().into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockForm(data) = data
            && let Some(state) = state_id(data.new_state)
        {
            self.new_state_id = state;
        }
    }
}

impl JavaEvent for EntityBlockFormEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityBlockForm(events::EntityBlockFormEvent {
                block: Some(at(&self.world, self.block_pos)),
                entity: Some(state(self.entity.as_ref())),
                new_state: self.new_state_id.as_u16().into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::EntityBlockForm(data) = data
            && let Some(state) = state_id(data.new_state)
        {
            self.new_state_id = state;
        }
    }
}

impl JavaEvent for BlockSpreadEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockSpread(events::BlockSpreadEvent {
                block: Some(at(&self.world, self.target_pos)),
                source: Some(at(&self.world, self.source_pos)),
                new_state: self.new_state_id.as_u16().into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockSpread(data) = data
            && let Some(state) = state_id(data.new_state)
        {
            self.new_state_id = state;
        }
    }
}

impl JavaEvent for BlockFadeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockFade(events::BlockFadeEvent {
                block: Some(at(&self.world, self.block_pos)),
                new_state: self.new_state_id.as_u16().into(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for BlockBurnEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockBurn(events::BlockBurnEvent {
                block: Some(at(&self.world, self.block_pos)),
                igniting: Some(at(&self.world, self.igniting_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for BlockIgniteEvent {
    fn to_java(&self) -> Option<Event> {
        let cause = match self.cause {
            IgniteCause::Lava => "LAVA",
            IgniteCause::FlintAndSteel => "FLINT_AND_STEEL",
            IgniteCause::Spread => "SPREAD",
            IgniteCause::Lightning => "LIGHTNING",
            IgniteCause::Fireball => "FIREBALL",
            IgniteCause::EndCrystal => "ENDER_CRYSTAL",
            IgniteCause::Explosion => "EXPLOSION",
            IgniteCause::Arrow => "ARROW",
        };
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockIgnite(events::BlockIgniteEvent {
                block: Some(at(&self.world, self.block_pos)),
                cause: cause.to_owned(),
                igniting_block: self.igniting_block.map(|pos| at(&self.world, pos)),
                igniting_entity: self.igniting_entity.as_deref().map(entity_at),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for BlockFromToEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockFromTo(events::BlockFromToEvent {
                block: Some(at(&self.world, self.from_pos)),
                to: Some(at(&self.world, self.to_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for BlockPistonExtendEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockPistonExtend(events::BlockPistonExtendEvent {
                block: Some(at(&self.world, self.block_pos)),
                facing: facing(&self.direction)?,
                blocks: all_at(&self.world, &self.blocks),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for BlockPistonRetractEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockPistonRetract(events::BlockPistonRetractEvent {
                block: Some(at(&self.world, self.block_pos)),
                facing: facing(&self.direction)?,
                blocks: all_at(&self.world, &self.blocks),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for CauldronLevelChangeEvent {
    fn to_java(&self) -> Option<Event> {
        let reason = match self.reason {
            CauldronChangeReason::BucketEmpty => "BUCKET_EMPTY",
            CauldronChangeReason::BucketFill => "BUCKET_FILL",
            CauldronChangeReason::BottleEmpty => "BOTTLE_EMPTY",
            CauldronChangeReason::BottleFill => "BOTTLE_FILL",
            CauldronChangeReason::NaturalFill => "NATURAL_FILL",
            CauldronChangeReason::Extinguish => "EXTINGUISH",
            CauldronChangeReason::Unknown => "UNKNOWN",
        };
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::CauldronLevelChange(
                events::CauldronLevelChangeEvent {
                    block: Some(at(&self.world, self.block_pos)),
                    entity: self.entity.as_ref().map(|entity| state(entity.as_ref())),
                    reason: reason.to_owned(),
                    new_state: self.new_state_id.as_u16().into(),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::CauldronLevelChange(data) = data
            && let Some(state) = state_id(data.new_state)
        {
            self.new_state_id = state;
        }
    }
}

impl JavaEvent for BlockFertilizeEvent {
    fn to_java(&self) -> Option<Event> {
        let (changed, states) = self
            .changed_blocks
            .iter()
            .map(|(position, state)| (at(&self.world, *position), i32::from(state.as_u16())))
            .unzip();
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockFertilize(events::BlockFertilizeEvent {
                block: Some(at(&self.world, self.block_pos)),
                player_uuid: self
                    .player
                    .as_ref()
                    .map(|player| player.gameprofile.id.into()),
                changed,
                states,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockFertilize(data) = data {
            self.changed_blocks = positions(&data.changed)
                .into_iter()
                .zip(data.states)
                .filter_map(|(position, state)| Some((position, state_id(state)?)))
                .collect();
        }
    }
}

impl JavaEvent for BlockPhysicsEvent {
    fn to_java(&self) -> Option<Event> {
        let state = self.world.get_block_state_id(&self.block_pos);
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::BlockPhysics(events::BlockPhysicsEvent {
                block: Some(at(&self.world, self.block_pos)),
                state: state.as_u16().into(),
                source: Some(at(&self.world, self.changed_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for LeavesDecayEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::LeavesDecay(events::LeavesDecayEvent {
                block: Some(at(&self.world, self.block_pos)),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for SignChangeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::SignChange(events::SignChangeEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&self.world, self.block_pos)),
                front: self.is_front_text,
                lines: self.lines.clone(),
                formatted: std::collections::HashMap::default(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::SignChange(data) = data {
            self.formatted = (0..self.lines.len() as u32)
                .map(|line| message::text(data.formatted.get(&line)?).ok())
                .collect();
        }
    }
}

impl JavaEvent for PlayerBucketEmptyEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerBucketEmpty(events::PlayerBucketEmptyEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&self.world, self.block_pos)),
                clicked: Some(at(&self.world, self.clicked.position)),
                face: self.clicked.face.to_index().into(),
                bucket: self.bucket.clone(),
                off_hand: self.clicked.hand == Hand::Left,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerBucketFillEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerBucketFill(events::PlayerBucketFillEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&self.world, self.block_pos)),
                clicked: Some(at(&self.world, self.clicked.position)),
                face: self.clicked.face.to_index().into(),
                filled_bucket: self.bucket.clone(),
                off_hand: self.clicked.hand == Hand::Left,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}

impl JavaEvent for PlayerOpenSignEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerOpenSign(events::PlayerOpenSignEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                block: Some(at(&self.player.world(), self.block_pos)),
                front: self.is_front,
                cause: match self.cause {
                    SignOpenCause::Interact => "INTERACT",
                    SignOpenCause::Place => "PLACE",
                    SignOpenCause::Plugin => "PLUGIN",
                }
                .to_owned(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, _data: Data) {
        self.cancelled = cancelled;
    }
}
