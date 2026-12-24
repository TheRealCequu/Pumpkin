//! Players that are not in a world: those who are logging in and those who are leaving.
//!
//! Plugins get events for them, and in these events a player has to answer like any other.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};

use pumpkin_core::entity::player::Player;
use uuid::Uuid;

use super::lock;

struct Known {
    player: Weak<Player>,
    /// Whether the plugins heard that the player joined.
    joined: bool,
}

static KNOWN: LazyLock<Mutex<HashMap<Uuid, Known>>> = LazyLock::new(Mutex::default);

/// `player` is logging in.
pub fn log_in(player: &Arc<Player>) {
    let mut known = lock(&KNOWN);
    // Those whose login came to nothing.
    known.retain(|_, known| known.player.strong_count() > 0);
    known.insert(
        player.gameprofile.id,
        Known {
            player: Arc::downgrade(player),
            joined: false,
        },
    );
}

pub fn join(player: &Arc<Player>) {
    lock(&KNOWN).insert(
        player.gameprofile.id,
        Known {
            player: Arc::downgrade(player),
            joined: true,
        },
    );
}

pub fn has_joined(player: &Arc<Player>) -> bool {
    lock(&KNOWN)
        .get(&player.gameprofile.id)
        .is_some_and(|known| known.joined && is(&known.player, player))
}

/// Forgets `player`, but not another session of the same player.
pub fn leave(player: &Arc<Player>) {
    let mut known = lock(&KNOWN);
    if known
        .get(&player.gameprofile.id)
        .is_some_and(|known| is(&known.player, player))
    {
        known.remove(&player.gameprofile.id);
    }
}

#[must_use]
pub fn find(id: Uuid) -> Option<Arc<Player>> {
    lock(&KNOWN).get(&id)?.player.upgrade()
}

/// Like [`find`], by the number of the entity.
#[must_use]
pub fn find_entity(id: i32) -> Option<Arc<Player>> {
    lock(&KNOWN)
        .values()
        .filter_map(|known| known.player.upgrade())
        .find(|player| player.entity_id() == id)
}

fn is(known: &Weak<Player>, player: &Arc<Player>) -> bool {
    std::ptr::eq(known.as_ptr(), Arc::as_ptr(player))
}
