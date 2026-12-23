//! Independent world regions and the threads that tick them.
//!
//! - [`Regionizer`] groups a world's active chunks into regions. Regions that come close to
//!   each other merge, regions that fall apart split. Two regions never own the same section.
//! - [`RegionScheduler`] ticks every region on its own schedule, so an overloaded region does
//!   not slow the others down.
//! - [`Gate`] holds the ticks back while one thread needs all regions for itself.
//!
//! The crate knows nothing about Minecraft. What a region stores and does in a tick comes from
//! [`RegionData`] and [`Tickable`].

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::panic))]

pub mod gate;
mod regionizer;
mod scheduler;

pub use gate::{Gate, Pause, StopError, Stopped, Tick};
pub use regionizer::{
    Region, RegionData, RegionHooks, Regionizer, RegionizerConfig, SECTION_SHIFT, Section,
    SectionMap, section_of,
};
pub use scheduler::{
    MAX_CATCH_UP_TICKS, RegionScheduler, RunningTick, TickHandle, TickOutcome, TickStats, Tickable,
};
