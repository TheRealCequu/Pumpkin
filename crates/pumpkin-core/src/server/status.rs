//! Numbers about the regions for the people who run the server, and the bars that show them.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use dashmap::DashMap;
use pumpkin_protocol::java::client::play::CActionBar;
use pumpkin_region::TickStats;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::text::{
    TextComponent,
    color::RGBColor,
    flame::{BLAZE, INFERNO, SPARK},
};
use rustc_hash::FxBuildHasher;
use sysinfo::{MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use uuid::Uuid;

use super::Server;
use crate::{
    entity::{EntityBase, player::Player},
    world::{
        World,
        bossbar::{Bossbar, BossbarColor, BossbarDivisions},
        region::{RegionState, threads::RegionReport},
    },
};

/// The bars show the last seconds, so they react quickly but don't flicker.
const WINDOW: Duration = Duration::from_secs(5);

/// `ratio` 0 is idle, 1 is the limit.
#[must_use]
pub const fn load_color(ratio: f64) -> RGBColor {
    if ratio <= 0.5 {
        SPARK
    } else if ratio <= 0.8 {
        BLAZE
    } else {
        INFERNO
    }
}

#[must_use]
pub fn tps_color(tps: f64, target: f64) -> RGBColor {
    if tps >= target * 0.95 {
        SPARK
    } else if tps >= target * 0.75 {
        BLAZE
    } else {
        INFERNO
    }
}

#[must_use]
pub fn value(text: impl Into<String>, color: RGBColor) -> TextComponent {
    TextComponent::text(text.into()).color_rgb(color)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusBar {
    Tps,
    Memory,
    Regions,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    BossBar,
    ActionBar,
}

struct ShownBar {
    kind: StatusBar,
    placement: Placement,
    /// Id of the boss bar.
    id: Uuid,
}

/// The status bars players switched on. They last until the player leaves.
#[derive(Default)]
pub struct StatusBars {
    players: DashMap<Uuid, Vec<ShownBar>, FxBuildHasher>,
    system: Mutex<Option<System>>,
}

/// Process memory and what it may use, in bytes.
#[derive(Clone, Copy)]
pub struct MemoryUse {
    pub used: u64,
    pub limit: u64,
}

impl MemoryUse {
    #[must_use]
    pub fn ratio(self) -> f64 {
        self.used as f64 / self.limit.max(1) as f64
    }
}

impl StatusBars {
    /// Switches the bar and returns whether it is on now. A `placement` keeps it on and only
    /// moves it.
    pub fn toggle(&self, player: &Player, kind: StatusBar, placement: Option<Placement>) -> bool {
        let mut bars = self.players.entry(player.gameprofile.id).or_default();
        if let Some(index) = bars.iter().position(|bar| bar.kind == kind) {
            let old = bars.swap_remove(index);
            if old.placement == Placement::BossBar {
                player.remove_bossbar(old.id);
            }
            if placement.is_none() {
                return false;
            }
        }
        let bar = ShownBar {
            kind,
            placement: placement.unwrap_or(Placement::BossBar),
            id: Uuid::new_v4(),
        };
        if bar.placement == Placement::BossBar {
            let mut boss_bar = Bossbar::new(TextComponent::text("..."));
            boss_bar.uuid = bar.id;
            boss_bar.division = BossbarDivisions::Notches20;
            player.send_bossbar(&boss_bar);
        }
        bars.push(bar);
        true
    }

    pub(super) fn update(&self, server: &Server) {
        if self.players.is_empty() {
            return;
        }
        self.players
            .retain(|id, bars| !bars.is_empty() && server.get_player_by_uuid(*id).is_some());
        let mut memory = None;
        let mut regions = None;
        for entry in &self.players {
            let Some(player) = server.get_player_by_uuid(*entry.key()) else {
                continue;
            };
            for bar in entry.value() {
                let (text, ratio) = match bar.kind {
                    StatusBar::Tps => tps_text(server, &player),
                    StatusBar::Memory => memory_text(*memory.get_or_insert_with(|| self.memory())),
                    StatusBar::Regions => {
                        regions.get_or_insert_with(|| regions_text(server)).clone()
                    }
                };
                show(&player, bar, text, ratio);
            }
        }
    }

    /// Reads the memory use of this process.
    pub fn memory(&self) -> MemoryUse {
        let mut system = self
            .system
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if system.is_none() {
            *system = System::new().ok();
        }
        let Some(system) = system.as_mut() else {
            return MemoryUse { used: 0, limit: 0 };
        };
        let pid = Pid::from_u32(std::process::id());
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_memory(),
        );
        MemoryUse {
            used: system.process(pid).map_or(0, sysinfo::Process::memory),
            limit: system
                .cgroup_limits()
                .map_or_else(|| system.total_memory(), |limits| limits.total_memory),
        }
    }
}

fn show(player: &Player, bar: &ShownBar, text: TextComponent, ratio: f64) {
    let text = text.flame();
    match bar.placement {
        Placement::ActionBar => player.try_send_client_packet(&CActionBar::new(&text)),
        Placement::BossBar => {
            let color = if ratio <= 0.8 {
                BossbarColor::Yellow
            } else {
                BossbarColor::Red
            };
            player.update_bossbar_title(&bar.id, text);
            player.update_bossbar_health(&bar.id, ratio.clamp(0.0, 1.0) as f32);
            player.update_bossbar_style(&bar.id, color, BossbarDivisions::Notches20);
        }
    }
}

fn separator() -> TextComponent {
    TextComponent::text("  -  ")
}

fn tps_text(server: &Server, player: &Player) -> (TextComponent, f64) {
    let world = player.world();
    let region = world.region_at(player.get_entity().chunk_pos.load());
    let stats = server.tick_stats(&world, &region, WINDOW);
    let players = world.players_of(&region).len();
    let target = f64::from(server.tick_rate_manager.tickrate());
    let text = TextComponent::text("TPS: ")
        .add_child(value(
            format!("{:.2}", stats.tps),
            tps_color(stats.tps, target),
        ))
        .add_child(separator())
        .add_child(TextComponent::text("MSPT: "))
        .add_child(value(
            format!("{:.2}", stats.mspt),
            load_color(stats.mspt * target / 1000.0),
        ))
        .add_child(separator())
        .add_child(TextComponent::text("Util: "))
        .add_child(value(
            format!("{:.1}%", stats.utilisation * 100.0),
            load_color(stats.utilisation),
        ))
        .add_child(separator())
        .add_child(TextComponent::text("Players: "))
        .add_child(value(players.to_string(), SPARK));
    (text, stats.utilisation)
}

fn memory_text(memory: MemoryUse) -> (TextComponent, f64) {
    let ratio = memory.ratio();
    let text = TextComponent::text("RAM: ")
        .add_child(value(gigabytes(memory.used), load_color(ratio)))
        .add_child(TextComponent::text(" / "))
        .add_child(value(gigabytes(memory.limit), SPARK));
    (text, ratio)
}

#[must_use]
pub fn gigabytes(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / f64::from(1 << 30))
}

fn regions_text(server: &Server) -> (TextComponent, f64) {
    let load = server.region_load(WINDOW);
    let ratio = load.used / load.threads.max(1) as f64;
    let text = TextComponent::text("Regions: ")
        .add_child(value(load.regions.to_string(), SPARK))
        .add_child(separator())
        .add_child(TextComponent::text("Util: "))
        .add_child(value(
            format!("{:.1}% / {}%", load.used * 100.0, load.threads * 100),
            load_color(ratio),
        ))
        .add_child(separator())
        .add_child(TextComponent::text("Players: "))
        .add_child(value(server.get_player_count().to_string(), SPARK));
    (text, ratio)
}

/// The ticks of a region or of the server since a point in time.
pub struct TickLog {
    /// Middle of the region as chunk position, `None` for the server tick.
    pub center: Option<Vector2<i32>>,
    pub chunks: usize,
    pub players: usize,
    pub entities: usize,
    /// Start and duration.
    pub ticks: Vec<(Instant, Duration)>,
}

/// How busy the region threads are.
#[derive(Clone, Copy)]
pub struct RegionLoad {
    pub regions: usize,
    pub threads: usize,
    /// Threads' worth of work, `1.0` is one full thread.
    pub used: f64,
}

impl Server {
    /// The tick speed of a region. The root region shares the server tick.
    pub(crate) fn tick_stats(
        &self,
        world: &World,
        region: &RegionState,
        window: Duration,
    ) -> TickStats {
        self.region_threads()
            .and_then(|threads| threads.stats_of(world, region, window))
            .unwrap_or_else(|| {
                let target = f64::from(self.tick_rate_manager.tickrate());
                let mspt = self.get_mspt();
                TickStats {
                    tps: self.get_tps().min(target),
                    mspt,
                    max_mspt: mspt,
                    utilisation: mspt * target / 1000.0,
                }
            })
    }

    /// The ticks of every region, at most a minute back. Empty without region threads.
    #[must_use]
    pub fn region_ticks_since(&self, since: Instant) -> Vec<TickLog> {
        let regions = self
            .region_threads()
            .map(|threads| threads.ticks_since(since));
        let log = |(region, ticks): (RegionReport, _)| TickLog {
            center: Some(region.center),
            chunks: region.chunks,
            players: region.players,
            entities: region.entities,
            ticks,
        };
        regions.unwrap_or_default().into_iter().map(log).collect()
    }

    #[must_use]
    pub fn region_load(&self, window: Duration) -> RegionLoad {
        let target = f64::from(self.tick_rate_manager.tickrate());
        let server_tick = self.get_mspt() * target / 1000.0;
        self.region_threads().map_or(
            RegionLoad {
                regions: 0,
                threads: 1,
                used: server_tick,
            },
            |threads| {
                let (regions, used) = threads.load(window);
                RegionLoad {
                    regions,
                    threads: threads.thread_count(),
                    used,
                }
            },
        )
    }
}
