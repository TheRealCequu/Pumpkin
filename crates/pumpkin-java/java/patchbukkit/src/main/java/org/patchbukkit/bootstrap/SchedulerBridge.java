package org.patchbukkit.bootstrap;

import com.destroystokyo.paper.event.server.ServerTickStartEvent;
import io.papermc.paper.adventure.providers.ClickCallbackProviderImpl;
import io.papermc.paper.threadedregions.EntityScheduler;
import io.papermc.paper.threadedregions.scheduler.FoliaGlobalRegionScheduler;
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.lang.invoke.VarHandle;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.util.thread.BlockableEventLoop;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.scheduler.CraftScheduler;
import org.patchbukkit.bridge.NativeCall;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.network.ShadowPlayers;
import org.patchbukkit.network.VirtualChannelManager;
import org.patchbukkit.world.ChunkValues;
import org.patchbukkit.world.ShadowBlockEntities;
import org.patchbukkit.world.WorldSettings;

/** What Paper does for its plugins in a server tick. Called by src/calls/scheduler.rs, once per tick. */
public final class SchedulerBridge {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static final VarHandle TICK_COUNT;
    private static final VarHandle TASK_TICK_COUNT;
    private static final MethodHandle RUN_ALL_TASKS;

    static {
        try {
            TICK_COUNT = MethodHandles.privateLookupIn(MinecraftServer.class, MethodHandles.lookup())
                .findVarHandle(MinecraftServer.class, "tickCount", int.class);
            TASK_TICK_COUNT = MethodHandles.privateLookupIn(MinecraftServer.class, MethodHandles.lookup())
                .findVarHandle(MinecraftServer.class, "tickTaskTickCount", AtomicInteger.class);
            RUN_ALL_TASKS = MethodHandles.privateLookupIn(BlockableEventLoop.class, MethodHandles.lookup())
                .findVirtual(BlockableEventLoop.class, "runAllTasks", MethodType.methodType(void.class));
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private SchedulerBridge() {}

    /** The order is that of MinecraftServer.tickServer and tickChildren. */
    public static void tick() {
        DedicatedServer server = HeadlessPaperServer.get();
        int tick = ++MinecraftServer.currentTick;
        TICK_COUNT.set(server, tick);
        Mirrors.begin();
        NativeCall.changed();

        run("The time of the worlds", WorldSettings::tick);
        run("The data of the chunks", ChunkValues::flush);
        run("The entities", ShadowEntities::tick);
        run("The queued tasks", () -> runAllTasks(server));
        run("The start of the tick", () -> new ServerTickStartEvent(tick).callEvent());
        run("The Bukkit scheduler", () -> ((CraftScheduler) Bukkit.getScheduler()).mainThreadHeartbeat());
        run("The global region scheduler", () -> ((FoliaGlobalRegionScheduler) Bukkit.getGlobalRegionScheduler()).tick());
        for (EntityScheduler scheduler : server.entitySchedulerTickList.getAllSchedulers()) {
            if (!scheduler.isRetired()) run("An entity scheduler", scheduler::executeTick);
        }
        run("The click callbacks", () -> {
            ClickCallbackProviderImpl.ADVENTURE_CLICK_MANAGER.handleQueue(tick);
            ClickCallbackProviderImpl.DIALOG_CLICK_MANAGER.handleQueue(tick);
        });
        for (Runnable queued; (queued = server.processQueue.poll()) != null; ) {
            run("A queued task", queued);
        }
        run("The players", ShadowPlayers::tick);
        run("The virtual channels", VirtualChannelManager.getInstance()::tickChannels);
        run("The commands", CommandBridge::sync);
        run("The inventories", Mirrors::flushAll);
        Mirrors.end();
    }

    private static void runAllTasks(DedicatedServer server) {
        // A task waits for the tick after the one in which it was queued.
        ((AtomicInteger) TASK_TICK_COUNT.get(server)).incrementAndGet();
        try {
            RUN_ALL_TASKS.invoke(server);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable e) {
            throw new IllegalStateException(e);
        }
    }

    /** A plugin that fails must not take the tick away from the others. */
    private static void run(String what, Runnable work) {
        try {
            work.run();
            ShadowBlockEntities.flush();
        } catch (Throwable t) {
            LOGGER.log(Level.SEVERE, what + " failed", t);
        }
    }
}
