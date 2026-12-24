package phynix.probe;

import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.TimeUnit;
import org.bukkit.Bukkit;

/** Threads: who is the main thread, what may wait, and plugins that hang. */
record ThreadProbe(Probe probe) {
    private static final long PATIENCE = 20;

    void register(Map<String, Action> actions) {
        actions.put("primary", call -> Bukkit.isPrimaryThread());
        actions.put("tick", call -> Bukkit.getCurrentTick());
        actions.put("owned", call -> Bukkit.isOwnedByCurrentRegion(call.location(0)));
        actions.put("sleep", call -> {
            Thread.sleep(call.number(0));
            return "slept";
        });
        actions.put("hang", call -> {
            probe.answer("hanging", true, null);
            while (true) {
                Thread.onSpinWait();
            }
        });
        actions.put("sleep-at-disable", call -> {
            probe.disableMillis = call.number(0);
            return "set";
        });
        actions.put("exit", call -> {
            System.exit(3);
            return "still there";
        });
        actions.put("shutdown", call -> {
            Bukkit.shutdown();
            return "asked";
        });
        actions.put("fire", call -> {
            Bukkit.getPluginManager().callEvent(new ProbeEvent(0));
            return "fired";
        });
        // From another thread: the value has to come from the main one.
        actions.put("sync-method", call -> Bukkit.getScheduler().callSyncMethod(probe, () -> {
            Map<String, Object> seen = new LinkedHashMap<>();
            seen.put("primary", Bukkit.isPrimaryThread());
            seen.put("block", Bukkit.getWorlds().getFirst().getBlockAt(0, -61, 0).getType());
            return seen;
        }).get(PATIENCE, TimeUnit.SECONDS));
        // Waits for the main thread from an event of another thread, as LuckPerms and others do.
        actions.put("scheduled", call -> {
            var latch = new java.util.concurrent.CountDownLatch(call.number(0));
            for (int run = 0; run < call.number(0); run++) {
                Bukkit.getScheduler().runTask(probe, latch::countDown);
            }
            return latch.await(PATIENCE, TimeUnit.SECONDS);
        });
    }
}
