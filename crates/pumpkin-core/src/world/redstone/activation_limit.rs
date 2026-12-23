//! Turns off components that switch on too often, so a fast clock stops by itself.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use pumpkin_config::performance::RedstoneActivationLimitConfig;
use pumpkin_data::Block;
use pumpkin_util::math::position::BlockPos;
use rustc_hash::FxHashMap;

use crate::world::World;

const MAX_TRACKED_POSITIONS: usize = 16_384;

#[derive(Default)]
pub struct ActivationLimiter {
    period: Mutex<Option<Period>>,
}

struct Period {
    start: Instant,
    activations: FxHashMap<BlockPos, u32>,
}

impl ActivationLimiter {
    /// Counts an activation unless `position` already used up its share of the period.
    fn admit(
        &self,
        config: &RedstoneActivationLimitConfig,
        block: &Block,
        position: BlockPos,
        now: Instant,
    ) -> bool {
        let threshold = config
            .overrides
            .iter()
            .find(|(name, _)| name.strip_prefix("minecraft:").unwrap_or(name) == block.name)
            .map_or(config.default_threshold, |(_, threshold)| *threshold);
        let mut period = self.period.lock().unwrap_or_else(PoisonError::into_inner);
        let length = Duration::from_millis(config.period_ms);
        let period = match period.as_mut() {
            Some(period) if now.saturating_duration_since(period.start) < length => period,
            _ => period.insert(Period {
                start: now,
                activations: FxHashMap::default(),
            }),
        };
        let activations = &mut period.activations;
        if activations.len() >= MAX_TRACKED_POSITIONS && !activations.contains_key(&position) {
            // Whatever switched on only once isn't a clock so far.
            activations.retain(|_, count| *count > 1);
            if activations.len() >= MAX_TRACKED_POSITIONS {
                activations.clear();
            }
        }
        let count = activations.entry(position).or_default();
        if *count >= threshold {
            return false;
        }
        *count += 1;
        true
    }
}

impl World {
    /// Whether the diode, observer or redstone torch at `position` may switch on. If not, it
    /// stays off until it is updated again.
    pub(crate) fn admits_activation(&self, block: &Block, position: &BlockPos) -> bool {
        let Some(server) = self.server.upgrade() else {
            return true;
        };
        let config = &server.advanced_config.performance.redstone.activation_limit;
        !config.enabled
            || self
                .activation_limiter
                .admit(config, block, *position, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_stops_until_the_period_is_over() {
        let limiter = ActivationLimiter::default();
        let config = RedstoneActivationLimitConfig::default();
        let start = Instant::now();
        let clock = BlockPos::new(1, 2, 3);
        let admitted = |block: &Block, at: Instant| {
            (0..100)
                .filter(|_| limiter.admit(&config, block, clock, at))
                .count()
        };

        assert_eq!(admitted(&Block::REPEATER, start), 10);
        assert!(limiter.admit(&config, &Block::REPEATER, clock.up(), start));

        let next_period = start + Duration::from_millis(config.period_ms);
        assert_eq!(admitted(&Block::OBSERVER, next_period), 12);
    }
}
