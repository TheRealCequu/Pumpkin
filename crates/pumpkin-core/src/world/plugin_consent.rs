//! Asks the plugins before something in the world changes a block by itself.
//!
//! Nothing is asked and read while no plugin listens. A `None` or `false` means that the block has to
//! stay as it is: a plugin is against the change, or the block is another one since the plugins ran.

use std::{cell::Cell, sync::Arc};

use pumpkin_data::{
    Block, BlockStateId, configured_feature::ConfiguredFeature, item_stack::ItemStack,
};
use pumpkin_util::{Hand, math::position::BlockPos};
use pumpkin_world::{clip::BlockHitResult, world::BlockFlags};

use super::World;
use crate::{
    block::entities::hopper::ContainerPlace,
    entity::{Entity, EntityBase, player::Player},
    plugin::api::events::{
        Cancellable, Payload,
        block::{
            block_fade::BlockFadeEvent, block_form::BlockFormEvent, block_grow::BlockGrowEvent,
            block_place::BlockPlaceEvent, block_spread::BlockSpreadEvent,
            entity_block_form::EntityBlockFormEvent,
        },
        entity::{
            entity_change_block::EntityChangeBlockEvent, entity_interact::EntityInteractEvent,
        },
        inventory::inventory_move_item::InventoryMoveItemEvent,
        player::player_interact_event::{InteractAction, PlayerInteractEvent},
        world::{
            portal_create::{PortalCreateEvent, PortalCreateReason, PortalType},
            structure_grow::{StructureGrowEvent, TreeType},
        },
    },
};

std::thread_local! {
    /// The entity that places fire on this thread, see [`World::lit_by`].
    static LIGHTER: Cell<Option<i32>> = const { Cell::new(None) };
}

/// What the plugins say about items on their way from one container into another.
pub enum ItemMove {
    Unchanged,
    /// The target gets this instead, and the source still gives what it wanted to give.
    Replaced(ItemStack),
    Refused,
}

impl World {
    /// Asks about `count` items of the stack that a block pushes into a container.
    pub(crate) fn item_move(
        self: &Arc<Self>,
        source: BlockPos,
        target: ContainerPlace,
        stack: &ItemStack,
        count: u8,
    ) -> ItemMove {
        let Some(event) = self.plugin_event(|| {
            InventoryMoveItemEvent::new(
                self.clone(),
                (source, None),
                target,
                stack.copy_with_count(count),
                true,
            )
        }) else {
            return ItemMove::Unchanged;
        };
        if event.cancelled {
            ItemMove::Refused
        } else if event.item.item_count == count && event.item.are_items_and_components_equal(stack)
        {
            ItemMove::Unchanged
        } else {
            ItemMove::Replaced(event.item)
        }
    }

    /// Places fire in the name of an entity, so that the event of a portal can name it.
    pub(crate) fn lit_by<R>(entity_id: i32, place: impl FnOnce() -> R) -> R {
        let outer = LIGHTER.replace(Some(entity_id));
        let result = place();
        LIGHTER.set(outer);
        result
    }

    pub(crate) fn lighter() -> Option<i32> {
        LIGHTER.get()
    }

    /// `new` where no plugin listens, else what `result` takes from the event.
    fn ask_about_block<E: Payload + Cancellable + 'static>(
        &self,
        position: &BlockPos,
        new: BlockStateId,
        event: impl FnOnce(BlockStateId) -> E,
        result: impl FnOnce(&E) -> BlockStateId,
    ) -> Option<BlockStateId> {
        let mut old = None;
        let Some(event) = self.plugin_event(|| {
            let state = self.get_block_state_id(position);
            old = Some(state);
            event(state)
        }) else {
            return Some(new);
        };
        (!event.cancelled() && old == Some(self.get_block_state_id(position)))
            .then(|| result(&event))
    }

    /// The block melts, dries out, dies or goes out.
    pub fn may_fade(self: &Arc<Self>, position: &BlockPos, new: BlockStateId) -> bool {
        self.ask_about_block(
            position,
            new,
            |old| BlockFadeEvent::new(self.clone(), *position, old.to_block(), new),
            |_| new,
        )
        .is_some()
    }

    /// The state that a plant gets when it grows.
    pub fn grown_state(
        self: &Arc<Self>,
        position: &BlockPos,
        new: BlockStateId,
    ) -> Option<BlockStateId> {
        self.ask_about_block(
            position,
            new,
            |old| {
                BlockGrowEvent::new(
                    self.clone(),
                    old.to_block(),
                    old,
                    new.to_block(),
                    new,
                    *position,
                )
            },
            |event| event.new_state_id,
        )
    }

    /// Lets a plant grow, if the plugins allow it. Whether they do.
    pub fn grow_block(
        self: &Arc<Self>,
        position: &BlockPos,
        new: BlockStateId,
        flags: BlockFlags,
    ) -> bool {
        self.grown_state(position, new)
            .inspect(|state| {
                self.set_block_state(position, *state, flags);
            })
            .is_some()
    }

    /// Like [`Self::grow_block`] for a block that spreads from `source` to `position`.
    pub fn spread_block(
        self: &Arc<Self>,
        source: &BlockPos,
        position: &BlockPos,
        new: BlockStateId,
        flags: BlockFlags,
    ) -> bool {
        self.spread_state(source, position, new)
            .inspect(|state| {
                self.set_block_state(position, *state, flags);
            })
            .is_some()
    }

    /// Like [`Self::grow_block`] for a block that the world forms.
    pub fn form_block(
        self: &Arc<Self>,
        position: &BlockPos,
        new: BlockStateId,
        flags: BlockFlags,
    ) -> bool {
        self.formed_state(position, new)
            .inspect(|state| {
                self.set_block_state(position, *state, flags);
            })
            .is_some()
    }

    /// Like [`Self::grow_block`] for a block that melts, dries out, dies or goes out.
    pub fn fade_block(
        self: &Arc<Self>,
        position: &BlockPos,
        new: BlockStateId,
        flags: BlockFlags,
    ) -> bool {
        let fades = self.may_fade(position, new);
        if fades {
            self.set_block_state(position, new, flags);
        }
        fades
    }

    /// The state that a block gets when it spreads from `source` to `position`.
    pub fn spread_state(
        self: &Arc<Self>,
        source: &BlockPos,
        position: &BlockPos,
        new: BlockStateId,
    ) -> Option<BlockStateId> {
        self.ask_about_block(
            position,
            new,
            |_| BlockSpreadEvent::new(*source, *position, self.clone(), new),
            |event| event.new_state_id,
        )
    }

    /// The state that a block gets when the world forms it, like concrete or snow.
    pub fn formed_state(
        self: &Arc<Self>,
        position: &BlockPos,
        new: BlockStateId,
    ) -> Option<BlockStateId> {
        self.ask_about_block(
            position,
            new,
            |_| BlockFormEvent::new(self.clone(), *position, new.to_block(), new),
            |event| event.new_state_id,
        )
    }

    /// Like [`Self::formed_state`] for a block that forms because of what `entity` does.
    pub fn entity_formed_state(
        self: &Arc<Self>,
        entity: &Arc<dyn EntityBase>,
        position: &BlockPos,
        new: BlockStateId,
    ) -> Option<BlockStateId> {
        self.ask_about_block(
            position,
            new,
            |_| EntityBlockFormEvent::new(entity.clone(), *position, self.clone(), new),
            |event| event.new_state_id,
        )
    }

    /// An entity of this world changes the block at `position` to `new`.
    pub fn entity_may_change_block(
        &self,
        entity: &Entity,
        position: &BlockPos,
        new: BlockStateId,
    ) -> bool {
        self.entity_may_change_block_unless(entity, position, new, false)
    }

    /// Like [`Self::entity_may_change_block`]. What is `refused`, for example because mobs may not
    /// change blocks, only happens if a plugin allows it.
    pub fn entity_may_change_block_unless(
        &self,
        entity: &Entity,
        position: &BlockPos,
        new: BlockStateId,
        refused: bool,
    ) -> bool {
        let mut asked = false;
        self.ask_about_block(
            position,
            new,
            |_| {
                asked = true;
                let mut event = EntityChangeBlockEvent::new(
                    entity.entity_id,
                    self.get_entity_by_id(entity.entity_id),
                    *position,
                    new,
                );
                event.cancelled = refused;
                event
            },
            |_| new,
        )
        .is_some()
            && (asked || !refused)
    }

    /// Like [`Self::entity_may_change_block_unless`] for a block that breaks. Water in it stays.
    pub fn entity_may_break_block(
        &self,
        entity: &Entity,
        position: &BlockPos,
        refused: bool,
    ) -> bool {
        let left = if self.get_block_state_id(position).is_waterlogged() {
            Block::WATER.default_state.id
        } else {
            BlockStateId::AIR
        };
        self.entity_may_change_block_unless(entity, position, left, refused)
    }

    /// Like [`Self::entity_may_change_block`] for an entity that is not in the world yet, like the
    /// one that a falling block becomes.
    pub fn block_may_fall(
        &self,
        falling: &Arc<dyn EntityBase>,
        position: &BlockPos,
        new: BlockStateId,
    ) -> bool {
        self.ask_about_block(
            position,
            new,
            |_| {
                EntityChangeBlockEvent::new(
                    falling.get_entity().entity_id,
                    Some(falling.clone()),
                    *position,
                    new,
                )
            },
            |_| new,
        )
        .is_some()
    }

    /// An entity that is no player steps on a block or touches it, and something happens.
    pub fn entity_may_use_block(&self, entity_id: i32, position: &BlockPos) -> bool {
        self.unchanged_after_event(position, || EntityInteractEvent::new(entity_id, *position))
    }

    /// Anyone steps on a block or touches it without a click, and something happens.
    pub fn may_trigger_block(&self, entity: &dyn EntityBase, position: &BlockPos) -> bool {
        let Some(player) = entity.get_player() else {
            return self.entity_may_use_block(entity.get_entity().entity_id, position);
        };
        if !self
            .server
            .upgrade()
            .is_some_and(|server| server.plugin_manager.has_handlers::<PlayerInteractEvent>())
        {
            return true;
        }
        let Some(player) = self.get_player_by_uuid(player.gameprofile.id) else {
            return true;
        };
        self.unchanged_after_event(position, || {
            PlayerInteractEvent::new(
                &player,
                InteractAction::Physical,
                self.get_block(position),
                Some(*position),
                None,
                Hand::Right,
            )
        })
    }

    /// An item is used on a fluid, which only its own look at the world finds.
    pub(crate) fn may_click_fluid(
        &self,
        player: &Player,
        hand: Hand,
        hit: &BlockHitResult,
    ) -> bool {
        let position = &hit.block_pos;
        let Some(player) = self.get_player_by_uuid(player.gameprofile.id) else {
            return false;
        };
        self.plugin_event(|| {
            PlayerInteractEvent::new(
                &player,
                InteractAction::RightClickBlock,
                self.get_block(position),
                Some(*position),
                Some(hit.direction),
                hand,
            )
        })
        .is_none_or(|event| !event.denies_block())
    }

    /// Places what stands on a fluid, like a lily pad. `false`: nothing has changed.
    pub(crate) fn place_above_fluid(
        self: &Arc<Self>,
        player: &Player,
        hand: Hand,
        block: &'static Block,
        position: &BlockPos,
        replaced: BlockStateId,
    ) -> bool {
        let Some(player) = self.get_player_by_uuid(player.gameprofile.id) else {
            return false;
        };
        if !self.put_placed_block(position, replaced, block.default_state.id) {
            return false;
        }
        let event = self.plugin_event(|| {
            BlockPlaceEvent::new(
                player, block, block, *position, true, replaced, *position, hand, None,
            )
        });
        if event.is_some_and(|event| event.cancelled || !event.can_build) {
            self.take_placed_block_back(position, replaced);
            return false;
        }
        // A listener that puts another block there has told the neighbours itself.
        let standing = self.get_block_state_id(position);
        if standing.to_block() == block {
            self.announce_placed_block(position, replaced, standing);
        }
        true
    }

    /// Whether the plugins allow the event and the block is still the one that they were asked about.
    pub(crate) fn unchanged_after_event<E: Payload + Cancellable + 'static>(
        &self,
        position: &BlockPos,
        event: impl FnOnce() -> E,
    ) -> bool {
        let mut old = None;
        self.plugin_event(|| {
            old = Some(self.get_block_state_id(position));
            event()
        })
        .is_none_or(|event| !event.cancelled() && old == Some(self.get_block_state_id(position)))
    }

    /// Lets a tree or a huge mushroom grow, if the plugins allow it. Whether it stands.
    pub fn grow_structure(
        self: &Arc<Self>,
        position: &BlockPos,
        species: TreeType,
        bone_meal: bool,
        player: Option<&Player>,
        grow: impl FnOnce() -> Option<ConfiguredFeature>,
    ) -> bool {
        let Some(server) = self
            .server
            .upgrade()
            .filter(|server| server.plugin_manager.has_handlers::<StructureGrowEvent>())
        else {
            return grow().is_some();
        };
        self.change_blocks_if_allowed(grow, |feature, blocks| {
            let event = server.plugin_manager.fire_blocking(
                &server,
                StructureGrowEvent::new(
                    self.clone(),
                    *position,
                    species,
                    feature.as_ref().map(ConfiguredFeature::to_name),
                    bone_meal,
                    player.and_then(|player| self.get_player_by_uuid(player.gameprofile.id)),
                    std::mem::take(blocks),
                ),
            );
            *blocks = event.blocks;
            !event.cancelled
        })
        .flatten()
        .is_some()
    }

    /// Places the blocks of a nether portal, if the plugins allow it.
    pub fn place_portal(
        self: &Arc<Self>,
        position: BlockPos,
        reason: PortalCreateReason,
        entity_id: Option<i32>,
        blocks: Vec<(BlockPos, BlockStateId)>,
    ) -> bool {
        if self.cancelled_by_plugin(|| {
            PortalCreateEvent::new(
                self.clone(),
                position,
                PortalType::Nether,
                reason,
                entity_id,
                blocks.clone(),
            )
        }) {
            return false;
        }
        for (at, state) in blocks {
            let portal = state.to_block() == &Block::NETHER_PORTAL;
            self.set_block_state(
                &at,
                state,
                if portal {
                    BlockFlags::NOTIFY_LISTENERS | BlockFlags::UPDATE_KNOWN_SHAPE
                } else {
                    BlockFlags::NOTIFY_ALL
                },
            );
            if portal {
                self.portal_poi
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .add_portal(at);
            }
        }
        true
    }

    /// Runs `work` and shows the changed blocks to `ask`, which gets them while the old blocks are in
    /// the world. It may take some from the list, they are undone, and change or add others.
    /// `None`: everything is undone, or plugins were against what the work itself asked them about.
    ///
    /// Only for work that changes blocks and drops items, and does nothing else.
    pub(crate) fn change_blocks_if_allowed<R>(
        self: &Arc<Self>,
        work: impl FnOnce() -> R,
        ask: impl FnOnce(&R, &mut Vec<(BlockPos, BlockStateId)>) -> bool,
    ) -> Option<R> {
        let (result, recorded) = Self::recording_changes(work);
        let changes = recorded.blocks;
        let drop_items = || {
            for (position, stack) in recorded.drops {
                self.spawn_item_at(position, stack);
            }
        };
        if changes.is_empty() {
            if recorded.refused {
                return None;
            }
            drop_items();
            return Some(result);
        }
        let mut before: Vec<(BlockPos, BlockStateId)> = Vec::new();
        for change in &changes {
            match before.iter_mut().find(|(at, _)| *at == change.position) {
                Some((_, state)) => *state = change.new,
                None => before.push((change.position, change.new)),
            }
        }
        // The plugins see the old blocks, but a block entity would lose what it has.
        let shows_old_blocks = !changes
            .iter()
            .any(|change| change.new.to_block().has_block_entity());
        if shows_old_blocks {
            self.take_changes_back(&changes);
        }
        let mut blocks = before.clone();
        if !ask(&result, &mut blocks) {
            if !shows_old_blocks {
                self.take_changes_back(&changes);
            }
            self.send_changes_back(&changes);
            Self::record_refusal();
            return None;
        }
        let (kept, refused): (Vec<_>, Vec<_>) = changes
            .into_iter()
            .partition(|change| blocks.iter().any(|(at, _)| *at == change.position));
        if shows_old_blocks {
            self.make_changes_again(&kept);
        } else {
            self.take_changes_back(&refused);
        }
        self.send_changes_back(&refused);
        Self::record_changes(kept);
        for changed in &blocks {
            if !before.contains(changed) {
                self.set_block_state(&changed.0, changed.1, BlockFlags::NOTIFY_ALL);
            }
        }
        drop_items();
        Some(result)
    }
}
