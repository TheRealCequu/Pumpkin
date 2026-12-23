//! How busy a region is and what may be left out because of it.

use std::sync::atomic::Ordering::Relaxed;

use pumpkin_config::performance::BlockUpdateThrottlingConfig;
use pumpkin_data::entity::EntityType;
use pumpkin_data::tag::{self, Taggable};

use crate::block::entities::BlockEntity;
use crate::entity::EntityBase;
use crate::world::World;

impl World {
    /// Share of the tick budget the current region uses: 0.0 is idle, above 1.0 it can't keep up.
    pub(crate) fn utilisation(&self) -> f64 {
        let Some(server) = self.server.upgrade() else {
            return 0.0;
        };
        let tick = if self.regions.regionizer().is_some() || self.regions.is_whole() {
            self.current_region().average_tick().as_nanos() as f64
        } else {
            // The worlds share one tick.
            server.get_average_tick_time_nanos() as f64
        };
        tick / server.tick_rate_manager.nanoseconds_per_tick() as f64
    }
}

/// 0.0 up to `start`, 1.0 from `max` on.
fn ratio(load: f64, start: f64, max: f64) -> f64 {
    ((load - start) / (max - start)).clamp(0.0, 1.0)
}

/// Turns of things that tick less often under load, for one tick.
#[derive(Clone, Copy)]
pub struct Throttle {
    /// Ticks skipped between two turns, averaged over everything throttled.
    skipped: f64,
    now: u64,
}

impl Throttle {
    /// `None` while nothing has to be skipped.
    ///
    /// Right above `start` a few skip every second tick, and more do as the load grows, so
    /// there is no jump that would lower the load below `start` again. `curve` shapes the way
    /// from there to `max_skip`.
    #[must_use]
    pub fn new(
        load: f64,
        (start, max): (f64, f64),
        max_skip: u32,
        curve: f64,
        now: i64,
    ) -> Option<Self> {
        let ratio = ratio(load, start, max);
        let max_skip = f64::from(max_skip);
        let skipped = (ratio.powf(curve) * max_skip).max(ratio).min(max_skip);
        (skipped > 0.0).then_some(Self {
            skipped,
            now: now.cast_unsigned(),
        })
    }

    /// Whether the one with this `id` sits out the tick. Its turns are spaced evenly, and the
    /// turns of different ids are spread over the ticks.
    #[must_use]
    pub fn skips(self, id: u64) -> bool {
        // Golden ratio hashing: neighbouring ids land far apart.
        const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;
        let share = (id.wrapping_mul(SPREAD) >> 32) as f64 / f64::from(u32::MAX);
        let interval = (self.skipped + share.min(1.0 - f64::EPSILON)) as u64 + 1;
        !self.now.wrapping_add(id).is_multiple_of(interval)
    }
}

/// Whether `entity` can do without some of its ticks.
pub fn may_skip_entity_tick(entity: &dyn EntityBase) -> bool {
    let base = entity.get_entity();
    if base.has_passengers() || base.has_vehicle() || entity.get_projectile_owner().is_some() {
        return false;
    }
    if let Some(mob) = entity.get_mob() {
        let living = &mob.get_mob_entity().living_entity;
        let is_boss = base.entity_type == &EntityType::ENDER_DRAGON
            || base.entity_type == &EntityType::WITHER;
        let in_combat = living.hurt_cooldown.load(Relaxed) > 0
            || living.is_dead_or_dying()
            || living.get_last_hurt_by_mob().is_some()
            || mob.get_mob_entity().get_target().is_some();
        return !is_boss && !in_combat;
    }
    let is_vehicle = || {
        base.entity_type.has_tag(&tag::EntityType::C_MINECARTS)
            || base.entity_type.has_tag(&tag::EntityType::C_BOATS)
    };
    ![
        &EntityType::PLAYER,
        &EntityType::ITEM,
        &EntityType::EXPERIENCE_ORB,
        &EntityType::TNT,
        &EntityType::FALLING_BLOCK,
        &EntityType::AREA_EFFECT_CLOUD,
        &EntityType::EVOKER_FANGS,
        &EntityType::EYE_OF_ENDER,
        &EntityType::LIGHTNING_BOLT,
        &EntityType::OMINOUS_ITEM_SPAWNER,
    ]
    .contains(&base.entity_type)
        && !is_vehicle()
}

/// Whether `block_entity` can do without some of its ticks. One that waits for
/// `World::world_age_passed` can't, it could miss that tick every time.
pub fn may_skip_block_entity_tick(block_entity: &dyn BlockEntity) -> bool {
    block_entity.game_event_listener().is_none()
        && !matches!(
            block_entity.resource_location(),
            "minecraft:beacon"
                | "minecraft:bell"
                | "minecraft:conduit"
                | "minecraft:daylight_detector"
                | "minecraft:enchanting_table"
                | "minecraft:end_gateway"
                | "minecraft:hopper"
                | "minecraft:mob_spawner"
                | "minecraft:piston"
                | "minecraft:potent_sulfur"
                | "minecraft:trial_spawner"
        )
}

/// Limits the scheduled block ticks per tick under load.
#[derive(Default)]
pub struct BlockTickBudget {
    /// Whether the last tick used up its budget.
    saturated: bool,
    saturated_ticks: u32,
    current: Option<usize>,
}

impl BlockTickBudget {
    /// Ticks in a row that used up the budget until one tick gets twice as much, so the ticks
    /// that always come last have their turn too.
    const TICKS_UNTIL_BOOST: u32 = 20;

    /// The most block ticks to run now, `None` for no limit.
    pub fn next(&mut self, load: f64, config: &BlockUpdateThrottlingConfig) -> Option<usize> {
        let ratio = ratio(load, config.start_threshold, config.max_threshold);
        if !config.enabled || ratio <= 0.0 {
            *self = Self::default();
            return None;
        }
        let share = ratio
            .powf(config.curve)
            .mul_add(-config.max_throttle_ratio, 1.0);
        let base = f64::from(config.base_budget);
        let mut budget = (base * share).max(f64::from(config.min_budget)) as usize;
        self.saturated_ticks = if self.saturated {
            self.saturated_ticks + 1
        } else {
            0
        };
        if self.saturated_ticks >= Self::TICKS_UNTIL_BOOST {
            self.saturated_ticks = 0;
            budget *= 2;
        }
        self.current = Some(budget);
        self.current
    }

    /// Reports how many block ticks were due and within the budget.
    pub fn record(&mut self, ticks: usize) {
        self.saturated = self.current.is_some_and(|budget| ticks >= budget);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::entities::trial_spawner::TrialSpawnerBlockEntity;
    use pumpkin_util::math::position::BlockPos;

    const START: f64 = 0.4;
    const FULL: f64 = 0.9;
    const MAX_SKIP: u32 = 3;
    const TICKS: i64 = 240;

    /// The longest run of skipped ticks of any id, and how many ticks all ids skip together.
    fn skipped(load: f64) -> (u32, u32) {
        let (mut longest, mut total) = (0, 0);
        for id in 0..100 {
            let mut run = 0;
            for now in 0..TICKS {
                let throttle = Throttle::new(load, (START, FULL), MAX_SKIP, 3.0, now);
                if throttle.is_some_and(|throttle| throttle.skips(id)) {
                    run += 1;
                    total += 1;
                    longest = longest.max(run);
                } else {
                    run = 0;
                }
            }
        }
        (longest, total)
    }

    #[test]
    fn skipping_grows_from_the_start_threshold_to_the_maximum() {
        assert_eq!(skipped(START), (0, 0));
        assert!(skipped(START + 0.02).1 > 0);

        let mut last = (0, 0);
        for step in 0..=60 {
            let now = skipped(f64::from(step).mul_add(0.01, START));
            assert!(now.0 >= last.0 && now.1 >= last.1, "{now:?} after {last:?}");
            assert!(now.0 <= MAX_SKIP);
            last = now;
        }
        let share = f64::from(MAX_SKIP) / f64::from(MAX_SKIP + 1);
        assert_eq!(last, (MAX_SKIP, (100.0 * TICKS as f64 * share) as u32));
    }

    /// A trial spawner only looks for players when its position plus the world age passes a
    /// multiple of 20. The world age can be ahead of the clock that the throttle counts with.
    #[test]
    fn a_trial_spawner_under_load_still_looks_for_players() {
        let spawner = TrialSpawnerBlockEntity::new(BlockPos::new(3, 64, 5));
        let id = spawner.position.as_long();
        for ahead in 0..2 {
            let looks = (0..TICKS).any(|now| {
                let throttle = Throttle::new(0.8, (START, FULL), 2, 3.0, now);
                let skipped = may_skip_block_entity_tick(&spawner)
                    && throttle.is_some_and(|throttle| throttle.skips(id.cast_unsigned()));
                !skipped && (id + now + ahead) % 20 == 0
            });
            assert!(looks, "never, {ahead} ticks ahead");
        }
    }

    #[test]
    fn a_block_tick_budget_that_stays_used_up_is_doubled_now_and_then() {
        let config = BlockUpdateThrottlingConfig::default();
        let mut budget = BlockTickBudget::default();
        assert_eq!(budget.next(config.start_threshold, &config), None);

        let least = config.base_budget as f64 * (1.0 - config.max_throttle_ratio);
        let budgets: Vec<_> = (0..=BlockTickBudget::TICKS_UNTIL_BOOST)
            .map(|_| {
                let now = budget.next(config.max_threshold, &config).unwrap();
                budget.record(now);
                now
            })
            .collect();
        let (boosted, others) = budgets.split_last().unwrap();
        assert!(others.iter().all(|now| *now == least as usize));
        assert_eq!(*boosted, 2 * least as usize);
    }
}
