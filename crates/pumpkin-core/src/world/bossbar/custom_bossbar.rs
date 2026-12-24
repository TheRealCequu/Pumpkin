use crate::command::commands::bossbar::{color_name, parse_color, parse_style, style_name};
use crate::entity::player::Player;
use crate::server::Server;
use crate::world::bossbar::{Bossbar, BossbarColor, BossbarDivisions, BossbarFlags};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::text::TextComponent;
use pumpkin_util::version::JavaMinecraftVersion;
use pumpkin_world::world_info::data_files::take_saved_data;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

pub const SAVE_FILE: &str = "custom_boss_events.dat";
const FLAGS: [(&str, BossbarFlags); 3] = [
    ("DarkenScreen", BossbarFlags::DARKEN_SKY),
    ("PlayBossMusic", BossbarFlags::DRAGON_BAR),
    ("CreateWorldFog", BossbarFlags::CREATE_FOG),
];

#[derive(Debug, Error)]
pub enum BossbarUpdateError {
    #[error("Invalid resource location")]
    InvalidResourceLocation(String),
    #[error("No changes")]
    NoChanges(&'static str, Option<&'static str>),
}

/// A boss bar of `/bossbar`
#[derive(Clone)]
pub struct CustomBossbar {
    pub namespace: String,
    pub bossbar_data: Bossbar,
    pub max: i32,
    pub value: i32,
    pub visible: bool,
    pub players: Vec<Uuid>,
}

impl CustomBossbar {
    #[deny(clippy::new_without_default)]
    #[must_use]
    pub const fn new(namespace: String, bossbar_data: Bossbar) -> Self {
        Self {
            namespace,
            bossbar_data,
            max: 100,
            value: 0,
            visible: true,
            players: vec![],
        }
    }

    fn from_nbt(id: String, tag: &NbtCompound) -> Self {
        let name = tag.get("Name").and_then(TextComponent::try_from_nbt);
        let mut bar = Bossbar::new(name.unwrap_or_else(|| TextComponent::text(id.clone())));
        if let Some(color) = tag.get_string("Color").and_then(parse_color) {
            bar.color = color;
        }
        if let Some(division) = tag.get_string("Overlay").and_then(parse_style) {
            bar.division = division;
        }
        for (name, flag) in FLAGS {
            bar.flags.set(flag, tag.get_bool(name).unwrap_or(false));
        }
        let max = tag.get_int("Max").unwrap_or(100).max(1);
        let value = tag.get_int("Value").unwrap_or(0);
        bar.health = (value as f32 / max as f32).clamp(0.0, 1.0);
        let players = tag.get_list("Players").unwrap_or_default();
        Self {
            namespace: id,
            bossbar_data: bar,
            max,
            value,
            visible: tag.get_bool("Visible").unwrap_or(false),
            players: players.iter().filter_map(NbtTag::extract_uuid).collect(),
        }
    }

    fn to_nbt(&self) -> NbtCompound {
        let bar = &self.bossbar_data;
        let name = bar
            .title
            .0
            .to_nbt_tag_for_version(&JavaMinecraftVersion::V_26_4);
        let mut tag = NbtCompound::new();
        tag.put("Name", name);
        tag.put_bool("Visible", self.visible);
        tag.put_int("Value", self.value);
        tag.put_int("Max", self.max);
        tag.put_string("Color", color_name(bar.color).to_owned());
        tag.put_string("Overlay", style_name(bar.division).to_owned());
        for (name, flag) in FLAGS {
            tag.put_bool(name, bar.flags.contains(flag));
        }
        let players = self.players.iter().map(|player| NbtTag::uuid(*player));
        tag.put_list("Players", players.collect());
        tag
    }
}

pub struct CustomBossbars {
    pub custom_bossbars: FxHashMap<String, CustomBossbar>,
}

impl Default for CustomBossbars {
    fn default() -> Self {
        Self::new()
    }
}

impl CustomBossbars {
    #[must_use]
    pub fn new() -> Self {
        Self {
            custom_bossbars: FxHashMap::default(),
        }
    }

    #[must_use]
    pub fn load(world_folder: &Path) -> Self {
        take_saved_data(world_folder, SAVE_FILE, |data| Some(Self::from_nbt(data)))
            .unwrap_or_default()
    }

    /// Vanilla `CustomBossEvents`
    fn from_nbt(data: &NbtCompound) -> Self {
        let mut bars = Self::new();
        for (id, tag) in &data.child_tags {
            if let NbtTag::Compound(tag) = tag {
                let bar = CustomBossbar::from_nbt(id.to_string(), tag);
                bars.custom_bossbars.insert(id.to_string(), bar);
            }
        }
        bars
    }

    #[must_use]
    pub fn to_nbt(&self) -> NbtCompound {
        let mut data = NbtCompound::new();
        for (id, bar) in &self.custom_bossbars {
            data.put_compound(id, bar.to_nbt());
        }
        data
    }

    #[must_use]
    pub fn get_player_bars(&self, uuid: &Uuid) -> Option<Vec<&Bossbar>> {
        let mut player_bars: Vec<&Bossbar> = Vec::new();
        for bossbar in &self.custom_bossbars {
            if bossbar.1.visible && bossbar.1.players.contains(uuid) {
                player_bars.push(&bossbar.1.bossbar_data);
            }
        }
        if !player_bars.is_empty() {
            return Some(player_bars);
        }
        None
    }

    pub fn create_bossbar(&mut self, namespace: String, bossbar_data: Bossbar) {
        self.custom_bossbars.insert(
            namespace.clone(),
            CustomBossbar::new(namespace, bossbar_data),
        );
    }

    pub fn replace_bossbar(&mut self, resource_location: String, bossbar_data: CustomBossbar) {
        self.custom_bossbars.insert(resource_location, bossbar_data);
    }

    #[must_use]
    pub fn get_all_bossbars(&self) -> Vec<CustomBossbar> {
        let mut bossbars: Vec<CustomBossbar> = Vec::new();
        for bossbar in self.custom_bossbars.clone() {
            bossbars.push(bossbar.1);
        }
        bossbars
    }

    #[must_use]
    pub fn get_bossbars_len(&self) -> usize {
        self.custom_bossbars.len()
    }

    #[must_use]
    pub fn get_bossbar(&self, resource_location: &str) -> Option<CustomBossbar> {
        let bossbar = self.custom_bossbars.get(resource_location);
        if let Some(bossbar) = bossbar {
            return Some(bossbar.clone());
        }
        None
    }

    pub fn remove_bossbar(
        &mut self,
        server: &Server,
        resource_location: String,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get(&resource_location).cloned();
        if let Some(bossbar) = bossbar {
            self.custom_bossbars.remove(&resource_location);

            let players: Vec<Arc<Player>> = server.get_all_players();

            let online_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));

            if bossbar.visible {
                for player in online_players {
                    player.remove_bossbar(bossbar.bossbar_data.uuid);
                }
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }

    #[must_use]
    pub fn has_bossbar(&self, resource_location: &str) -> bool {
        self.custom_bossbars.contains_key(resource_location)
    }

    pub fn update_value(
        &mut self,
        server: &Server,
        resource_location: String,
        value: i32,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(&resource_location);
        if let Some(bossbar) = bossbar {
            if bossbar.value == value {
                return Err(BossbarUpdateError::NoChanges("value", None));
            }

            let ratio = f64::from(value) / f64::from(bossbar.max);
            let health: f32 = if ratio < 0.0 {
                0.0
            } else if ratio > 1.0 {
                1.0
            } else {
                ratio as f32
            };

            bossbar.value = value;
            bossbar.bossbar_data.health = health;

            if !bossbar.visible {
                return Ok(());
            }

            let players: Vec<Arc<Player>> = server.get_all_players();
            let matching_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));
            for player in matching_players {
                player
                    .update_bossbar_health(&bossbar.bossbar_data.uuid, bossbar.bossbar_data.health);
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }

    pub fn update_max(
        &mut self,
        server: &Server,
        resource_location: String,
        max_value: i32,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(&resource_location);
        if let Some(bossbar) = bossbar {
            if bossbar.max == max_value {
                return Err(BossbarUpdateError::NoChanges("max", None));
            }

            let ratio = f64::from(bossbar.value) / f64::from(max_value);
            let health: f32 = if ratio < 0.0 {
                0.0
            } else if ratio > 1.0 {
                1.0
            } else {
                ratio as f32
            };

            bossbar.max = max_value;
            bossbar.bossbar_data.health = health;

            if !bossbar.visible {
                return Ok(());
            }

            let players: Vec<Arc<Player>> = server.get_all_players();
            let matching_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));
            for player in matching_players {
                player
                    .update_bossbar_health(&bossbar.bossbar_data.uuid, bossbar.bossbar_data.health);
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }

    pub fn update_health(
        &mut self,
        server: &Server,
        resource_location: String,
        max_value: i32,
        value: i32,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(&resource_location);
        if let Some(bossbar) = bossbar {
            if bossbar.value == value && bossbar.max == max_value {
                return Err(BossbarUpdateError::NoChanges("value", None));
            }

            let ratio = f64::from(value) / f64::from(max_value);

            let health: f32 = if ratio < 0.0 {
                0.0
            } else if ratio > 1.0 {
                1.0
            } else {
                ratio as f32
            };

            bossbar.value = value;
            bossbar.max = max_value;
            bossbar.bossbar_data.health = health;

            if !bossbar.visible {
                return Ok(());
            }

            let players: Vec<Arc<Player>> = server.get_all_players();
            let matching_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));
            for player in matching_players {
                player
                    .update_bossbar_health(&bossbar.bossbar_data.uuid, bossbar.bossbar_data.health);
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }

    pub fn update_visibility(
        &mut self,
        server: &Server,
        resource_location: String,
        new_visibility: bool,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(&resource_location);
        if let Some(bossbar) = bossbar {
            if bossbar.visible == new_visibility && new_visibility {
                return Err(BossbarUpdateError::NoChanges("visibility", Some("visible")));
            }

            if bossbar.visible == new_visibility && !new_visibility {
                return Err(BossbarUpdateError::NoChanges("visibility", Some("hidden")));
            }

            bossbar.visible = new_visibility;

            let players: Vec<Arc<Player>> = server.get_all_players();
            let online_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));

            for player in online_players {
                if bossbar.visible {
                    player.send_bossbar(&bossbar.bossbar_data);
                } else {
                    player.remove_bossbar(bossbar.bossbar_data.uuid);
                }
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }

    pub fn update_name(
        &mut self,
        server: &Server,
        resource_location: &str,
        new_title: &TextComponent,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(resource_location);
        if let Some(bossbar) = bossbar {
            bossbar.bossbar_data.title = new_title.clone();

            let players: Vec<Arc<Player>> = server.get_all_players();
            let online_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));

            if bossbar.visible {
                for player in online_players {
                    player.update_bossbar_title(&bossbar.bossbar_data.uuid, new_title.clone());
                }
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location.to_string(),
        ))
    }

    pub fn update_color(
        &mut self,
        server: &Server,
        resource_location: &str,
        new_color: BossbarColor,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(resource_location);
        if let Some(bossbar) = bossbar {
            bossbar.bossbar_data.color = new_color;

            let players: Vec<Arc<Player>> = server.get_all_players();
            let online_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));

            if bossbar.visible {
                for player in online_players {
                    player.update_bossbar_style(
                        &bossbar.bossbar_data.uuid,
                        new_color,
                        bossbar.bossbar_data.division,
                    );
                }
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location.to_string(),
        ))
    }

    pub fn update_style(
        &mut self,
        server: &Server,
        resource_location: &str,
        new_style: BossbarDivisions,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(resource_location);
        if let Some(bossbar) = bossbar {
            bossbar.bossbar_data.division = new_style;

            let players: Vec<Arc<Player>> = server.get_all_players();
            let online_players = players
                .iter()
                .filter(|player| bossbar.players.contains(&player.gameprofile.id));

            if bossbar.visible {
                for player in online_players {
                    player.update_bossbar_style(
                        &bossbar.bossbar_data.uuid,
                        bossbar.bossbar_data.color,
                        new_style,
                    );
                }
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location.to_string(),
        ))
    }

    pub fn set_players(
        &mut self,
        server: &Server,
        resource_location: String,
        new_players: Vec<Uuid>,
    ) -> Result<(), BossbarUpdateError> {
        let bossbar = self.custom_bossbars.get_mut(&resource_location);
        if let Some(bossbar) = bossbar {
            // Get the difference between the old and new player list and remove bossbars from old players.
            let removed_players: Vec<Uuid> = bossbar
                .players
                .iter()
                .filter(|item| !new_players.contains(item))
                .copied()
                .collect();

            let added_players: Vec<Uuid> = new_players
                .iter()
                .filter(|item| !bossbar.players.contains(item))
                .copied()
                .collect();

            if removed_players.is_empty() && added_players.is_empty() {
                return Err(BossbarUpdateError::NoChanges("players", None));
            }

            if bossbar.visible {
                for uuid in removed_players {
                    let Some(player) = server.get_player_by_uuid(uuid) else {
                        continue;
                    };

                    player.remove_bossbar(bossbar.bossbar_data.uuid);
                }
            }

            bossbar.players = new_players;

            if !bossbar.visible {
                return Ok(());
            }

            for uuid in added_players {
                let Some(player) = server.get_player_by_uuid(uuid) else {
                    continue;
                };

                player.send_bossbar(&bossbar.bossbar_data);
            }

            return Ok(());
        }
        Err(BossbarUpdateError::InvalidResourceLocation(
            resource_location,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::CustomBossbars;
    use crate::world::bossbar::{BossbarColor, BossbarDivisions, BossbarFlags};
    use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
    use uuid::Uuid;

    #[test]
    fn boss_bars_are_read_and_saved() {
        let mut bar = NbtCompound::new();
        bar.put_string("Name", "Boss".to_owned());
        bar.put_bool("Visible", true);
        bar.put_int("Value", 5);
        bar.put_int("Max", 20);
        bar.put_string("Color", "red".to_owned());
        bar.put_string("Overlay", "notched_10".to_owned());
        bar.put_bool("DarkenScreen", true);
        bar.put_bool("PlayBossMusic", false);
        bar.put_bool("CreateWorldFog", false);
        let player = Uuid::from_u128(7);
        bar.put_list("Players", vec![NbtTag::uuid(player)]);
        let mut data = NbtCompound::new();
        data.put_compound("proof:bar", bar);

        let bars = CustomBossbars::from_nbt(&data);
        let read = bars.get_bossbar("proof:bar").unwrap();
        assert!((read.bossbar_data.health - 0.25).abs() < f32::EPSILON);
        assert!(read.bossbar_data.color == BossbarColor::Red);
        assert!(read.bossbar_data.division == BossbarDivisions::Notches10);
        assert_eq!(read.bossbar_data.flags, BossbarFlags::DARKEN_SKY);
        assert_eq!(read.players, [player]);
        assert_eq!(bars.to_nbt(), data);
    }
}
