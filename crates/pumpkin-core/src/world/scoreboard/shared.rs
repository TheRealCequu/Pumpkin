use crate::containment::IgnorePoison;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LockResult, Mutex, MutexGuard, PoisonError};

use arc_swap::ArcSwap;
use pumpkin_world::world_info::WorldInfoError;
use pumpkin_world::world_info::data_files::{take_saved_data, write_saved_data};
use uuid::Uuid;

use super::criteria::ObjectivesByCriterion;
use super::saved::SAVE_FILE;
use super::{Criterion, ScoreChange, Scoreboard, ScoreboardTarget, Team, TeamsByMember};

/// The scoreboard of the server.
///
/// The entities of all regions ask for their team many times per tick, so that is answered
/// without the lock.
#[derive(Default)]
pub struct SharedScoreboard {
    board: Mutex<Scoreboard>,
    /// Follows `board`, written with it locked.
    teams: ArcSwap<TeamsByMember>,
    /// Like `teams`, because statistics grow all the time and rarely belong to an objective.
    criteria: ArcSwap<ObjectivesByCriterion>,
    /// Whether there is something that is not in the file.
    changed: AtomicBool,
    saving: Mutex<()>,
}

impl SharedScoreboard {
    #[must_use]
    pub fn load(world_folder: &Path) -> Self {
        let board = take_saved_data(world_folder, SAVE_FILE, |data| {
            Some(Scoreboard::from_nbt(data))
        })
        .unwrap_or_default();
        Self {
            teams: ArcSwap::from_pointee(board.teams_by_member()),
            criteria: ArcSwap::from_pointee(board.objectives_by_criterion()),
            board: Mutex::new(board),
            ..Self::default()
        }
    }

    pub fn save(&self, world_folder: &Path) -> Result<(), WorldInfoError> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.changed.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let data = self.lock_ignore_poison().to_nbt();
        write_saved_data(world_folder, SAVE_FILE, data)
            .inspect_err(|_| self.changed.store(true, Ordering::Release))
    }

    pub fn lock(&self) -> LockResult<ScoreboardGuard<'_>> {
        let guard = |board| ScoreboardGuard {
            board,
            teams: &self.teams,
            criteria: &self.criteria,
            changed: &self.changed,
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

    /// Vanilla `Scoreboard.forAllObjectives`: changes the scores of `holder` that this counts for.
    pub(crate) fn score(
        &self,
        target: &impl ScoreboardTarget,
        criterion: Criterion,
        holder: &str,
        change: ScoreChange,
    ) {
        let criteria = self.criteria.load();
        let Some(objectives) = criteria.get(&criterion) else {
            return;
        };
        let mut board = self.lock_ignore_poison();
        for objective in objectives {
            let old = board.get_score_value(holder, objective);
            let new = match change {
                ScoreChange::Add(amount) => old.unwrap_or(0).wrapping_add(amount),
                ScoreChange::Set(value) => value,
            };
            // Somebody can have removed the objective in the meantime.
            if old != Some(new) && board.get_objective(objective).is_some() {
                board.set_score_value(target, holder, objective, new);
            }
        }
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
    criteria: &'a ArcSwap<ObjectivesByCriterion>,
    changed: &'a AtomicBool,
}

impl Deref for ScoreboardGuard<'_> {
    type Target = Scoreboard;

    fn deref(&self) -> &Scoreboard {
        &self.board
    }
}

impl DerefMut for ScoreboardGuard<'_> {
    fn deref_mut(&mut self) -> &mut Scoreboard {
        self.changed.store(true, Ordering::Release);
        &mut self.board
    }
}

impl Drop for ScoreboardGuard<'_> {
    fn drop(&mut self) {
        if std::mem::take(&mut self.board.teams_changed) {
            self.teams.store(Arc::new(self.board.teams_by_member()));
        }
        if std::mem::take(&mut self.board.criteria_changed) {
            self.criteria
                .store(Arc::new(self.board.objectives_by_criterion()));
        }
    }
}
