//! Events of what players do with item frames, paintings, armour stands, shears and buckets. `InteractionEvents.java` is the other half.

use std::sync::Arc;

use pumpkin_core::{
    entity::EntityBase,
    plugin::{
        entity::entity_place::EntityPlaceEvent,
        hanging::{HangingBreakCause, HangingBreakEvent, HangingPlaceEvent},
        player::{
            player_armor_stand_manipulate::PlayerArmorStandManipulateEvent,
            player_bucket_entity::PlayerBucketEntityEvent,
            player_item_frame_change::{ItemFrameChangeAction, PlayerItemFrameChangeEvent},
            player_shear_entity::PlayerShearEntityEvent,
        },
    },
};
use pumpkin_data::damage::DamageType;
use pumpkin_util::Hand;

use super::{
    Connection, JavaEvent,
    block::at,
    entity::{find, source},
    listen,
};
use crate::{
    calls::{entity::state, itemstack},
    host::access::{finish_spawning, start_spawning},
    proto::patchbukkit::{
        entity::EntityState,
        events::{self, DamageSource, Event, event::Data},
    },
};

pub const EVENTS: &[Connection] = &[
    (
        "org.bukkit.event.entity.EntityPlaceEvent",
        listen::<EntityPlaceEvent>,
    ),
    (
        "org.bukkit.event.hanging.HangingBreakEvent",
        listen::<HangingBreakEvent>,
    ),
    (
        "org.bukkit.event.hanging.HangingBreakByEntityEvent",
        listen::<HangingBreakEvent>,
    ),
    (
        "org.bukkit.event.hanging.HangingPlaceEvent",
        listen::<HangingPlaceEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerArmorStandManipulateEvent",
        listen::<PlayerArmorStandManipulateEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerBucketEntityEvent",
        listen::<PlayerBucketEntityEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerBucketFishEvent",
        listen::<PlayerBucketEntityEvent>,
    ),
    (
        "org.bukkit.event.player.PlayerShearEntityEvent",
        listen::<PlayerShearEntityEvent>,
    ),
    (
        "io.papermc.paper.event.player.PlayerItemFrameChangeEvent",
        listen::<PlayerItemFrameChangeEvent>,
    ),
];

fn by_id(id: i32) -> Option<EntityState> {
    find(None, id).map(|entity| state(entity.as_ref()))
}

/// The state of an entity that isn't in the world yet. Its event has to call [`finish_spawning`].
pub(super) fn new_entity(entity: &Arc<dyn EntityBase>) -> EntityState {
    start_spawning(entity.clone());
    state(entity.as_ref())
}

/// What hit an entity. `None` if it wasn't hit.
fn hit(
    entity: &dyn EntityBase,
    damage_type: Option<&DamageType>,
    direct: Option<&Arc<dyn EntityBase>>,
    causing: Option<&Arc<dyn EntityBase>>,
) -> Option<DamageSource> {
    damage_type.map(|damage_type| source(entity, damage_type, direct, causing, None))
}

fn off_hand(hand: Hand) -> bool {
    hand == Hand::Left
}

/// An event that a plugin can only cancel.
macro_rules! cancel_only {
    () => {
        fn apply(&mut self, cancelled: bool, _data: Data) {
            self.cancelled = cancelled;
        }
    };
}

impl JavaEvent for HangingBreakEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::HangingBreak(events::HangingBreakEvent {
                entity: Some(state(self.entity.as_ref())),
                cause: match self.cause {
                    HangingBreakCause::Entity => "ENTITY",
                    HangingBreakCause::Explosion => "EXPLOSION",
                    HangingBreakCause::Obstruction => "OBSTRUCTION",
                    HangingBreakCause::Physics => "PHYSICS",
                    HangingBreakCause::Default => "DEFAULT",
                }
                .to_owned(),
                source: hit(
                    self.entity.as_ref(),
                    self.damage_type.as_ref(),
                    self.remover.as_ref(),
                    self.causing_entity.as_ref(),
                ),
            })),
        })
    }

    cancel_only!();
}

impl JavaEvent for HangingPlaceEvent {
    fn to_java(&self) -> Option<Event> {
        let world = self.entity.get_entity().world.load();
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::HangingPlace(events::HangingPlaceEvent {
                entity: Some(new_entity(&self.entity)),
                player_uuid: self
                    .player
                    .as_ref()
                    .map(|player| player.gameprofile.id.into()),
                block: Some(at(&world, self.block_pos)),
                face: self.block_face.map(|face| face.to_index().into()),
                off_hand: off_hand(self.hand),
                item: self.item.as_ref().map(itemstack::to_java),
            })),
        })
    }

    cancel_only!();

    fn finish(&self) {
        finish_spawning(self.entity.as_ref());
    }
}

impl JavaEvent for EntityPlaceEvent {
    fn to_java(&self) -> Option<Event> {
        let entity = self.entity.as_ref()?;
        let world = entity.get_entity().world.load();
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::EntityPlace(events::EntityPlaceEvent {
                entity: Some(new_entity(entity)),
                player_uuid: self
                    .player
                    .as_ref()
                    .map(|player| player.gameprofile.id.into()),
                block: Some(at(&world, self.block_pos)),
                face: self.block_face.to_index().into(),
                off_hand: off_hand(self.hand),
            })),
        })
    }

    cancel_only!();

    fn finish(&self) {
        if let Some(entity) = &self.entity {
            finish_spawning(entity.as_ref());
        }
    }
}

impl JavaEvent for PlayerArmorStandManipulateEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerArmorStandManipulate(
                events::PlayerArmorStandManipulateEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    armor_stand: Some(by_id(self.armor_stand_id)?),
                    slot: self.equipment_slot.to_name().clone().into_owned(),
                    off_hand: off_hand(self.hand),
                    player_item: Some(itemstack::to_java(&self.player_item)),
                    armor_stand_item: Some(itemstack::to_java(&self.armor_stand_item)),
                },
            )),
        })
    }

    cancel_only!();
}

impl JavaEvent for PlayerItemFrameChangeEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerItemFrameChange(
                events::PlayerItemFrameChangeEvent {
                    player_uuid: Some(self.player.gameprofile.id.into()),
                    frame: Some(state(self.frame.as_ref())),
                    item: Some(itemstack::to_java(&self.item)),
                    action: match self.action {
                        ItemFrameChangeAction::Place => "PLACE",
                        ItemFrameChangeAction::Remove => "REMOVE",
                        ItemFrameChangeAction::Rotate => "ROTATE",
                    }
                    .to_owned(),
                },
            )),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerItemFrameChange(data) = data
            && let Some(item) = data.item
            && let Ok(item) = itemstack::from_java(&item)
        {
            self.item = item;
        }
    }
}

impl JavaEvent for PlayerShearEntityEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerShearEntity(events::PlayerShearEntityEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                entity: Some(by_id(self.entity_id)?),
                item: Some(itemstack::to_java(&self.item)),
                off_hand: self.hand == 1,
                drops: self.drops.iter().map(itemstack::to_java).collect(),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerShearEntity(data) = data
            && let Ok(drops) = data.drops.iter().map(itemstack::from_java).collect()
        {
            self.drops = drops;
        }
    }
}

impl JavaEvent for PlayerBucketEntityEvent {
    fn to_java(&self) -> Option<Event> {
        Some(Event {
            cancelled: self.cancelled,
            data: Some(Data::PlayerBucketEntity(events::PlayerBucketEntityEvent {
                player_uuid: Some(self.player.gameprofile.id.into()),
                entity: Some(by_id(self.entity_id)?),
                original_bucket: Some(itemstack::to_java(&self.original_bucket)),
                entity_bucket: Some(itemstack::to_java(&self.entity_bucket)),
                off_hand: off_hand(self.hand),
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::PlayerBucketEntity(data) = data
            && let Some(bucket) = data.entity_bucket
            && let Ok(bucket) = itemstack::from_java(&bucket)
        {
            self.entity_bucket = bucket;
        }
    }
}
