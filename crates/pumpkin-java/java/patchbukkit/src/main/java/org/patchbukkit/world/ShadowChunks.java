package org.patchbukkit.world;

import com.google.common.collect.MapMaker;
import java.lang.reflect.Field;
import java.util.List;
import java.util.Map;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.Block;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.NativeFastPathFfi;
import patchbukkit.world.ChunkCoordProto;
import patchbukkit.world.GetLoadedChunksRequest;
import patchbukkit.world.WorldCalls;

/** The chunks that somebody in Java holds. */
public final class ShadowChunks {

    private static final Map<ServerLevel, Map<Long, ShadowChunk>> CHUNKS = new MapMaker().weakKeys().makeMap();

    private ShadowChunks() {}

    /** Does not look whether the server has the chunk. */
    static ShadowChunk get(ServerLevel level, int x, int z) {
        return CHUNKS.computeIfAbsent(level, key -> new MapMaker().weakValues().makeMap())
            .computeIfAbsent(ChunkPos.pack(x, z), key -> new ShadowChunk(level, x, z));
    }

    static List<ChunkCoordProto> loaded(ServerLevel level) {
        return WorldCalls.getLoadedChunks(
            GetLoadedChunksRequest.newBuilder()
                .setWorldUuid(BridgeUtils.convertUuid(level.getWorld().getUID()))
                .build()
        ).getChunksList();
    }

    /** Leads the scheduled ticks of a new level to the server. */
    public static void attach(ServerLevel level) {
        set(level, "blockTicks", new ShadowTicks<Block>(
            level, NativeFastPathFfi.SCHEDULE_BLOCK_TICK, NativeFastPathFfi.HAS_BLOCK_TICK,
            block -> Block.getId(block.defaultBlockState())));
        set(level, "fluidTicks", new ShadowTicks<net.minecraft.world.level.material.Fluid>(
            level, NativeFastPathFfi.SCHEDULE_FLUID_TICK, NativeFastPathFfi.HAS_FLUID_TICK, ShadowTicks::fluid));
        WorldSettings.attach(level);
    }

    private static void set(ServerLevel level, String name, Object value) {
        try {
            Field field = ServerLevel.class.getDeclaredField(name);
            field.setAccessible(true);
            field.set(level, value);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }
}
