package org.patchbukkit.bridge;

import io.netty.buffer.ByteBuf;
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemoryLayout;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.ValueLayout;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;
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

    private static final int SECTION_BLOCKS = 16 * 16 * 16;
    private static final int SECTION_LIGHT = SECTION_BLOCKS / 2;

    private static final ThreadLocal<MemorySegment> SECTION =
        ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(ValueLayout.JAVA_CHAR, SECTION_BLOCKS));
    /** x, y, z, the velocity, yaw and pitch of an entity. */
    private static final ThreadLocal<MemorySegment> ENTITY_STATE =
        ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(ValueLayout.JAVA_DOUBLE, 8));
    private static final ThreadLocal<MemorySegment> PACKET_SCRATCH =
        ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(PACKET_SCRATCH_SIZE, 8));

    private static volatile boolean initialized;
    /** The number in {@code access::STOPS}. */
    private static MemorySegment stops;
    private static MethodHandle errorText;
    private static MethodHandle errorLength;
    private static MethodHandle getBlockStateId;
    private static MethodHandle setBlockStateId;
    private static MethodHandle teleportEntity;
    private static MethodHandle setEntityVelocity;
    private static MethodHandle setPacketInterception;
    private static MethodHandle syncEntityState;
    private static MethodHandle sendRawPacket;
    private static MethodHandle loadChunk;
    private static MethodHandle isChunkGenerated;
    private static MethodHandle isChunkLoaded;
    private static MethodHandle readSectionBlocks;
    private static MethodHandle readSectionBiomes;
    private static MethodHandle readSectionLight;
    private static MethodHandle getBiomeId;
    private static MethodHandle setBiomeId;
    private static MethodHandle getLight;
    private static MethodHandle getHeight;
    private static MethodHandle updateBlock;

    private NativeFastPathFfi() {}

    /** Gets fast_path::functions, the names separated by commas. */
    public static void init(String names, long[] addresses) {
        Map<String, Long> functions = new HashMap<>();
        for (String name : names.split(",")) functions.put(name, addresses[functions.size()]);
        Long counter = functions.remove("stops");
        if (counter == null) throw different("stops");
        stops = MemorySegment.ofAddress(counter).reinterpret(Long.BYTES);
        errorText = bind(functions, "errorText", POINTER);
        errorLength = bind(functions, "errorLength", LONG);
        getBlockStateId = bind(functions, "getBlockStateId", INT, LONG, LONG, INT, INT, INT);
        setBlockStateId = bind(functions, "setBlockStateId", INT, LONG, LONG, INT, INT, INT, INT, INT);
        teleportEntity = bind(functions, "teleportEntity", INT, LONG, LONG, LONG, LONG, DOUBLE, DOUBLE, DOUBLE, FLOAT, FLOAT);
        setEntityVelocity = bind(functions, "setEntityVelocity", INT, LONG, LONG, DOUBLE, DOUBLE, DOUBLE);
        setPacketInterception = bind(functions, "setPacketInterception", INT, INT);
        syncEntityState = bind(functions, "syncEntityState", INT, LONG, LONG, POINTER);
        sendRawPacket = bind(functions, "sendRawPacket", INT, LONG, LONG, POINTER, INT);
        loadChunk = bind(functions, "loadChunk", INT, LONG, LONG, INT, INT, INT);
        isChunkGenerated = bind(functions, "isChunkGenerated", INT, LONG, LONG, INT, INT);
        isChunkLoaded = bind(functions, "isChunkLoaded", INT, LONG, LONG, INT, INT);
        readSectionBlocks = bind(functions, "readSectionBlocks", INT, LONG, LONG, INT, INT, INT, POINTER);
        readSectionBiomes = bind(functions, "readSectionBiomes", INT, LONG, LONG, INT, INT, INT, POINTER);
        readSectionLight = bind(functions, "readSectionLight", INT, LONG, LONG, INT, INT, INT, INT, POINTER);
        getBiomeId = bind(functions, "getBiomeId", INT, LONG, LONG, INT, INT, INT);
        setBiomeId = bind(functions, "setBiomeId", INT, LONG, LONG, INT, INT, INT, INT);
        getLight = bind(functions, "getLight", INT, LONG, LONG, INT, INT, INT);
        getHeight = bind(functions, "getHeight", INT, LONG, LONG, INT, INT, INT);
        updateBlock = bind(functions, "updateBlock", INT, LONG, LONG, INT, INT, INT, INT, INT, INT);
        if (!functions.isEmpty()) throw different(functions.keySet().toString());
        initialized = true;
    }

    private static MethodHandle bind(Map<String, Long> functions, String name, MemoryLayout answer, MemoryLayout... arguments) {
        Long address = functions.remove(name);
        if (address == null) throw different(name);
        return LINKER.downcallHandle(MemorySegment.ofAddress(address), FunctionDescriptor.of(answer, arguments));
    }

    private static IllegalArgumentException different(String name) {
        return new IllegalArgumentException("The jar of the bridge and the server have different calls in NativeFastPathFfi: " + name);
    }

    /** Whether there is a server. Only tests run without one. */
    public static boolean isInitialized() {
        return initialized;
    }

    /** How often jobs have stopped the ticks of the server. Exact on the main thread, which does it. */
    static long stops() {
        return initialized ? stops.get(ValueLayout.JAVA_LONG, 0) : 0;
    }

    private static int check(String name, int answer) throws Throwable {
        if (answer >= 0) return answer;
        MemorySegment text = ((MemorySegment) errorText.invokeExact()).reinterpret((long) errorLength.invokeExact());
        throw new NativeCallException(name, new String(text.toArray(ValueLayout.JAVA_BYTE), StandardCharsets.UTF_8));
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
        try {
            return check("setBlockStateId", (int) setBlockStateId.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z, state, flags)) != 0;
        } catch (Throwable t) {
            throw broken("setBlockStateId", t);
        } finally {
            NativeCall.changed();
            Mirrors.expire();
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
        } finally {
            NativeCall.changed();
        }
    }

    public static boolean setEntityVelocity(UUID entity, double x, double y, double z) {
        try {
            return check("setEntityVelocity", (int) setEntityVelocity.invokeExact(
                entity.getMostSignificantBits(), entity.getLeastSignificantBits(), x, y, z)) != 0;
        } catch (Throwable t) {
            throw broken("setEntityVelocity", t);
        } finally {
            NativeCall.changed();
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
            int found = check("syncEntityState", (int) syncEntityState.invokeExact(
                id.getMostSignificantBits(), id.getLeastSignificantBits(), state));
            if (found == 0) return false;
        } catch (Throwable t) {
            throw broken("syncEntityState", t);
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

    public static boolean isChunkLoaded(UUID world, int x, int z) {
        try {
            return check("isChunkLoaded", (int) isChunkLoaded.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, z)) != 0;
        } catch (Throwable t) {
            throw broken("isChunkLoaded", t);
        }
    }

    /**
     * The numbers of all block states of a section, x first, then z, then y.
     *
     * @param section counts from the bottom of the world
     * @return only one if all of them are the same
     */
    public static char[] readSectionBlocks(UUID world, int x, int section, int z) {
        MemorySegment memory = SECTION.get();
        try {
            int different = check("readSectionBlocks", (int) readSectionBlocks.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, section, z, memory));
            char[] states = new char[different == 0 ? 1 : SECTION_BLOCKS];
            MemorySegment.copy(memory, ValueLayout.JAVA_CHAR, 0, states, 0, states.length);
            return states;
        } catch (Throwable t) {
            throw broken("readSectionBlocks", t);
        }
    }

    /** The same for the numbers of the biomes. */
    public static char[] readSectionBiomes(UUID world, int x, int section, int z) {
        MemorySegment memory = SECTION.get();
        int different;
        try {
            different = check("readSectionBiomes", (int) readSectionBiomes.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, section, z, memory));
        } catch (Throwable t) {
            throw broken("readSectionBiomes", t);
        }
        char[] biomes = new char[different == 0 ? 1 : SECTION_BLOCKS];
        for (int block = 0; block < biomes.length; block++) {
            biomes[block] = (char) Byte.toUnsignedInt(memory.get(ValueLayout.JAVA_BYTE, block));
        }
        return biomes;
    }

    /** The light of a section as Minecraft stores it, four bits for each block. */
    public static byte[] readSectionLight(UUID world, int x, int section, int z, boolean sky) {
        MemorySegment memory = SECTION.get();
        int different;
        try {
            different = check("readSectionLight", (int) readSectionLight.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, section, z, sky ? 1 : 0, memory));
        } catch (Throwable t) {
            throw broken("readSectionLight", t);
        }
        MemorySegment light = memory.asSlice(0, SECTION_LIGHT);
        if (different == 0) light.fill(light.get(ValueLayout.JAVA_BYTE, 0));
        return light.toArray(ValueLayout.JAVA_BYTE);
    }

    /** The place of the biome in the list of {@code WorldCalls.getBiomes}. */
    public static int getBiomeId(UUID world, int x, int y, int z) {
        try {
            return check("getBiomeId", (int) getBiomeId.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z));
        } catch (Throwable t) {
            throw broken("getBiomeId", t);
        }
    }

    public static void setBiomeId(UUID world, int x, int y, int z, int biome) {
        try {
            check("setBiomeId", (int) setBiomeId.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z, biome));
        } catch (Throwable t) {
            throw broken("setBiomeId", t);
        }
    }

    /** @return the sky light in the upper four bits, the block light in the lower ones */
    public static int getLight(UUID world, int x, int y, int z) {
        try {
            return check("getLight", (int) getLight.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z));
        } catch (Throwable t) {
            throw broken("getLight", t);
        }
    }

    /**
     * How far above the bottom of the world the first free place of a column is.
     *
     * @param kind the number of the {@code Heightmap.Types}
     */
    public static int getHeight(UUID world, int kind, int x, int z) {
        try {
            return check("getHeight", (int) getHeight.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), kind, x, z));
        } catch (Throwable t) {
            throw broken("getHeight", t);
        }
    }

    /** Shows the block to the clients again. */
    public static final int SHOW_BLOCK = 0;
    /** Tells the neighbours that there is a new block. Arguments: its state, a direction to leave out or -1. */
    public static final int UPDATE_NEIGHBORS = 1;
    /** Tells the block that a neighbour is new. Arguments: the state of that one. */
    public static final int UPDATE_FROM_NEIGHBOR = 2;
    /** Tells the comparators around a block. Arguments: its state. */
    public static final int UPDATE_COMPARATORS = 3;
    /** Lets the block look at one neighbour, as a fence does. Arguments: the direction, the update flags. */
    public static final int UPDATE_SHAPE = 4;
    /** Arguments: the state of the block, eight times the delay plus the priority from 0 to 6. */
    public static final int SCHEDULE_BLOCK_TICK = 5;
    /** The same with 1 for water or 2 for lava. */
    public static final int SCHEDULE_FLUID_TICK = 6;
    /** Whether a tick is scheduled. Arguments: the state of the block. */
    public static final int HAS_BLOCK_TICK = 7;
    /** The same with 1 for water or 2 for lava. */
    public static final int HAS_FLUID_TICK = 8;

    /** @param kind one of the constants above */
    public static boolean updateBlock(UUID world, int x, int y, int z, int kind, int argument, int more) {
        try {
            return check("updateBlock", (int) updateBlock.invokeExact(
                world.getMostSignificantBits(), world.getLeastSignificantBits(), x, y, z, kind, argument, more)) != 0;
        } catch (Throwable t) {
            throw broken("updateBlock", t);
        }
    }
}
