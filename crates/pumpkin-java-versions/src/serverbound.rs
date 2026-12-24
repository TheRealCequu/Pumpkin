//! The packets of the players.

use pumpkin_data::packet::serverbound::play;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::{
    Change,
    walk::{Kind, Read, Walk},
};

/// More than the game has.
const MAX_GAME_RULES: i32 = 256;

pub fn play(version: JavaMinecraftVersion, id: i32, body: &[u8]) -> Read<Change> {
    let mut walk = Walk::new(body, false);
    if id == play::SET_GAME_RULE {
        // The name of a rule instead of its number.
        let count = walk.copy_var()?;
        if count > MAX_GAME_RULES {
            return None;
        }
        for _ in 0..count {
            let rule = walk.str()?;
            let number = crate::ids::game_rule(rule)?;
            walk.put_var(number);
            walk.copy_as(Kind::Str)?;
        }
    } else if version >= JavaMinecraftVersion::V_26_4 {
        return Some(Change::Same);
    } else if id == play::CONTAINER_CLICK {
        walk.all(&[Kind::Var, Kind::Var, Kind::Bytes(3), Kind::Var])?;
        for _ in 0..walk.copy_var()? {
            walk.copy(2)?;
            walk.hashed_stack()?;
        }
        walk.hashed_stack()?;
    } else if id == play::SET_CREATIVE_MODE_SLOT {
        walk.copy(2)?;
        walk.copy_as(Kind::LongStack)?;
    } else if id == play::PLAYER_ACTION {
        // The one before the swap of the hands came later.
        const CANCEL_USE_ITEM: i32 = 6;
        let action = walk.var()?;
        walk.put_var(if action >= CANCEL_USE_ITEM {
            action.checked_add(1)?
        } else {
            action
        });
    } else {
        return Some(Change::Same);
    }
    if walk.missing {
        return Some(Change::Drop);
    }
    Some(Change::To(walk.finish().into()))
}
