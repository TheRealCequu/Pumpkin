use std::{cmp::Reverse, collections::BinaryHeap, str::FromStr};

use pumpkin_nbt::compound::NbtCompound;
use pumpkin_region::Section;
use pumpkin_util::{
    math::{position::BlockPos, vector2::Vector2},
    resource_location::{FromResourceLocation, ResourceLocation, ToResourceLocation},
};

use rustc_hash::FxHashSet;

pub mod order;
pub mod scheduler;

/// Counts the ticks of one region. Id 0 is the clock of the level itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickClock {
    pub id: u64,
    pub now: i64,
}

/// The part of a level one tick covers.
#[derive(Clone, Copy)]
pub struct TickArea<'a> {
    /// Already advanced to the running tick.
    pub clock: TickClock,
    pub active_chunks: &'a FxHashSet<Vector2<i32>>,
    /// The region sections to tick, or `None` for all chunks of the level.
    pub sections: Option<&'a FxHashSet<Section>>,
    /// Lets the scheduled ticks in the ring around the entity ticking chunks wait.
    pub only_entity_ticking_chunks: bool,
    /// Most block ticks to take, `None` for the vanilla limit. The rest stay queued in order.
    pub block_tick_budget: Option<usize>,
}

impl<'a> TickArea<'a> {
    /// All chunks of the level.
    #[must_use]
    pub const fn level(clock: TickClock, active_chunks: &'a FxHashSet<Vector2<i32>>) -> Self {
        Self {
            clock,
            active_chunks,
            sections: None,
            only_entity_ticking_chunks: false,
            block_tick_budget: None,
        }
    }

    pub(crate) fn ticks_blocks_in(&self, pos: Vector2<i32>) -> bool {
        if self.only_entity_ticking_chunks {
            self.active_chunks.contains(&pos)
        } else {
            crate::level::Level::in_block_ticking_range(pos, self.active_chunks)
        }
    }

    #[must_use]
    pub fn contains(&self, pos: Vector2<i32>) -> bool {
        self.sections
            .is_none_or(|sections| sections.contains(&pumpkin_region::section_of(pos.x, pos.y)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd)]
#[repr(i32)]
pub enum TickPriority {
    ExtremelyHigh = -3,
    VeryHigh = -2,
    High = -1,
    Normal = 0,
    Low = 1,
    VeryLow = 2,
    ExtremelyLow = 3,
}

impl TickPriority {
    #[must_use]
    pub const fn values() -> [Self; 7] {
        [
            Self::ExtremelyHigh,
            Self::VeryHigh,
            Self::High,
            Self::Normal,
            Self::Low,
            Self::VeryLow,
            Self::ExtremelyLow,
        ]
    }

    /// Vanilla `TickPriority.byValue`: out of range values clamp to the ends.
    #[must_use]
    pub fn by_value(value: i32) -> Self {
        Self::try_from(value).unwrap_or(if value < Self::ExtremelyHigh as i32 {
            Self::ExtremelyHigh
        } else {
            Self::ExtremelyLow
        })
    }
}

#[derive(Debug)]
pub struct TickPriorityNotFound;

impl TryFrom<i32> for TickPriority {
    type Error = TickPriorityNotFound;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            -3 => Ok(Self::ExtremelyHigh),
            -2 => Ok(Self::VeryHigh),
            -1 => Ok(Self::High),
            0 => Ok(Self::Normal),
            1 => Ok(Self::Low),
            2 => Ok(Self::VeryLow),
            3 => Ok(Self::ExtremelyLow),
            _ => Err(TickPriorityNotFound),
        }
    }
}

#[derive(Clone)]
pub struct ScheduledTick<T> {
    /// Ticks until it runs; saved ticks keep vanilla's signed `t`, negative when overdue.
    pub delay: i32,
    pub priority: TickPriority,
    pub position: BlockPos,
    pub value: T,
}

/// A tick due at `trigger_tick`. Ordered like vanilla `ScheduledTick.DRAIN_ORDER`.
#[derive(Clone)]
pub struct OrderedTick<T> {
    pub trigger_tick: i64,
    pub priority: TickPriority,
    /// Schedule order; loaded ticks are negative so they run first.
    pub sub_tick_order: i64,

    pub position: BlockPos,
    pub value: T,
}

impl<T> OrderedTick<T> {
    pub(crate) const fn key(&self) -> (i64, TickPriority, i64) {
        (self.trigger_tick, self.priority, self.sub_tick_order)
    }
}

impl<T> PartialEq for OrderedTick<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl<T> Eq for OrderedTick<T> {}

impl<T> PartialOrd for OrderedTick<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(std::cmp::Ord::cmp(self, other))
    }
}

impl<T> Ord for OrderedTick<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl<T> ScheduledTick<T>
where
    T: ToResourceLocation,
{
    #[must_use]
    pub fn to_nbt_compound(&self) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        nbt.put_int("x", self.position.0.x);
        nbt.put_int("y", self.position.0.y);
        nbt.put_int("z", self.position.0.z);
        nbt.put_int("t", self.delay);
        nbt.put_int("p", self.priority as i32);
        nbt.put_string("i", self.value.to_resource_location());
        nbt
    }
}

impl<T> ScheduledTick<T>
where
    T: FromResourceLocation,
{
    #[must_use]
    pub fn from_nbt_compound(nbt: &NbtCompound) -> Option<Self> {
        let x = nbt.get_int("x")?;
        let y = nbt.get_int("y")?;
        let z = nbt.get_int("z")?;
        let delay = nbt.get_int("t")?;
        let priority = TickPriority::by_value(nbt.get_int("p")?);
        let res_loc_str = nbt.get_string("i")?;
        let res_loc = ResourceLocation::from_str(res_loc_str).ok()?;
        let value = T::from_resource_location(&res_loc)?;

        Some(Self {
            delay,
            priority,
            position: BlockPos::new(x, y, z),
            value,
        })
    }
}

/// Merges the due ticks of several chunks like vanilla `LevelTicks.drainContainers`: each
/// chunk keeps its own `DRAIN_ORDER`, and chunks take turns by their next tick in
/// `INTRA_TICK_DRAIN_ORDER` (priority, schedule order). Trigger ticks are never compared
/// across chunks. Keeps its buffers between ticks.
#[derive(Default)]
pub(crate) struct ChunkTickMerge {
    heads: BinaryHeap<Reverse<(TickPriority, i64, usize)>>,
}

impl ChunkTickMerge {
    pub(crate) fn push(&mut self, chunk: usize, (priority, order): (TickPriority, i64)) {
        self.heads.push(Reverse((priority, order, chunk)));
    }

    pub(crate) fn merge<T>(
        &mut self,
        ticks: &mut Vec<OrderedTick<T>>,
        budget: usize,
        mut drain: impl FnMut(
            usize,
            Option<(TickPriority, i64)>,
            &mut Vec<OrderedTick<T>>,
        ) -> Option<(TickPriority, i64)>,
    ) {
        while ticks.len() < budget {
            let Some(Reverse((_, _, chunk))) = self.heads.pop() else {
                break;
            };
            let next_best = self
                .heads
                .peek()
                .map(|Reverse((priority, order, _))| (*priority, *order));
            if let Some(head) = drain(chunk, next_best, ticks) {
                self.push(chunk, head);
            }
        }
        self.heads.clear();
    }
}

/// Vanilla `ServerLevel` applies this budget separately to blocks and fluids.
pub(crate) const MAX_SCHEDULED_TICKS_PER_TICK: usize = 65_536;

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(trigger_tick: i64, priority: TickPriority, sub_tick_order: i64) -> OrderedTick<i64> {
        OrderedTick {
            trigger_tick,
            priority,
            sub_tick_order,
            position: BlockPos::new(0, 0, 0),
            value: sub_tick_order,
        }
    }

    /// The order of all ticks when at most `budget` run per level tick.
    fn merged(chunks: &[&[OrderedTick<i64>]], budget: usize) -> Vec<i64> {
        let mut merge = ChunkTickMerge::default();
        let queues: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                let queue = scheduler::ChunkTickScheduler::default();
                for tick in *chunk {
                    queue.schedule_tick(
                        &ScheduledTick {
                            position: tick.position,
                            value: &tick.value,
                            delay: 0,
                            priority: tick.priority,
                        },
                        TickClock {
                            id: 0,
                            now: tick.trigger_tick,
                        },
                        tick.sub_tick_order,
                    );
                }
                queue
            })
            .collect();
        let mut order = Vec::new();
        loop {
            for (index, queue) in queues.iter().enumerate() {
                if let Some(key) = queue.due_head(TickClock { id: 0, now: 5 }) {
                    merge.push(index, key);
                }
            }
            let mut ticks = Vec::new();
            merge.merge(&mut ticks, budget, |index, next, out| {
                queues[index].drain_due(5, next, budget, out)
            });
            assert!(ticks.len() <= budget);
            if ticks.is_empty() {
                return order;
            }
            order.extend(ticks.iter().map(|tick| *tick.value));
        }
    }

    #[test]
    fn same_trigger_merges_by_priority_then_order() {
        use TickPriority::{High, Normal};
        let a = [tick(5, High, 4), tick(5, Normal, 1), tick(5, Normal, 3)];
        let b = [tick(5, High, 2), tick(5, Normal, 0)];
        assert_eq!(merged(&[&a, &b], usize::MAX), [2, 4, 0, 1, 3]);
    }

    #[test]
    fn ticks_over_the_budget_run_later_in_the_same_order() {
        use TickPriority::{High, Normal};
        let a = [tick(5, High, 4), tick(5, Normal, 1), tick(5, Normal, 3)];
        let b = [tick(5, High, 2), tick(5, Normal, 0)];
        assert_eq!(merged(&[&a, &b], 2), [2, 4, 0, 1, 3]);
    }

    #[test]
    fn overdue_tick_does_not_jump_ahead_of_other_chunks() {
        use TickPriority::Normal;
        // Chunk a paused and has an overdue tick, which a global sort would run first.
        let a = [tick(1, Normal, 7), tick(5, Normal, 2)];
        let b = [tick(5, Normal, 3)];
        assert_eq!(merged(&[&a, &b], usize::MAX), [3, 7, 2]);
    }
}
