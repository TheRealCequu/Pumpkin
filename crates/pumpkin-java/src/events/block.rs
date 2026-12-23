//! Events of blocks. `BlockEvents.java` is the other half.

use pumpkin_core::plugin::block::block_break::BlockBreakEvent;

use super::{JavaEvent, listen};
use crate::proto::patchbukkit::events::{self, Event, event::Data};

pub fn connect(class: &str) -> bool {
    match class {
        "org.bukkit.event.block.BlockBreakEvent" => listen::<BlockBreakEvent>(),
        _ => return false,
    }
    true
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
                drop: self.drop,
            })),
        })
    }

    fn apply(&mut self, cancelled: bool, data: Data) {
        self.cancelled = cancelled;
        if let Data::BlockBreak(data) = data {
            self.exp = data.exp;
            self.drop = data.drop;
        }
    }
}
