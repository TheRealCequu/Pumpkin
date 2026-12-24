use rand::{Rng, RngExt, rng};
use std::sync::Arc;
use std::sync::Mutex;

use crate::block::blocks::chests::{open_container, unpack_loot_table};
use crate::block::blocks::redstone::block_receives_redstone_power;
use crate::block::registry::BlockActionResult;
use crate::block::{
    BlockBehaviour, GetComparatorOutputArgs, GetScreenHandlerFactoryArgs, NormalUseArgs,
    OnNeighborUpdateArgs, OnPlaceArgs, OnScheduledTickArgs,
};
use crate::entity::item::ItemEntity;
use crate::entity::{Entity, EntityBase};
use crate::plugin::api::events::block::block_dispense::BlockDispenseEvent;
use crate::plugin::inventory::inventory_move_item::InventoryMoveItemEvent;
use crate::world::World;
use crate::world::entities::entity_limits::{Exemption, ExemptionScope};

use crate::block::entities::dropper::DropperBlockEntity;
use crate::block::entities::hopper::HopperBlockEntity;
use pumpkin_data::BlockStateId;
use pumpkin_data::block_properties::Facing;
use pumpkin_data::entity::EntityType;
use pumpkin_data::world::WorldEvent;
use pumpkin_data::{FacingExt, translation};
use pumpkin_inventory::Inventory;
use pumpkin_inventory::generic_container_screen_handler::create_generic_3x3;
use pumpkin_inventory::player::player_inventory::PlayerInventory;
use pumpkin_inventory::screen_handler::{
    InventoryPlayer, ScreenHandlerFactory, SharedScreenHandler,
};
use pumpkin_macros::pumpkin_block;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_world::tick::TickPriority;
use pumpkin_world::world::BlockFlags;

struct DropperScreenFactory(Arc<dyn Inventory>);

impl ScreenHandlerFactory for DropperScreenFactory {
    fn create_screen_handler(
        &self,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        player: &dyn InventoryPlayer,
    ) -> Option<SharedScreenHandler> {
        let handler = create_generic_3x3(sync_id, player_inventory, self.0.clone(), player);
        let screen_handler_arc = Arc::new(Mutex::new(handler));

        Some(screen_handler_arc as SharedScreenHandler)
    }

    fn get_display_name(&self) -> TextComponent {
        pumpkin_macros::translate_cross!(
            translation::java::CONTAINER_DROPPER,
            translation::bedrock::CONTAINER_DROPPER
        )
    }
}

#[pumpkin_block("minecraft:dropper")]
pub struct DropperBlock;

type DispenserLikeProperties = pumpkin_data::block_properties::DispenserLikeProperties;

fn triangle<R: Rng>(rng: &mut R, min: f64, max: f64) -> f64 {
    (rng.random::<f64>() - rng.random::<f64>()).mul_add(max, min)
}

const fn to_normal(facing: Facing) -> Vector3<f64> {
    match facing {
        Facing::North => Vector3::new(0., 0., -1.),
        Facing::East => Vector3::new(1., 0., 0.),
        Facing::South => Vector3::new(0., 0., 1.),
        Facing::West => Vector3::new(-1., 0., 0.),
        Facing::Up => Vector3::new(0., 1., 0.),
        Facing::Down => Vector3::new(0., -1., 0.),
    }
}

const fn to_data3d(facing: Facing) -> i32 {
    match facing {
        Facing::North => 2,
        Facing::East => 5,
        Facing::South => 3,
        Facing::West => 4,
        Facing::Up => 1,
        Facing::Down => 0,
    }
}

impl DropperBlock {
    fn throw(world: &Arc<World>, position: &BlockPos, facing: Facing, event: BlockDispenseEvent) {
        if event.item.is_empty() {
            return;
        }
        let mut pos = position.to_centered_f64().add(&(to_normal(facing) * 0.7));
        pos.y -= match facing {
            Facing::Up | Facing::Down => 0.125,
            _ => 0.15625,
        };

        let entity = Entity::new(world.clone(), pos, &EntityType::ITEM);
        let item_entity = Arc::new(ItemEntity::new_with_velocity(
            entity,
            event.item,
            event.velocity,
            40,
        ));
        let _exempt = ExemptionScope::enter(Exemption::Items);
        world.spawn_entity(item_entity);
    }
}

impl BlockBehaviour for DropperBlock {
    fn normal_use(&self, args: NormalUseArgs<'_>) -> BlockActionResult {
        if let Some(factory) = self.get_screen_handler_factory(GetScreenHandlerFactoryArgs {
            server: args.server,
            world: args.world,
            block: args.block,
            position: args.position,
            player: args.player,
        }) {
            args.player.increment_stat(
                pumpkin_data::statistic::StatisticCategory::Custom,
                pumpkin_data::statistic::CustomStatistic::InspectDropper as i32,
                1,
            );
            args.player
                .open_handled_screen(factory.as_ref(), Some(*args.position));
        }
        BlockActionResult::Success
    }

    fn get_screen_handler_factory(
        &self,
        args: GetScreenHandlerFactoryArgs<'_>,
    ) -> Option<Box<dyn ScreenHandlerFactory>> {
        let block_entity = open_container(&args)?;
        let inventory = block_entity.get_inventory()?;
        Some(Box::new(DropperScreenFactory(inventory)))
    }

    fn on_place(&self, args: OnPlaceArgs<'_>) -> BlockStateId {
        let mut props = DispenserLikeProperties::default(args.block);
        props.facing = args.player.get_entity().get_facing().opposite();
        props.to_state_id(args.block)
    }

    fn on_neighbor_update(&self, args: OnNeighborUpdateArgs<'_>) {
        let powered = block_receives_redstone_power(args.world, args.position)
            || block_receives_redstone_power(args.world, &args.position.up());

        let state_id = args.world.get_block_state(args.position).id;
        let mut props = DispenserLikeProperties::from_state_id(state_id);

        if powered == props.triggered {
            return;
        }
        if powered != props.triggered
            && !crate::block::blocks::redstone::may_switch(
                args.world,
                args.position,
                state_id,
                powered,
            )
        {
            return;
        }

        if powered && !props.triggered {
            props.triggered = true;
            if args
                .world
                .set_block_state_if(
                    args.position,
                    props.to_state_id(args.block),
                    BlockFlags::NOTIFY_LISTENERS,
                    |current| current == state_id,
                )
                .is_some()
            {
                args.world
                    .schedule_block_tick(args.block, *args.position, 4, TickPriority::Normal);
            }
        } else if !powered && props.triggered {
            props.triggered = false;
            args.world.set_block_state_if(
                args.position,
                props.to_state_id(args.block),
                BlockFlags::NOTIFY_LISTENERS,
                |current| current == state_id,
            );
        }
    }

    fn on_scheduled_tick(&self, args: OnScheduledTickArgs<'_>) {
        let (_block, state) = args.world.get_block_and_state(args.position);
        if let Some(block_entity) = args.world.get_block_entity(args.position) {
            unpack_loot_table(args.world, block_entity.as_ref(), None);
            let Some(dropper) = block_entity.as_any().downcast_ref::<DropperBlockEntity>() else {
                return;
            };

            if let Some((slot_index, item)) = dropper.get_random_slot() {
                let props = DispenserLikeProperties::from_state_id(state.id);
                let direction = props.facing.to_block_direction();
                let target_pos = args.position.offset(direction.to_offset());

                if let Some((container, entity)) = HopperBlockEntity::find_container(
                    args.world,
                    &target_pos,
                    target_pos.to_centered_f64(),
                ) {
                    let moved = args.world.plugin_event(|| {
                        InventoryMoveItemEvent::new(
                            args.world.clone(),
                            (*args.position, None),
                            (target_pos, entity),
                            item.copy_with_count(1),
                            true,
                        )
                    });
                    if moved.as_ref().is_none_or(|event| !event.cancelled) {
                        HopperBlockEntity::move_one(
                            args.world,
                            args.position,
                            dropper,
                            (slot_index, &item),
                            container.as_ref(),
                            Some(direction.opposite()),
                            moved.map(|event| event.item),
                        );
                    }
                    return;
                }

                // No container found, dispense item into the world
                let facing = to_normal(props.facing);
                let rd = rng().random::<f64>().mul_add(0.1, 0.2);

                let velocity = Vector3::new(
                    triangle(&mut rng(), facing.x * rd, 0.017_227_5 * 6.),
                    triangle(&mut rng(), 0.2, 0.017_227_5 * 6.),
                    triangle(&mut rng(), facing.z * rd, 0.017_227_5 * 6.),
                );
                let mut event = BlockDispenseEvent::new(
                    *args.position,
                    args.world.clone(),
                    item.copy_with_count(1),
                    velocity,
                );
                if let Some(server) = args.world.server.upgrade() {
                    event = server.plugin_manager.fire_blocking(&server, event);
                }
                if !event.cancelled
                    && HopperBlockEntity::take_one(dropper, slot_index, &item).is_none()
                {
                    return;
                }

                let sound = if event.cancelled {
                    WorldEvent::SoundDispenserFail
                } else {
                    Self::throw(args.world, args.position, props.facing, event);
                    WorldEvent::SoundDispenserDispense
                };
                args.world.sync_world_event(sound, *args.position, 0);

                args.world.sync_world_event(
                    WorldEvent::ParticlesShootSmoke,
                    *args.position,
                    to_data3d(props.facing),
                );
            } else {
                args.world
                    .sync_world_event(WorldEvent::SoundDispenserFail, *args.position, 0);
            }
        }
    }

    fn get_comparator_output(&self, args: GetComparatorOutputArgs<'_>) -> Option<u8> {
        crate::block::container_comparator_output(&args)
    }
}
