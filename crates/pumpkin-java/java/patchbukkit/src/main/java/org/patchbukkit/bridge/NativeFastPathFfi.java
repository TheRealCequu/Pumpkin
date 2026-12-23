package org.patchbukkit.bridge;

import io.netty.buffer.ByteBuf;
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemoryLayout;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.ValueLayout;
import java.lang.invoke.MethodHandle;
import java.util.UUID;
import org.patchbukkit.inventory.Mirrors;

/**
 * Calls that plugins make thousands of times in a tick. They pass numbers instead of messages. The
 * other half is src/calls/fast_path.rs. All of them throw a {@link NativeCallException} if the
 * server can't do it.
 */
public final class NativeFastPathFfi {

    private static final Linker LINKER = Linker.nativeLinker();
    private static final MemoryLayout INT = ValueLayout.JAVA_INT;
    private static final MemoryLayout LONG = ValueLayout.JAVA_LONG;
    private static final MemoryLayout FLOAT = ValueLayout.JAVA_FLOAT;
    private static final MemoryLayout DOUBLE = ValueLayout.JAVA_DOUBLE;
    private static final MemoryLayout POINTER = ValueLayout.ADDRESS;

    private static final int PACKET_SCRATCH_SIZE = 64 * 1024;

    /** x, y, z, the velocity, yaw and pitch of an entity. */
    private static final ThreadLocal<MemorySegment> ENTITY_STATE =
        ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(ValueLayout.JAVA_DOUBLE, 8));
    private static final ThreadLocal<MemorySegment> PACKET_SCRATCH =
        ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(PACKET_SCRATCH_SIZE, 8));

    private static volatile boolean initialized;
    private static MethodHandle getBlockStateId;
    private static MethodHandle setBlockStateId;
    private static MethodHandle teleportEntity;
    private static MethodHandle setEntityVelocity;
    private static MethodHandle setPacketInterception;
    private static MethodHandle syncEntityState;
    private static MethodHandle sendRawPacket;
    private static MethodHandle loadChunk;
    private static MethodHandle isChunkGenerated;

    private NativeFastPathFfi() {}

    /** Gets the addresses in the order of fast_path::addresses. */
    public static void init(long[] addresses) {
        getBlockStateId = bind(addresses[0], LONG, LONG, INT, INT, INT);
        setBlockStateId = bind(addresses[1], LONG, LONG, INT, INT, INT, INT, INT);
        teleportEntity = bind(addresses[2], LONG, LONG, LONG, LONG, DOUBLE, DOUBLE, DOUBLE, FLOAT, FLOAT);
        setEntityVelocity = bind(addresses[3], LONG, LONG, DOUBLE, DOUBLE, DOUBLE);
        setPacketInterception = bind(addresses[4], INT);
        syncEntityState = bind(addresses[5], LONG, LONG, POINTER);
        sendRawPacket = bind(addresses[6], LONG, LONG, POINTER, INT);
        loadChunk = bind(addresses[7], LONG, LONG, INT, INT, INT);
        isChunkGenerated = bind(addresses[8], LONG, LONG, INT, INT);
        initialized = true;
    }

    private static MethodHandle bind(long address, MemoryLayout... arguments) {
        return LINKER.downcallHandle(MemorySegment.ofAddress(address), FunctionDescriptor.of(ValueLayout.JAVA_INT, arguments));
    }

    /** Whether there is a server. Only tests run without one. */
    public static boolean isInitialized() {
        return initialized;
    }

    private static int check(String name, int answer) {
        if (answer < 0) throw new NativeCallException(name, "failed, the log says why");
        return answer;
    }

    /** A handle only throws if its signature is wrong. */
    private static RuntimeException broken(String name, Throwable thrown) {
        if (thrown instanceof RuntimeException failure) throw failure;
        if (thrown instanceof Error error) throw error;
        return new IllegalStateException(name, thrown);
    }

    /** The number of the block state, the same as in {@code Block.stateById}. Loads the chunk if needed. */
    public static int getBlockStateId(UUID world, int x, int y, int z) {
        try {
            return check("getBlockStateId", (int) getBlockStateId.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z));
        } catch (Throwable t) {
            throw broken("getBlockStateId", t);
        }
    }

    /**
     * @param flags those of {@code Level.setBlock}
     * @return whether there is a different block now
     */
    public static boolean setBlockStateId(UUID world, int x, int y, int z, int state, int flags) {
        // The block can be a chest.
        Mirrors.flushSlots();
        Mirrors.expire();
        try {
            return check("setBlockStateId", (int) setBlockStateId.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z, state, flags)) != 0;
        } catch (Throwable t) {
            throw broken("setBlockStateId", t);
        }
    }

    public static boolean teleportEntity(UUID entity, UUID world, double x, double y, double z, float yaw, float pitch) {
        try {
            return check("teleportEntity", (int) teleportEntity.invokeExact(
                entity.getMostSignificantBits(), entity.getLeastSignificantBits(),
                world.getMostSignificantBits(), world.getLeastSignificantBits(),
                x, y, z, yaw, pitch)) != 0;
        } catch (Throwable t) {
            throw broken("teleportEntity", t);
        }
    }

    public static boolean setEntityVelocity(UUID entity, double x, double y, double z) {
        try {
            return check("setEntityVelocity", (int) setEntityVelocity.invokeExact(
                entity.getMostSignificantBits(), entity.getLeastSignificantBits(), x, y, z)) != 0;
        } catch (Throwable t) {
            throw broken("setEntityVelocity", t);
        }
    }

    /** Whether the server sends every packet through the pipelines of the virtual channels. */
    public static void setPacketInterception(boolean enabled) {
        try {
            check("setPacketInterception", (int) setPacketInterception.invokeExact(enabled ? 1 : 0));
        } catch (Throwable t) {
            throw broken("setPacketInterception", t);
        }
    }

    /** Copies position, rotation and velocity from the server. */
    public static boolean syncNmsEntityState(net.minecraft.world.entity.Entity entity) {
        UUID id = entity.getUUID();
        MemorySegment state = ENTITY_STATE.get();
        try {
            int found = check("syncNmsEntityState", (int) syncEntityState.invokeExact(
                id.getMostSignificantBits(), id.getLeastSignificantBits(), state));
            if (found == 0) return false;
        } catch (Throwable t) {
            throw broken("syncNmsEntityState", t);
        }
        entity.setPosRaw(at(state, 0), at(state, 1), at(state, 2));
        entity.setDeltaMovement(at(state, 3), at(state, 4), at(state, 5));
        entity.setYRot((float) at(state, 6));
        entity.setXRot((float) at(state, 7));
        return true;
    }

    private static double at(MemorySegment state, int index) {
        return state.getAtIndex(ValueLayout.JAVA_DOUBLE, index);
    }

    /** Sends a packet as it is. */
    public static boolean sendRawPacket(UUID player, ByteBuf packet) {
        int length = packet.readableBytes();
        if (packet.hasMemoryAddress()) {
            return sendRawPacket(player, MemorySegment.ofAddress(packet.memoryAddress() + packet.readerIndex()), length);
        }
        if (length <= PACKET_SCRATCH_SIZE) {
            return sendCopy(player, packet, PACKET_SCRATCH.get(), length);
        }
        try (Arena arena = Arena.ofConfined()) {
            return sendCopy(player, packet, arena.allocate(length), length);
        }
    }

    private static boolean sendCopy(UUID player, ByteBuf packet, MemorySegment memory, int length) {
        packet.getBytes(packet.readerIndex(), memory.asSlice(0, length).asByteBuffer());
        return sendRawPacket(player, memory, length);
    }

    private static boolean sendRawPacket(UUID player, MemorySegment bytes, int length) {
        try {
            return check("sendRawPacket", (int) sendRawPacket.invokeExact(
                player.getMostSignificantBits(), player.getLeastSignificantBits(), bytes, length)) != 0;
        } catch (Throwable t) {
            throw broken("sendRawPacket", t);
        }
    }

    /** @return 1 if the chunk is loaded now, 0 if it was never generated */
    public static int loadChunk(long worldHigh, long worldLow, int x, int z, int generate) {
        try {
            return check("loadChunk", (int) loadChunk.invokeExact(worldHigh, worldLow, x, z, generate));
        } catch (Throwable t) {
            throw broken("loadChunk", t);
        }
    }

    /** @return 1 if the chunk is loaded or saved, 0 if not */
    public static int isChunkGenerated(long worldHigh, long worldLow, int x, int z) {
        try {
            return check("isChunkGenerated", (int) isChunkGenerated.invokeExact(worldHigh, worldLow, x, z));
        } catch (Throwable t) {
            throw broken("isChunkGenerated", t);
        }
    }
}
