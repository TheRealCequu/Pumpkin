use std::{
    num::NonZero,
    sync::atomic::{AtomicI32, AtomicU8, Ordering},
};

use pumpkin_data::entity::MobCategory;

use crate::world::World;

/// Values of the settings that a plugin can change for one world, until the world is unloaded.
#[derive(Default)]
pub struct WorldLimits {
    /// 0 is the value of the settings.
    view_distance: AtomicU8,
    simulation_distance: AtomicU8,
    /// By the id of the category, moved by one: 0 is the value of the game.
    spawns: [AtomicI32; MobCategory::SPAWNING_CATEGORIES.len()],
}

impl World {
    /// How far players of Java and Bedrock can see here at most.
    #[must_use]
    pub fn view_distances(&self) -> (NonZero<u8>, NonZero<u8>) {
        if let Some(own) = NonZero::new(self.limits.view_distance.load(Ordering::Relaxed)) {
            return (own, own);
        }
        let min = NonZero::new(2).unwrap_or(NonZero::<u8>::MIN);
        self.server.upgrade().map_or((min, min), |server| {
            let networking = &server.advanced_config.networking;
            (
                networking.java.view_distance,
                networking.bedrock.view_distance,
            )
        })
    }

    /// The distance around players in which this world ticks.
    #[must_use]
    pub fn simulation_distance(&self) -> NonZero<u8> {
        NonZero::new(self.limits.simulation_distance.load(Ordering::Relaxed)).unwrap_or_else(|| {
            self.server
                .upgrade()
                .map_or(const { NonZero::<u8>::MIN.saturating_add(15) }, |server| {
                    server.advanced_config.networking.java.simulation_distance
                })
        })
    }

    /// Players hear of it in their next tick.
    pub fn set_view_distance(&self, chunks: NonZero<u8>) {
        self.limits
            .view_distance
            .store(chunks.get(), Ordering::Relaxed);
    }

    /// Players hear of it in their next tick.
    pub fn set_simulation_distance(&self, chunks: NonZero<u8>) {
        self.limits
            .simulation_distance
            .store(chunks.get(), Ordering::Relaxed);
    }

    /// Vanilla `MobCategory.getMaxInstancesPerChunk`, if no plugin has changed it.
    #[must_use]
    pub fn spawn_limit(&self, category: &MobCategory) -> i32 {
        match self.limits.spawns[category.id].load(Ordering::Relaxed) {
            0 => category.max,
            limit => limit - 1,
        }
    }

    /// `None` is the value of the game.
    pub fn set_spawn_limit(&self, category: &MobCategory, limit: Option<i32>) {
        let stored = limit.map_or(0, |limit| limit.max(0).saturating_add(1));
        self.limits.spawns[category.id].store(stored, Ordering::Relaxed);
    }
}
