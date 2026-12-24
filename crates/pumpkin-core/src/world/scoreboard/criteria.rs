use pumpkin_data::statistic::StatisticCategory;
use pumpkin_protocol::java::client::play::RenderType;
use pumpkin_util::text::color::NamedColor;
use rustc_hash::FxHashMap;

use super::Scoreboard;
use crate::entity::player::statistics::stat_id;

/// What sets the scores of an objective by itself, vanilla `ObjectiveCriteria`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Criterion {
    Statistic(StatisticCategory, i32),
    DeathCount,
    PlayerKills,
    AllKills,
    Health,
    Food,
    Air,
    Armor,
    Experience,
    Level,
    TeamKill(NamedColor),
    KilledByTeam(NamedColor),
}

impl Criterion {
    fn from_name(name: &str) -> Option<Self> {
        if let Some((category, stat)) = name.split_once(':') {
            // These identifiers have a dot after the namespace.
            let category = &category.replacen('.', ":", 1);
            let category = StatisticCategory::from_registry_key(category)?;
            let stat = stat_id(category, &stat.replacen('.', ":", 1))?;
            return Some(Self::Statistic(category, stat));
        }
        if let Some(color) = name.strip_prefix("teamkill.") {
            return NamedColor::try_from(color).ok().map(Self::TeamKill);
        }
        if let Some(color) = name.strip_prefix("killedByTeam.") {
            return NamedColor::try_from(color).ok().map(Self::KilledByTeam);
        }
        match name {
            "deathCount" => Some(Self::DeathCount),
            "playerKillCount" => Some(Self::PlayerKills),
            "totalKillCount" => Some(Self::AllKills),
            "health" => Some(Self::Health),
            "food" => Some(Self::Food),
            "air" => Some(Self::Air),
            "armor" => Some(Self::Armor),
            "xp" => Some(Self::Experience),
            "level" => Some(Self::Level),
            _ => None,
        }
    }
}

/// How an objective with this criterion is shown, `None` when there is no such criterion.
pub fn default_render_type(criterion: &str) -> Option<RenderType> {
    match criterion {
        "dummy" | "trigger" => Some(RenderType::Integer),
        _ => Criterion::from_name(criterion).map(|criterion| match criterion {
            Criterion::Health => RenderType::Hearts,
            _ => RenderType::Integer,
        }),
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ScoreChange {
    Add(i32),
    Set(i32),
}

pub(super) type ObjectivesByCriterion = FxHashMap<Criterion, Vec<String>>;

impl Scoreboard {
    pub(super) fn objectives_by_criterion(&self) -> ObjectivesByCriterion {
        let mut objectives = ObjectivesByCriterion::default();
        for (name, objective) in &self.objectives {
            if let Some(criterion) = Criterion::from_name(&objective.criterion) {
                objectives.entry(criterion).or_default().push(name.clone());
            }
        }
        objectives
    }
}
