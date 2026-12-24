pub use pumpkin_data::statistic::{CustomStatistic, StatisticCategory};
use std::collections::BTreeMap;

use pumpkin_data::entity::EntityType;
use pumpkin_data::item::Item;
use pumpkin_data::{Block, BlockId};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_nbt::tag::NbtTag;
use pumpkin_world::data::PLAYER_STATISTICS;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub struct Statistics {
    /// (Category ID, Statistic ID) -> Value
    pub stats: FxHashMap<(i32, i32), i32>,
    /// Statistics of the file whose names this version doesn't have.
    unknown: NbtCompound,
}

impl Statistics {
    pub fn increment(&mut self, category: StatisticCategory, stat: i32, amount: i32) {
        let entry = self.stats.entry((category as i32, stat)).or_insert(0);
        *entry = entry.saturating_add(amount);
    }

    pub fn increment_custom(&mut self, stat: CustomStatistic, amount: i32) {
        self.increment(StatisticCategory::Custom, stat as i32, amount);
    }

    pub fn set(&mut self, category: StatisticCategory, stat: i32, value: i32) {
        self.stats.insert((category as i32, stat), value);
    }

    #[must_use]
    pub fn get(&self, category: StatisticCategory, stat: i32) -> i32 {
        *self.stats.get(&(category as i32, stat)).unwrap_or(&0)
    }

    pub fn write_nbt(&self, nbt: &mut NbtCompound) {
        let mut by_category: BTreeMap<&str, NbtCompound> = BTreeMap::new();
        let known = self.stats.iter().filter_map(|((category, stat), value)| {
            let category = StatisticCategory::from_i32(*category)?;
            let name = stat_name(category, *stat)?;
            Some((category.to_name(), format!("minecraft:{name}"), *value))
        });
        for (category, name, value) in known {
            let values = by_category.entry(category).or_default();
            values.put_int(&name, value);
        }
        let mut statistics = self.unknown.clone();
        for (category, values) in by_category {
            let category = format!("minecraft:{category}");
            let mut all = statistics
                .get_compound(&category)
                .cloned()
                .unwrap_or_default();
            all.merge(&values);
            statistics.put_compound(&category, all);
        }
        nbt.put_compound(PLAYER_STATISTICS, statistics);
    }

    pub fn read_nbt(&mut self, nbt: &NbtCompound) {
        let Some(statistics) = nbt.get_compound(PLAYER_STATISTICS) else {
            return;
        };
        *self = Self::default();
        for (key, tag) in &statistics.child_tags {
            match tag {
                NbtTag::Compound(values) => self.read_category(key, values),
                // Before the names, the ids of the registries were saved.
                NbtTag::Int(value) => {
                    if let Some((category, stat)) = key.split_once(':')
                        && let (Ok(category), Ok(stat)) = (category.parse(), stat.parse())
                    {
                        self.add(category, stat, *value);
                    }
                }
                _ => {}
            }
        }
    }

    /// Both forms are there when the server counted next to the file of vanilla.
    fn add(&mut self, category: i32, stat: i32, value: i32) {
        let sum = self.stats.entry((category, stat)).or_default();
        *sum = sum.saturating_add(value);
    }

    fn read_category(&mut self, key: &str, values: &NbtCompound) {
        let category = StatisticCategory::from_registry_key(key);
        let mut unknown = NbtCompound::new();
        for (name, value) in &values.child_tags {
            let known = category.and_then(|category| Some((category, stat_id(category, name)?)));
            match (known, value) {
                (Some((category, stat)), NbtTag::Int(value)) => {
                    self.add(category as i32, stat, *value);
                }
                _ => unknown.put(name, value.clone()),
            }
        }
        if !unknown.is_empty() {
            self.unknown.put_compound(key, unknown);
        }
    }
}

/// The name of a statistic without its namespace.
fn stat_name(category: StatisticCategory, stat: i32) -> Option<&'static str> {
    let id = u16::try_from(stat).ok()?;
    match category {
        StatisticCategory::Mined => Some(Block::from_id(BlockId::new(id)?).name),
        StatisticCategory::Killed | StatisticCategory::KilledBy => {
            EntityType::from_raw(id).map(|entity| entity.resource_name)
        }
        StatisticCategory::Custom => CustomStatistic::from_i32(stat).map(CustomStatistic::to_name),
        StatisticCategory::Crafted
        | StatisticCategory::Used
        | StatisticCategory::Broken
        | StatisticCategory::PickedUp
        | StatisticCategory::Dropped => Item::from_id(id).map(|item| item.registry_key),
    }
}

pub(crate) fn stat_id(category: StatisticCategory, name: &str) -> Option<i32> {
    match category {
        StatisticCategory::Mined => Block::from_name(name).map(|block| block.id.as_u16().into()),
        StatisticCategory::Killed | StatisticCategory::KilledBy => {
            EntityType::from_name(name).map(|entity| entity.id.into())
        }
        StatisticCategory::Custom => CustomStatistic::from_name(name).map(|stat| stat as i32),
        StatisticCategory::Crafted
        | StatisticCategory::Used
        | StatisticCategory::Broken
        | StatisticCategory::PickedUp
        | StatisticCategory::Dropped => Item::from_registry_key(name).map(|item| item.id.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_are_saved_by_name() {
        let mut old = NbtCompound::new();
        old.put_int(&format!("0:{}", Block::STONE.id.as_u16()), 3);
        old.put_int(&format!("8:{}", CustomStatistic::Jump as i32), 4);
        let mut removed = NbtCompound::new();
        removed.put_int("minecraft:gone", 5);
        removed.put_int("minecraft:stone", 10);
        old.put_compound("minecraft:mined", removed);
        let mut nbt = NbtCompound::new();
        nbt.put_compound(PLAYER_STATISTICS, old);
        let mut statistics = Statistics::default();
        statistics.read_nbt(&nbt);

        let mut saved = NbtCompound::new();
        statistics.write_nbt(&mut saved);
        let saved_statistics = saved.get_compound(PLAYER_STATISTICS).unwrap();
        let value = |category, name| saved_statistics.get_compound(category)?.get_int(name);
        assert_eq!(value("minecraft:mined", "minecraft:stone"), Some(13));
        assert_eq!(value("minecraft:mined", "minecraft:gone"), Some(5));
        assert_eq!(value("minecraft:custom", "minecraft:jump"), Some(4));

        let mut loaded = Statistics::default();
        loaded.read_nbt(&saved);
        assert_eq!(loaded.stats, statistics.stats);
    }
}
