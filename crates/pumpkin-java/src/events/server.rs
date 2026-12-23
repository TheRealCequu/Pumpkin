//! Events of the server. `ServerEvents.java` is the other half.

pub fn connect(class: &str) -> bool {
    is_fired_by_paper(class)
}

/// What Paper, the bridge or the plugins fire themselves, so there is nothing to connect.
fn is_fired_by_paper(class: &str) -> bool {
    matches!(
        class,
        "com.destroystokyo.paper.event.server.ServerTickStartEvent"
            | "com.destroystokyo.paper.event.server.ServerExceptionEvent"
            | "io.papermc.paper.threadedregions.RegionizedServerInitEvent"
            | "org.bukkit.event.server.PluginDisableEvent"
            | "org.bukkit.event.server.PluginEnableEvent"
            | "org.bukkit.event.server.ServerLoadEvent"
            | "org.bukkit.event.server.ServiceRegisterEvent"
            | "org.bukkit.event.server.ServiceUnregisterEvent"
            | "org.bukkit.event.world.WorldInitEvent"
            | "org.bukkit.event.world.WorldLoadEvent"
    )
}
