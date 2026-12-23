//! Asks the plugins before something in the world changes a block by itself.
//!
//! Nothing is asked and read while no plugin listens. A `None` or `false` means that the block has to
//! stay as it is: a plugin is against the change, or the block is another one since the plugins ran.

use std::{cell::Cell, sync::Arc};

use pumpkin_data::{Block, BlockStateId, configured_feature::ConfiguredFeature};
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::world::BlockFlags;

use super::World;
use crate::{
    entity::{Entity, EntityBase, player::Player},
    plugin::api::events::{
        Cancellable, Payload,
        block::{
            block_fade::BlockFadeEvent, block_form::BlockFormEvent, block_grow::BlockGrowEvent,
            block_spread::BlockSpreadEvent,
        },
        entity::{
            entity_change_block::EntityChangeBlockEvent, entity_interact::EntityInteractEvent,
        },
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

impl World {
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

    /// An entity of this world changes the block at `position` to `new`.
    pub fn entity_may_change_block(
        &self,
        entity: &Entity,
        position: &BlockPos,
        new: BlockStateId,
    ) -> bool {
        self.ask_about_block(
            position,
            new,
            |_| {
                EntityChangeBlockEvent::new(
                    entity.entity_id,
                    self.get_entity_by_id(entity.entity_id),
                    *position,
                    new,
                )
            },
            |_| new,
        )
        .is_some()
    }

    /// Like [`Self::entity_may_change_block`] for the entity that the block becomes.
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
        !self.cancelled_by_plugin(|| EntityInteractEvent::new(entity_id, *position))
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
