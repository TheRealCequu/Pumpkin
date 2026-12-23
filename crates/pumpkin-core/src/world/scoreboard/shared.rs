use crate::containment::IgnorePoison;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, LockResult, Mutex, MutexGuard, PoisonError};

use arc_swap::ArcSwap;
use uuid::Uuid;

use super::{Scoreboard, Team, TeamsByMember};

/// The scoreboard of the server.
///
/// The entities of all regions ask for their team many times per tick, so that is answered
/// without the lock.
#[derive(Default)]
pub struct SharedScoreboard {
    board: Mutex<Scoreboard>,
    /// Follows `board`, written with it locked.
    teams: ArcSwap<TeamsByMember>,
}

impl SharedScoreboard {
    pub fn lock(&self) -> LockResult<ScoreboardGuard<'_>> {
        let guard = |board| ScoreboardGuard {
            board,
            teams: &self.teams,
        };
        self.board
            .lock()
            .ignore_poison()
            .map(guard)
            .map_err(|error| PoisonError::new(guard(error.into_inner())))
    }

    pub fn lock_ignore_poison(&self) -> ScoreboardGuard<'_> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The team of a player, as of the last time the lock was released.
    #[must_use]
    pub fn player_team(&self, name: &str) -> Option<Arc<Team>> {
        self.teams.load().get(name).cloned()
    }

    /// The team of any other entity, like [`Self::player_team`].
    #[must_use]
    pub fn entity_team(&self, uuid: Uuid) -> Option<Arc<Team>> {
        let teams = self.teams.load();
        if teams.is_empty() {
            return None;
        }
        let name = &mut Uuid::encode_buffer();
        teams.get(&*uuid.hyphenated().encode_lower(name)).cloned()
    }
}

pub struct ScoreboardGuard<'a> {
    board: MutexGuard<'a, Scoreboard>,
    teams: &'a ArcSwap<TeamsByMember>,
}

impl Deref for ScoreboardGuard<'_> {
    type Target = Scoreboard;

    fn deref(&self) -> &Scoreboard {
        &self.board
    }
}

impl DerefMut for ScoreboardGuard<'_> {
    fn deref_mut(&mut self) -> &mut Scoreboard {
        &mut self.board
    }
}

impl Drop for ScoreboardGuard<'_> {
    fn drop(&mut self) {
        if std::mem::take(&mut self.board.teams_changed) {
            self.teams.store(Arc::new(self.board.teams_by_member()));
        }
    }
}
