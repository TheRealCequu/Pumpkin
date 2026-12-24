//! Lends what a thread is doing to another thread that finishes a part of it, like the Java main
//! thread that handles an event of a region.

use std::{cell::Cell, collections::HashSet};

use pumpkin_data::BlockDirection;
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::tick::order::{set_entity_order, take_entity_order};
use uuid::Uuid;

use super::{CURRENT, CurrentRegion};
use crate::{
    block::{blocks::chests, entities::piston},
    containment::Lent,
    data::datapack::FunctionChain,
    entity::player::held_calls::{self, Held},
    world::{block_update::Cascade, entities::entity_limits, loot},
};

thread_local! {
    static SERVER_TICK: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as the one that ticks the server.
pub fn mark_server_tick_thread() {
    SERVER_TICK.set(true);
}

/// Which part of the server a thread works for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThreadOrigin {
    /// The tick of a region.
    Region { world: Uuid, region: u64 },
    /// The server tick, which owns every root region.
    ServerTick,
    /// Everything else, a login for example. It owns no region.
    Loose,
}

impl ThreadOrigin {
    pub(super) fn of_this_thread() -> Self {
        CURRENT.with_borrow(|region| Self::new(region.as_ref(), SERVER_TICK.get()))
    }

    fn new(region: Option<&CurrentRegion>, server_tick: bool) -> Self {
        match region {
            Some(region) => Self::Region {
                world: region.world,
                region: region.state.id,
            },
            None if server_tick => Self::ServerTick,
            None => Self::Loose,
        }
    }
}

/// Everything that code further down the stack reads from the thread it runs on.
///
/// Leave thread locals that only cache something or that check one thread, like the
/// `TICKING` of the entity islands, out of here.
#[derive(Default)]
pub struct ThreadContext {
    region: Option<CurrentRegion>,
    server_tick: bool,
    cascade: Cascade,
    exemptions: (u32, u32),
    loot_events: Vec<(usize, BlockPos)>,
    function_chain: FunctionChain,
    noclip: Option<BlockDirection>,
    entity_order: Option<u64>,
    predicates: HashSet<String>,
    containment: Lent,
    held_calls: Option<Held>,
}

impl ThreadContext {
    /// Takes the context off this thread. Give it back with [`Self::restore`].
    #[must_use]
    pub fn capture() -> Self {
        let mut context = Self::default();
        context.swap();
        context.containment = Lent::of_this_thread();
        context
    }

    /// Runs `work` on this thread as if it was the thread the context comes from.
    pub fn enter<R>(&mut self, work: impl FnOnce() -> R) -> R {
        struct Entered<'a>(&'a mut ThreadContext);
        impl Drop for Entered<'_> {
            fn drop(&mut self) {
                self.0.swap();
                self.0.containment.swap();
            }
        }

        self.swap();
        self.containment.swap();
        let _entered = Entered(self);
        work()
    }

    /// Puts the context on this thread.
    pub fn restore(mut self) {
        self.swap();
        std::mem::take(&mut self.containment).give_back();
    }

    #[must_use]
    pub fn origin(&self) -> ThreadOrigin {
        ThreadOrigin::new(self.region.as_ref(), self.server_tick)
    }

    fn swap(&mut self) {
        self.region = CURRENT.replace(self.region.take());
        self.server_tick = SERVER_TICK.replace(self.server_tick);
        self.cascade.swap();
        entity_limits::swap_exemptions(&mut self.exemptions);
        chests::swap_loot_events(&mut self.loot_events);
        self.function_chain.swap();
        piston::swap_noclip(&mut self.noclip);
        let order = take_entity_order();
        set_entity_order(self.entity_order);
        self.entity_order = order;
        loot::swap_active_predicates(&mut self.predicates);
        held_calls::swap(&mut self.held_calls);
    }
}

#[cfg(test)]
mod tests {
    use pumpkin_world::tick::order::next_entity_order;

    use super::*;
    use crate::world::entities::entity_limits::{Exemption, ExemptionScope};

    #[test]
    fn a_panic_of_the_helper_ends_only_the_contained_work() -> std::thread::Result<()> {
        use crate::containment::{contain, is_contained};

        let on_helper = || {
            let mut context = ThreadContext::capture();
            let helper = std::thread::spawn(move || {
                let contained = context.enter(is_contained);
                assert!(!is_contained(), "the helper's own work is not contained");
                (contained, context)
            });
            helper.join().map(|(contained, context)| {
                context.restore();
                contained
            })
        };
        assert!(!on_helper()?);
        assert!(matches!(contain("a client", on_helper), Ok(Ok(true))));

        let context = contain("a client", ThreadContext::capture);
        context.map(ThreadContext::restore).ok();
        assert!(!is_contained(), "the client is gone, its thread goes on");
        Ok(())
    }

    #[test]
    fn another_thread_continues_the_work() -> std::thread::Result<()> {
        mark_server_tick_thread();
        set_entity_order(Some(7));
        let exemption = ExemptionScope::enter(Exemption::Items);

        let mut context = ThreadContext::capture();
        assert_eq!(context.origin(), ThreadOrigin::ServerTick);
        assert_eq!(next_entity_order(), None, "the work left this thread");

        let context = std::thread::spawn(move || {
            let order = context.enter(|| {
                let mut exemptions = (0, 0);
                entity_limits::swap_exemptions(&mut exemptions);
                assert_eq!(exemptions, (1, 0));
                entity_limits::swap_exemptions(&mut exemptions);
                next_entity_order()
            });
            assert_eq!(order, Some(7));
            assert_eq!(next_entity_order(), None, "the helper is free again");
            assert_eq!(ThreadContext::capture().origin(), ThreadOrigin::Loose);
            context
        })
        .join()?;

        context.restore();
        assert_eq!(next_entity_order(), Some(8), "the helper's order counts");
        drop(exemption);
        assert_eq!(ThreadContext::capture().exemptions, (0, 0));
        Ok(())
    }
}
