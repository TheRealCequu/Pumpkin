//! Numbers about the regions for the people who run the server, and the bars that show them.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use pumpkin_protocol::java::client::play::CActionBar;
use pumpkin_region::TickStats;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::text::{
    TextComponent,
    color::RGBColor,
    flame::{BLAZE, INFERNO, SPARK},
};
use sysinfo::{MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use uuid::Uuid;

use super::Server;
use crate::{
    command::commands::status_bar,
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

/// A bar a player switched on. It lasts until they leave.
pub(crate) struct ShownBar {
    kind: StatusBar,
    placement: Placement,
    /// Whether the player switched it on, and not somebody else for them.
    own: bool,
    /// Id of the boss bar.
    id: Uuid,
}

/// Fills the status bars of all players.
#[derive(Default)]
pub struct StatusBars {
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

impl Player {
    /// Switches the bar and returns whether it is on now. A `placement` keeps it on and only
    /// moves it. `own`: the player does it.
    pub fn toggle_status_bar(
        &self,
        kind: StatusBar,
        placement: Option<Placement>,
        own: bool,
    ) -> bool {
        let mut bars = self
            .status_bars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) = bars.iter().position(|bar| bar.kind == kind) {
            let old = bars.swap_remove(index);
            if old.placement == Placement::BossBar {
                self.remove_bossbar(old.id);
            }
            if placement.is_none() {
                return false;
            }
        }
        let bar = ShownBar {
            kind,
            placement: placement.unwrap_or(Placement::BossBar),
            own,
            id: Uuid::new_v4(),
        };
        if bar.placement == Placement::BossBar {
            let mut boss_bar = Bossbar::new(TextComponent::text("..."));
            boss_bar.uuid = bar.id;
            boss_bar.division = BossbarDivisions::Notches20;
            self.send_bossbar(&boss_bar);
        }
        bars.push(bar);
        true
    }

    /// Takes the bars away that the player switched on but may no longer see.
    pub(crate) fn check_status_bars(self: &Arc<Self>, server: &Server) {
        let bars = || {
            self.status_bars
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let has_own = bars().iter().any(|bar| bar.own);
        // The plugins are asked without the lock.
        if !has_own || self.has_permission(server, status_bar::PERMISSION) {
            return;
        }
        for bar in bars().extract_if(.., |bar| bar.own) {
            if bar.placement == Placement::BossBar {
                self.remove_bossbar(bar.id);
            }
        }
    }
}

impl StatusBars {
    pub(super) fn update(&self, server: &Server) {
        let mut memory = None;
        let mut regions = None;
        server.for_each_player(|player| {
            let bars = player
                .status_bars
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for bar in bars.iter() {
                let (text, ratio) = match bar.kind {
                    StatusBar::Tps => tps_text(server, player),
                    StatusBar::Memory => memory_text(*memory.get_or_insert_with(|| self.memory())),
                    StatusBar::Regions => {
                        regions.get_or_insert_with(|| regions_text(server)).clone()
                    }
                };
                show(player, bar, text, ratio);
            }
        });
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

/// How busy the threads that tick are.
#[derive(Clone, Copy, Default)]
pub struct RegionLoad {
    pub regions: usize,
    /// The region threads and those of the whole worlds.
    pub threads: usize,
    /// Threads' worth of work, `1.0` is one full thread.
    pub used: f64,
}

impl Server {
    /// The tick speed of a region. The root region shares the server tick, unless it is a whole
    /// world.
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
        let threads = self.region_threads();
        let mut load = threads.map_or_else(RegionLoad::default, |threads| threads.load(window));
        if !self.splits_worlds() {
            // The worlds that share the server tick.
            let target = f64::from(self.tick_rate_manager.tickrate());
            load.threads += 1;
            load.used += self.get_mspt() * target / 1000.0;
        }
        load
    }
}

#[cfg(test)]
mod tests {
    use pumpkin_data::{dimension::Dimension, packet::CURRENT_MC_VERSION};
    use pumpkin_protocol::{
        java::{
            client::play::{CBossEvent, CKeepAlive},
            packet_decoder::TCPNetworkDecoder,
        },
        packet::MultiVersionJavaPacket,
    };

    use pumpkin_util::PermissionLvl;

    use super::*;
    use crate::entity::ai::test_support;

    #[tokio::test(flavor = "multi_thread")]
    async fn who_is_no_operator_any_more_loses_their_own_bars()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Former")?;
        let set_level = |level| {
            let dispatcher = server.command_dispatcher.load();
            player.set_permission_lvl(&server, level, &dispatcher);
        };
        let shown = || -> Vec<StatusBar> {
            let bars = player.status_bars.lock().unwrap();
            bars.iter().map(|bar| bar.kind).collect()
        };
        set_level(PermissionLvl::Two);
        player.toggle_status_bar(StatusBar::Tps, None, true);
        player.toggle_status_bar(StatusBar::Memory, None, false);
        set_level(PermissionLvl::Three);
        assert_eq!(shown(), [StatusBar::Tps, StatusBar::Memory]);
        set_level(PermissionLvl::Zero);
        assert_eq!(shown(), [StatusBar::Memory]);
        Ok(())
    }

    #[tokio::test]
    async fn a_bar_survives_a_change_of_world() -> Result<(), Box<dyn std::error::Error>> {
        const MARKER: i64 = 7;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, peer) = test_support::java_sound_recipient(&server, &world, "Traveller")?;
        let mut decoder = TCPNetworkDecoder::new(tokio::io::BufReader::new(peer));
        player.toggle_status_bar(StatusBar::Regions, None, true);

        // A player who changes worlds is in neither for a moment.
        world.remove_player(&player, false).await;
        server.status_bars.update(&server);
        player.try_send_client_packet(&CKeepAlive::new(MARKER));
        test_support::read_java_packets_through_marker(&mut decoder, CURRENT_MC_VERSION, MARKER)
            .await?;

        world.add_player(&player)?;
        server.status_bars.update(&server);
        player.try_send_client_packet(&CKeepAlive::new(MARKER));
        let packets = test_support::read_java_packets_through_marker(
            &mut decoder,
            CURRENT_MC_VERSION,
            MARKER,
        )
        .await?;
        let boss_event = CBossEvent::to_id(CURRENT_MC_VERSION);
        assert!(packets.iter().any(|packet| packet.id == boss_event));
        Ok(())
    }
}
