package org.patchbukkit.bootstrap;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import net.bytebuddy.implementation.MethodDelegation;
import net.bytebuddy.implementation.bind.annotation.Argument;
import net.bytebuddy.implementation.bind.annotation.RuntimeType;
import net.bytebuddy.implementation.bind.annotation.This;
import net.bytebuddy.matcher.ElementMatchers;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import org.bukkit.Chunk;
import org.bukkit.Location;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.entity.Player;
import org.bukkit.plugin.Plugin;
import org.patchbukkit.world.WorldHooks;
import org.patchbukkit.world.WorldSettings;

/** The chunk tickets and players of a world. The rest is in {@link WorldHooks} and {@link WorldSettings}. */
public final class WorldBridge {

    public static final Map<Level, Integer> VIEW_DISTANCES = new ConcurrentHashMap<>();
    public static final Map<Level, Integer> SIMULATION_DISTANCES = new ConcurrentHashMap<>();
    public static final Map<Level, Integer> SEND_VIEW_DISTANCES = new ConcurrentHashMap<>();
    public static final Map<Level, Map<Long, Set<Plugin>>> PLUGIN_CHUNK_TICKETS = new ConcurrentHashMap<>();

    private WorldBridge() {}

    public static void patch() {
        WorldHooks.patch();
        WorldSettings.patch();
        BridgePatcher.register(Level.class, "WorldBridge", builder -> builder
            .method(ElementMatchers.named("getCraftServer").and(ElementMatchers.takesNoArguments()))
            .intercept(MethodDelegation.to(LevelInterceptor.class))
        );

        BridgePatcher.register(CraftWorld.class, "WorldBridge", builder -> builder
            .method(ElementMatchers.named("refreshChunk").and(ElementMatchers.takesArguments(int.class, int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getPlayerCount").and(ElementMatchers.takesArguments(0)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getPlayersSeeingChunk").and(ElementMatchers.takesArguments(int.class, int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getPlayersSeeingChunk").and(ElementMatchers.takesArguments(Chunk.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getViewDistance").and(ElementMatchers.takesArguments(0)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("setViewDistance").and(ElementMatchers.takesArguments(int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getSimulationDistance").and(ElementMatchers.takesArguments(0)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("setSimulationDistance").and(ElementMatchers.takesArguments(int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getSendViewDistance").and(ElementMatchers.takesArguments(0)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("setSendViewDistance").and(ElementMatchers.takesArguments(int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("addPluginChunkTicket").and(ElementMatchers.takesArguments(int.class, int.class, Plugin.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("removePluginChunkTicket").and(ElementMatchers.takesArguments(int.class, int.class, Plugin.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("removePluginChunkTickets").and(ElementMatchers.takesArguments(Plugin.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getPluginChunkTickets").and(ElementMatchers.takesArguments(int.class, int.class)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
            .method(ElementMatchers.named("getPluginChunkTickets").and(ElementMatchers.takesArguments(0)))
            .intercept(MethodDelegation.to(CraftWorldChunkInterceptor.class))
        );
    }

    public static final class LevelInterceptor {
        public static org.bukkit.craftbukkit.CraftServer getCraftServer() {
            return HeadlessPaperServer.get().server;
        }
    }

    public static final class CraftWorldChunkInterceptor {

        @RuntimeType
        public static boolean refreshChunk(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z
        ) {
            return WorldSettings.resendChunk(world.getHandle(), x, z);
        }

        @RuntimeType
        public static int getPlayerCount(@This CraftWorld world) {
            if (world == null) return 0;
            int count = 0;
            Collection<? extends Player> players = org.bukkit.Bukkit.getOnlinePlayers();
            if (players != null) {
                for (Player player : players) {
                    if (player != null && world.equals(player.getWorld())) {
                        count++;
                    }
                }
            }
            return count;
        }

        @RuntimeType
        public static Collection<Player> getPlayersSeeingChunk(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z
        ) {
            if (world == null || !world.isChunkLoaded(x, z)) {
                return Collections.emptySet();
            }
            int viewDistance = getViewDistance(world);
            List<Player> result = new ArrayList<>();
            Collection<? extends Player> players = org.bukkit.Bukkit.getOnlinePlayers();
            if (players != null) {
                for (Player player : players) {
                    if (player == null || !world.equals(player.getWorld())) continue;
                    Location loc = player.getLocation();
                    if (loc == null) continue;
                    int px = loc.getBlockX() >> 4;
                    int pz = loc.getBlockZ() >> 4;
                    if (Math.max(Math.abs(px - x), Math.abs(pz - z)) <= viewDistance) {
                        result.add(player);
                    }
                }
            }
            return Collections.unmodifiableCollection(result);
        }

        @RuntimeType
        public static Collection<Player> getPlayersSeeingChunk(
            @This CraftWorld world,
            @Argument(0) Chunk chunk
        ) {
            if (chunk == null) {
                throw new IllegalArgumentException("chunk cannot be null");
            }
            return getPlayersSeeingChunk(world, chunk.getX(), chunk.getZ());
        }

        @RuntimeType
        public static int getViewDistance(@This CraftWorld world) {
            if (world == null || world.getHandle() == null) return 10;
            Integer dist = VIEW_DISTANCES.get(world.getHandle());
            if (dist != null) return dist;
            try {
                if (org.bukkit.Bukkit.getServer() != null) {
                    return org.bukkit.Bukkit.getServer().getViewDistance();
                }
            } catch (Throwable ignored) {}
            return 10;
        }

        @RuntimeType
        public static void setViewDistance(@This CraftWorld world, @Argument(0) int viewDistance) {
            if (world != null && world.getHandle() != null) {
                VIEW_DISTANCES.put(world.getHandle(), Math.max(2, Math.min(32, viewDistance)));
            }
        }

        @RuntimeType
        public static int getSimulationDistance(@This CraftWorld world) {
            if (world == null || world.getHandle() == null) return 10;
            Integer dist = SIMULATION_DISTANCES.get(world.getHandle());
            if (dist != null) return dist;
            try {
                if (org.bukkit.Bukkit.getServer() != null) {
                    return org.bukkit.Bukkit.getServer().getSimulationDistance();
                }
            } catch (Throwable ignored) {}
            return 10;
        }

        @RuntimeType
        public static void setSimulationDistance(@This CraftWorld world, @Argument(0) int simulationDistance) {
            if (world != null && world.getHandle() != null) {
                SIMULATION_DISTANCES.put(world.getHandle(), Math.max(2, Math.min(32, simulationDistance)));
            }
        }

        @RuntimeType
        public static int getSendViewDistance(@This CraftWorld world) {
            if (world == null || world.getHandle() == null) return 10;
            Integer dist = SEND_VIEW_DISTANCES.get(world.getHandle());
            if (dist != null) return dist;
            return getViewDistance(world);
        }

        @RuntimeType
        public static void setSendViewDistance(@This CraftWorld world, @Argument(0) int sendViewDistance) {
            if (world != null && world.getHandle() != null) {
                SEND_VIEW_DISTANCES.put(world.getHandle(), sendViewDistance);
            }
        }

        @RuntimeType
        public static boolean addPluginChunkTicket(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) Plugin plugin
        ) {
            if (plugin == null) {
                throw new IllegalArgumentException("null plugin");
            }
            if (!plugin.isEnabled()) {
                throw new IllegalArgumentException("plugin is not enabled");
            }
            if (world == null || world.getHandle() == null) return false;
            long key = ChunkPos.pack(x, z);
            ServerLevel level = world.getHandle();
            Map<Long, Set<Plugin>> tickets = PLUGIN_CHUNK_TICKETS.computeIfAbsent(level, l -> new ConcurrentHashMap<>());
            Set<Plugin> plugins = tickets.computeIfAbsent(key, k -> ConcurrentHashMap.newKeySet());
            if (!plugins.add(plugin)) return false;
            WorldSettings.holdChunk(level, x, z, true);
            world.getChunkAt(x, z);
            return true;
        }

        @RuntimeType
        public static boolean removePluginChunkTicket(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) Plugin plugin
        ) {
            if (plugin == null) {
                throw new NullPointerException("null plugin");
            }
            if (world == null || world.getHandle() == null) return false;
            long key = ChunkPos.pack(x, z);
            ServerLevel level = world.getHandle();
            Map<Long, Set<Plugin>> tickets = PLUGIN_CHUNK_TICKETS.get(level);
            if (tickets == null) return false;
            Set<Plugin> plugins = tickets.get(key);
            if (plugins == null) return false;
            boolean removed = plugins.remove(plugin);
            if (plugins.isEmpty() && tickets.remove(key) != null) WorldSettings.holdChunk(level, x, z, false);
            return removed;
        }

        @RuntimeType
        public static void removePluginChunkTickets(
            @This CraftWorld world,
            @Argument(0) Plugin plugin
        ) {
            if (plugin == null) {
                throw new NullPointerException("null plugin");
            }
            if (world == null || world.getHandle() == null) return;
            ServerLevel level = world.getHandle();
            Map<Long, Set<Plugin>> tickets = PLUGIN_CHUNK_TICKETS.get(level);
            if (tickets == null) return;
            for (long key : Set.copyOf(tickets.keySet())) {
                removePluginChunkTicket(world, ChunkPos.getX(key), ChunkPos.getZ(key), plugin);
            }
        }

        @RuntimeType
        public static Collection<Plugin> getPluginChunkTickets(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z
        ) {
            if (world == null || world.getHandle() == null) return Collections.emptyList();
            long key = ChunkPos.pack(x, z);
            ServerLevel level = world.getHandle();
            Map<Long, Set<Plugin>> tickets = PLUGIN_CHUNK_TICKETS.get(level);
            if (tickets == null) return Collections.emptyList();
            Set<Plugin> plugins = tickets.get(key);
            return plugins != null ? List.copyOf(plugins) : Collections.emptyList();
        }

        @RuntimeType
        public static Map<Plugin, Collection<Chunk>> getPluginChunkTickets(
            @This CraftWorld world
        ) {
            if (world == null || world.getHandle() == null) return Collections.emptyMap();
            ServerLevel level = world.getHandle();
            Map<Long, Set<Plugin>> tickets = PLUGIN_CHUNK_TICKETS.get(level);
            if (tickets == null || tickets.isEmpty()) {
                return Collections.emptyMap();
            }
            Map<Plugin, Collection<Chunk>> ret = new HashMap<>();
            for (Map.Entry<Long, Set<Plugin>> entry : tickets.entrySet()) {
                long key = entry.getKey();
                int cx = ChunkPos.getX(key);
                int cz = ChunkPos.getZ(key);
                Chunk chunk = world.getChunkAt(cx, cz);
                for (Plugin plugin : entry.getValue()) {
                    ret.computeIfAbsent(plugin, p -> new ArrayList<>()).add(chunk);
                }
            }
            return ret;
        }
    }
}
