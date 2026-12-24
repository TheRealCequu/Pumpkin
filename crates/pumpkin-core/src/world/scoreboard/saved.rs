//! The scoreboard as vanilla keeps it in `data/minecraft/scoreboard.dat`.

use pumpkin_data::scoreboard::ScoreboardDisplaySlot;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::{NumberFormat, codec::var_int::VarInt, java::client::play::RenderType};
use pumpkin_util::text::{TextComponent, color::NamedColor};
use pumpkin_util::version::JavaMinecraftVersion;
use rustc_hash::FxHashMap;
use std::sync::Arc;
use tracing::warn;

use super::{
    CollisionRule, NameTagVisibility, Scoreboard, ScoreboardObjective, ScoreboardScore, Team,
};
use crate::command::commands::scoreboard::DISPLAY_SLOTS;

pub const SAVE_FILE: &str = "scoreboard.dat";

/// What objectives and teams were read from. They have values that nothing here uses yet, and
/// those are saved again.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub objectives: FxHashMap<String, NbtCompound>,
    pub teams: FxHashMap<String, NbtCompound>,
    /// By objective and name, only the scores with a text or format that can't be read here.
    pub scores: FxHashMap<(String, String), NbtCompound>,
}

impl Scoreboard {
    /// Vanilla `ServerScoreboard.load`
    #[must_use]
    pub fn from_nbt(data: &NbtCompound) -> Self {
        let mut board = Self::default();
        for entry in compounds(data, "Objectives") {
            if let Some(objective) = read_objective(entry) {
                let name = objective.name.clone();
                board.sources.objectives.insert(name.clone(), entry.clone());
                board.objectives.insert(name, objective);
            }
        }
        let mut lost = 0;
        for entry in compounds(data, "PlayerScores") {
            match read_score(entry) {
                Some(score) if board.objectives.contains_key(&score.objective_name) => {
                    let is_read = |name, value: bool| value || entry.get(name).is_none();
                    if !is_read("display", score.display_name.is_some())
                        || !is_read("format", score.number_format.is_some())
                    {
                        let key = (score.objective_name.clone(), score.entity_name.clone());
                        board.sources.scores.insert(key, entry.clone());
                    }
                    let scores = board
                        .scores
                        .entry(score.objective_name.clone())
                        .or_default();
                    scores.insert(score.entity_name.clone(), score);
                }
                _ => lost += 1,
            }
        }
        if lost > 0 {
            warn!("{lost} scores belong to no objective and were left out");
        }
        if let Some(slots) = data.get_compound("DisplaySlots") {
            for (slot, objective) in &slots.child_tags {
                let slot = DISPLAY_SLOTS.iter().find(|(name, _)| **name == **slot);
                if let (Some((_, slot)), Some(name)) = (slot, objective.extract_string())
                    && board.objectives.contains_key(name)
                {
                    board.display_slots.insert(*slot, name.to_owned());
                }
            }
        }
        // As in vanilla, a member of two teams is in the last.
        let mut teams: FxHashMap<String, Team> = FxHashMap::default();
        let mut team_of: FxHashMap<String, String> = FxHashMap::default();
        for entry in compounds(data, "Teams") {
            let Some(team) = read_team(entry) else {
                continue;
            };
            for member in &team.players {
                if let Some(before) = team_of.insert(member.clone(), team.name.clone())
                    && before != team.name
                    && let Some(before) = teams.get_mut(&before)
                {
                    before.players.retain(|player| player != member);
                }
            }
            board.sources.teams.insert(team.name.clone(), entry.clone());
            teams.insert(team.name.clone(), team);
        }
        board.teams = teams
            .into_iter()
            .map(|(name, team)| (name, Arc::new(team)))
            .collect();
        board
    }

    /// Vanilla `ServerScoreboard.store`
    #[must_use]
    pub fn to_nbt(&self) -> NbtCompound {
        let mut data = NbtCompound::new();
        let objectives = self.objectives.values().map(|objective| {
            let source = self.sources.objectives.get(&objective.name);
            write_objective(objective, source.cloned().unwrap_or_default())
        });
        data.put_list("Objectives", objectives.map(NbtTag::Compound).collect());
        let scores = self.scores.values().flat_map(FxHashMap::values);
        let scores = scores.map(|score| {
            let key = (score.objective_name.clone(), score.entity_name.clone());
            let source = self.sources.scores.get(&key);
            write_score(score, source.cloned().unwrap_or_default())
        });
        data.put_list("PlayerScores", scores.map(NbtTag::Compound).collect());
        let mut slots = NbtCompound::new();
        for (slot, objective) in &self.display_slots {
            if self.objectives.contains_key(objective) {
                slots.put_string(slot_name(*slot), objective.clone());
            }
        }
        data.put_compound("DisplaySlots", slots);
        let teams = self.teams.values().map(|team| {
            let source = self.sources.teams.get(&team.name);
            write_team(team, source.cloned().unwrap_or_default())
        });
        data.put_list("Teams", teams.map(NbtTag::Compound).collect());
        data
    }
}

fn slot_name(slot: ScoreboardDisplaySlot) -> &'static str {
    DISPLAY_SLOTS
        .iter()
        .find(|(_, other)| *other == slot)
        .map_or("sidebar", |(name, _)| name)
}

fn compounds<'a>(data: &'a NbtCompound, name: &str) -> impl Iterator<Item = &'a NbtCompound> {
    data.get_list(name)
        .into_iter()
        .flatten()
        .filter_map(|tag| match tag {
            NbtTag::Compound(entry) => Some(entry),
            _ => None,
        })
}

fn text(data: &NbtCompound, name: &str) -> Option<TextComponent> {
    TextComponent::try_from_nbt(data.get(name)?)
}

/// Keeps the way a text was written as long as it is the same text.
fn put_text(data: &mut NbtCompound, name: &str, value: &TextComponent) {
    if text(data, name).as_ref() != Some(value) {
        let tag = value
            .0
            .to_nbt_tag_for_version(&JavaMinecraftVersion::V_26_4);
        data.put(name, tag);
    }
}

fn put_format(data: &mut NbtCompound, format: Option<&NumberFormat>) {
    if data
        .get_compound("format")
        .and_then(NumberFormat::from_nbt)
        .as_ref()
        == format
    {
        return;
    }
    match format {
        Some(format) => data.put_compound("format", format.to_nbt()),
        None => drop(data.child_tags.remove("format")),
    }
}

fn read_objective(data: &NbtCompound) -> Option<ScoreboardObjective> {
    let name = data.get_string("Name")?;
    Some(ScoreboardObjective::new(
        name,
        text(data, "DisplayName").unwrap_or_else(|| TextComponent::text(name.to_owned())),
        match data.get_string("RenderType") {
            Some("hearts") => RenderType::Hearts,
            _ => RenderType::Integer,
        },
        data.get_compound("format").and_then(NumberFormat::from_nbt),
        data.get_string("CriteriaName").unwrap_or("dummy"),
    ))
}

fn write_objective(objective: &ScoreboardObjective, mut data: NbtCompound) -> NbtCompound {
    data.put_string("Name", objective.name.clone());
    data.put_string("CriteriaName", objective.criterion.clone());
    put_text(&mut data, "DisplayName", &objective.display_name);
    let render_type = match objective.render_type {
        RenderType::Integer => "integer",
        RenderType::Hearts => "hearts",
    };
    data.put_string("RenderType", render_type.to_owned());
    put_format(&mut data, objective.number_format.as_ref());
    data
}

fn read_score(data: &NbtCompound) -> Option<ScoreboardScore> {
    let mut score = ScoreboardScore::new(
        data.get_string("Name")?,
        data.get_string("Objective")?,
        VarInt(data.get_numeric_int("Score").unwrap_or_default()),
        text(data, "display"),
        data.get_compound("format").and_then(NumberFormat::from_nbt),
    );
    score.locked = data.get_bool("Locked").unwrap_or_default();
    Some(score)
}

fn write_score(score: &ScoreboardScore, mut data: NbtCompound) -> NbtCompound {
    data.put_string("Name", score.entity_name.clone());
    data.put_string("Objective", score.objective_name.clone());
    data.put_int("Score", score.value.0);
    data.put_bool("Locked", score.locked);
    if let Some(name) = &score.display_name {
        put_text(&mut data, "display", name);
    } else if text(&data, "display").is_some() {
        data.child_tags.remove("display");
    }
    put_format(&mut data, score.number_format.as_ref());
    data
}

const NAME_TAG_VISIBILITIES: [NameTagVisibility; 4] = [
    NameTagVisibility::Always,
    NameTagVisibility::Never,
    NameTagVisibility::HideForOtherTeams,
    NameTagVisibility::HideForOwnTeam,
];
const COLLISION_RULES: [CollisionRule; 4] = [
    CollisionRule::Always,
    CollisionRule::Never,
    CollisionRule::PushOtherTeams,
    CollisionRule::PushOwnTeam,
];

fn read_team(data: &NbtCompound) -> Option<Team> {
    let name = data.get_string("Name")?;
    let flag = |name, flag| {
        if data.get_bool(name).unwrap_or(true) {
            flag
        } else {
            0
        }
    };
    let collision = data.get_string("CollisionRule").unwrap_or_default();
    Some(Team {
        name: name.to_owned(),
        display_name: text(data, "DisplayName")
            .unwrap_or_else(|| TextComponent::text(name.to_owned())),
        options: flag("AllowFriendlyFire", Team::ALLOW_FRIENDLY_FIRE)
            | flag("SeeFriendlyInvisibles", Team::SEE_FRIENDLY_INVISIBLES),
        nametag_visibility: visibility(data, "NameTagVisibility"),
        death_message_visibility: visibility(data, "DeathMessageVisibility"),
        collision_rule: COLLISION_RULES
            .into_iter()
            .find(|rule| rule.to_str() == collision)
            .unwrap_or(CollisionRule::Always),
        color: color(data),
        player_prefix: text(data, "MemberNamePrefix").unwrap_or_else(TextComponent::empty),
        player_suffix: text(data, "MemberNameSuffix").unwrap_or_else(TextComponent::empty),
        players: data
            .get_list("Players")
            .into_iter()
            .flatten()
            .filter_map(|player| player.extract_string().map(str::to_owned))
            .collect(),
    })
}

fn color(data: &NbtCompound) -> Option<NamedColor> {
    NamedColor::try_from(data.get_string("TeamColor")?).ok()
}

fn visibility(data: &NbtCompound, name: &str) -> NameTagVisibility {
    let value = data.get_string(name).unwrap_or_default();
    NAME_TAG_VISIBILITIES
        .into_iter()
        .find(|rule| rule.to_str() == value)
        .unwrap_or(NameTagVisibility::Always)
}

fn write_team(team: &Team, mut data: NbtCompound) -> NbtCompound {
    data.put_string("Name", team.name.clone());
    put_text(&mut data, "DisplayName", &team.display_name);
    match team.color {
        Some(color) => data.put_string("TeamColor", color.to_string()),
        None if color(&data).is_some() => drop(data.child_tags.remove("TeamColor")),
        None => {}
    }
    data.put_bool("AllowFriendlyFire", team.is_allow_friendly_fire());
    data.put_bool("SeeFriendlyInvisibles", team.can_see_friendly_invisibles());
    put_text(&mut data, "MemberNamePrefix", &team.player_prefix);
    put_text(&mut data, "MemberNameSuffix", &team.player_suffix);
    for (name, rule) in [
        ("NameTagVisibility", team.nametag_visibility),
        ("DeathMessageVisibility", team.death_message_visibility),
    ] {
        // A rule that can't be read here stays as it is.
        if data.get(name).is_none() || visibility(&data, name) != rule {
            data.put_string(name, rule.to_str().to_owned());
        }
    }
    data.put_string("CollisionRule", team.collision_rule.to_str().to_owned());
    let players = team.players.iter();
    data.put_list(
        "Players",
        players
            .map(|player| NbtTag::String(player.as_str().into()))
            .collect(),
    );
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::scoreboard::{NoTarget, SharedScoreboard};

    fn tag(entries: &[(&str, NbtTag)]) -> NbtTag {
        let mut data = NbtCompound::new();
        for (name, value) in entries {
            data.put(name, value.clone());
        }
        NbtTag::Compound(data)
    }

    fn string(value: &str) -> NbtTag {
        NbtTag::String(value.into())
    }

    /// What vanilla 26.4 writes, with the values that nothing here uses.
    fn vanilla() -> NbtCompound {
        let red = tag(&[("text", string("Kills")), ("color", string("red"))]);
        let format = tag(&[
            ("type", string("minecraft:styled")),
            ("bold", NbtTag::Byte(1)),
        ]);
        let mut data = NbtCompound::new();
        data.put_list(
            "Objectives",
            vec![tag(&[
                ("Name", string("kills")),
                ("CriteriaName", string("playerKillCount")),
                ("DisplayName", red),
                ("RenderType", string("hearts")),
                ("display_auto_update", NbtTag::Byte(1)),
                ("format", format),
            ])],
        );
        data.put_list(
            "PlayerScores",
            vec![tag(&[
                ("Name", string("Bob")),
                ("Objective", string("kills")),
                ("Score", NbtTag::Int(42)),
                ("Locked", NbtTag::Byte(0)),
                ("display", string("Bobby")),
            ])],
        );
        data.put(
            "DisplaySlots",
            tag(&[("sidebar.team.red", string("kills"))]),
        );
        data.put_list(
            "Teams",
            vec![tag(&[
                ("Name", string("reds")),
                ("DisplayName", string("The reds")),
                ("AllowFriendlyFire", NbtTag::Byte(0)),
                ("SeeFriendlyInvisibles", NbtTag::Byte(1)),
                ("MemberNamePrefix", string("[R] ")),
                ("MemberNameSuffix", string("")),
                ("NameTagVisibility", string("hideForOtherTeams")),
                ("DeathMessageVisibility", string("never")),
                ("CollisionRule", string("pushOwnTeam")),
                ("Players", NbtTag::List(vec![string("Bob")])),
            ])],
        );
        data
    }

    #[test]
    fn a_vanilla_scoreboard_is_saved_as_it_was() {
        let board = Scoreboard::from_nbt(&vanilla());
        assert_eq!(board.get_score_value("Bob", "kills"), Some(42));
        let team = board.get_entity_team("Bob").unwrap();
        assert_eq!(team.options, Team::SEE_FRIENDLY_INVISIBLES);
        assert_eq!(team.collision_rule, CollisionRule::PushOwnTeam);
        assert_eq!(board.to_nbt(), vanilla());
    }

    #[test]
    fn a_score_format_of_a_later_version_is_kept_until_the_score_goes() {
        let mut data = vanilla();
        data.put_list(
            "PlayerScores",
            vec![tag(&[
                ("Name", string("Bob")),
                ("Objective", string("kills")),
                ("Score", NbtTag::Int(42)),
                ("Locked", NbtTag::Byte(0)),
                ("format", tag(&[("type", string("minecraft:roman"))])),
            ])],
        );
        let mut board = Scoreboard::from_nbt(&data);
        assert_eq!(board.to_nbt(), data);
        board.remove_score(&NoTarget, "Bob", "kills");
        board.set_score_value(&NoTarget, "Bob", "kills", 1);
        let saved = board.to_nbt();
        let score = compounds(&saved, "PlayerScores").next().unwrap();
        assert!(score.get("format").is_none());
    }

    #[test]
    fn a_team_rule_of_a_later_version_is_kept() {
        let mut data = vanilla();
        data.put_list(
            "Teams",
            vec![tag(&[
                ("Name", string("reds")),
                ("TeamColor", string("mauve")),
                ("DeathMessageVisibility", string("whisper")),
            ])],
        );
        let saved = Scoreboard::from_nbt(&data).to_nbt();
        let team = compounds(&saved, "Teams").next().unwrap();
        assert_eq!(team.get_string("TeamColor"), Some("mauve"));
        assert_eq!(team.get_string("DeathMessageVisibility"), Some("whisper"));
    }

    #[test]
    fn changes_are_there_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let shared = SharedScoreboard::load(folder.path());
        {
            let mut board = shared.lock_ignore_poison();
            *board = Scoreboard::from_nbt(&vanilla());
            board.set_score_value(&NoTarget, "Eve", "kills", 7);
            if let Some(team) = board.get_team_mut("reds") {
                team.players.push("Eve".to_owned());
                team.color = Some(NamedColor::Red);
            }
        }
        shared.save(folder.path()).unwrap();

        let shared = SharedScoreboard::load(folder.path());
        assert_eq!(
            shared.player_team("Eve").unwrap().color,
            Some(NamedColor::Red)
        );
        let board = shared.lock_ignore_poison();
        assert_eq!(board.get_score_value("Eve", "kills"), Some(7));
        assert_eq!(board.get_score_value("Bob", "kills"), Some(42));
    }
}
