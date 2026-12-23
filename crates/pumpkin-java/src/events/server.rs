//! Events of the server. `ServerEvents.java` is the other half.

use super::Connection;

pub const EVENTS: &[Connection] = &[
    (
        "com.destroystokyo.paper.event.server.ServerTickStartEvent",
        fired_by_paper,
    ),
    (
        "com.destroystokyo.paper.event.server.ServerExceptionEvent",
        fired_by_paper,
    ),
    (
        "io.papermc.paper.threadedregions.RegionizedServerInitEvent",
        fired_by_paper,
    ),
    ("org.bukkit.event.server.PluginDisableEvent", fired_by_paper),
    ("org.bukkit.event.server.PluginEnableEvent", fired_by_paper),
    ("org.bukkit.event.server.ServerLoadEvent", fired_by_paper),
    (
        "org.bukkit.event.server.ServiceRegisterEvent",
        fired_by_paper,
    ),
    (
        "org.bukkit.event.server.ServiceUnregisterEvent",
        fired_by_paper,
    ),
    ("org.bukkit.event.world.WorldInitEvent", fired_by_paper),
    ("org.bukkit.event.world.WorldLoadEvent", fired_by_paper),
];

/// Paper, the bridge or the plugins fire it themselves, so there is nothing to connect.
const fn fired_by_paper() {}
