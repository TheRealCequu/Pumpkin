use std::{cell::RefCell, mem};

use super::Player;
use crate::containment::contain;

type Call = Box<dyn FnOnce(&Player) + Send>;

pub(crate) struct Held {
    player: i32,
    levels: i32,
    calls: Vec<Call>,
}

thread_local! {
    static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Holds back what a screen handler does to its player, like dropping items, until this is dropped.
///
/// Those calls fire events, and a listener may need the screen handler. Create this before locking
/// the screen handler, so that it is dropped after the lock.
#[must_use]
pub struct HeldCalls<'a> {
    /// `None` when an outer one already holds back the calls.
    player: Option<&'a Player>,
    asks_about_result: bool,
}

impl<'a> HeldCalls<'a> {
    pub fn start(player: &'a Player) -> Self {
        let is_outermost = HELD.with_borrow_mut(|held| {
            let is_outermost = held.is_none();
            if is_outermost {
                *held = Some(Held {
                    player: player.entity_id(),
                    levels: 0,
                    calls: Vec::new(),
                });
            }
            is_outermost
        });
        Self {
            player: is_outermost.then_some(player),
            asks_about_result: true,
        }
    }

    /// For a caller that calls [`Player::ask_about_result`] itself, later on.
    pub fn start_quietly(player: &'a Player) -> Self {
        let mut held = Self::start(player);
        held.asks_about_result = false;
        held
    }
}

impl Drop for HeldCalls<'_> {
    fn drop(&mut self) {
        let Some(player) = self.player else { return };
        let held = HELD.take();
        for call in held.into_iter().flat_map(|held| held.calls) {
            // A second panic that leaves this while the first one unwinds would abort the process.
            if std::thread::panicking() {
                let _ = contain("a held back call after a panic", || call(player));
            } else {
                call(player);
            }
        }
        if self.asks_about_result && !std::thread::panicking() {
            player.ask_about_result();
        }
    }
}

/// Exchanges what this thread holds back, for a thread that lends its work to another one.
pub(crate) fn swap(other: &mut Option<Held>) {
    HELD.with_borrow_mut(|held| mem::swap(held, other));
}

/// Whether the calls of `player` are held back on this thread.
pub(super) fn is_held(player: &Player) -> bool {
    HELD.with_borrow(|held| {
        held.as_ref()
            .is_some_and(|held| held.player == player.entity_id())
    })
}

/// Runs `call` at once, or later when the calls of `player` are held back.
pub(crate) fn call_or_hold(player: &Player, call: impl FnOnce(&Player) + Send + 'static) {
    if !is_held(player) {
        call(player);
        return;
    }
    HELD.with_borrow_mut(|held| {
        if let Some(held) = held {
            held.calls.push(Box::new(call));
        }
    });
}

/// The experience levels that held back calls still add to `player`.
pub(super) fn held_levels(player: &Player) -> i32 {
    HELD.with_borrow(|held| {
        held.as_ref()
            .filter(|held| held.player == player.entity_id())
            .map_or(0, |held| held.levels)
    })
}

/// Lets [`held_levels`] count `levels` that a held back call adds.
pub(super) fn count_held_levels(levels: i32) {
    HELD.with_borrow_mut(|held| {
        if let Some(held) = held {
            held.levels += levels;
        }
    });
}
