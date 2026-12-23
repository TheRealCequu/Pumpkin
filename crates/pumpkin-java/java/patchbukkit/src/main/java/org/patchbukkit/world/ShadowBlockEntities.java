package org.patchbukkit.world;

import com.google.common.collect.MapMaker;
import com.google.protobuf.ByteString;
import com.mojang.logging.LogUtils;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.util.Collections;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;
import net.minecraft.core.BlockPos;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.Tag;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.storage.TagValueInput;
import org.bukkit.Bukkit;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.inventory.Mirrors;
import patchbukkit.world.GetBlockEntityNbtRequest;
import patchbukkit.world.GetBlockEntityNbtResponse;
import patchbukkit.world.SetBlockEntityNbtRequest;
import patchbukkit.world.WorldCalls;

/**
 * The block entities that plugins have. A plugin gets the same object for a place as long as
 * somebody holds it. Each time one asks, the object takes over what the server has changed, and
 * {@code setChanged} sends the server what the plugin has changed. Some changes come without it,
 * like a new amount of a stack in a chest, so {@link #flush} looks at the end of each job.
 */
public final class ShadowBlockEntities {

    private record Place(UUID world, BlockPos pos) {}

    /**
     * @param server the data of the server when the object got it, null if the server had none
     * @param own    the same data as the object saves it. Java leaves out what it does not know.
     */
    private record Base(CompoundTag server, CompoundTag own) {}

    private static final Map<Place, BlockEntity> LIVE = new MapMaker().weakValues().makeMap();
    private static final Map<BlockEntity, Base> BASES = new MapMaker().weakKeys().makeMap();

    /** What the plugins got in the current job of the main thread. */
    private static final Map<Place, BlockEntity> USED = new LinkedHashMap<>();
    private static final Set<ShadowChunk> USED_CHUNKS = Collections.newSetFromMap(new IdentityHashMap<>());
    /** Whoever walks over that many does not keep them to change them later. */
    private static final int MOST_USED = 512;

    private ShadowBlockEntities() {}

    private static BlockEntity use(Place place, BlockEntity blockEntity) {
        if (blockEntity != null && Bukkit.isPrimaryThread()) {
            if (USED.size() >= MOST_USED) flush();
            USED.put(place, blockEntity);
        }
        return blockEntity;
    }

    /** Keeps a chunk until the job is over. */
    static void keep(ShadowChunk chunk) {
        if (Bukkit.isPrimaryThread()) USED_CHUNKS.add(chunk);
    }

    /** Sends the changes of which nobody has told. */
    public static void flush() {
        if (!Bukkit.isPrimaryThread()) return;
        if (!USED_CHUNKS.isEmpty()) {
            ChunkValues.flush();
            USED_CHUNKS.clear();
        }
        Map<Place, BlockEntity> used = new LinkedHashMap<>(USED);
        USED.clear();
        used.forEach((place, blockEntity) -> {
            if (LIVE.get(place) != blockEntity || blockEntity.isRemoved()) return;
            try {
                // The plugin or somebody else may have put another block there.
                if (fetch(place).getExists()) changed(blockEntity.getLevel(), place.pos());
            } catch (RuntimeException e) {
                LogUtils.getLogger().error("The changes of a plugin at {} are lost", place.pos(), e);
            }
        });
    }

    private static Place place(ServerLevel level, BlockPos pos) {
        return new Place(level.getWorld().getUID(), pos.immutable());
    }

    /** @param create whether a block that needs a block entity and has none gets an empty one */
    static BlockEntity get(ServerLevel level, BlockPos pos, boolean create) {
        if (level.isOutsideBuildHeight(pos)) return null;
        Place place = place(level, pos);
        // Otherwise the data of the server would replace the change.
        if (USED.containsKey(place) && Bukkit.isPrimaryThread()) changed(level, pos);
        return use(place, get(level, pos, place, create));
    }

    private static BlockEntity get(ServerLevel level, BlockPos pos, Place place, boolean create) {
        GetBlockEntityNbtResponse answer = fetch(place);
        BlockState state = Block.stateById(answer.getState());
        // The server keeps one for a bed, Java knows none.
        if (!(state.getBlock() instanceof EntityBlock)) return null;
        BlockEntity live = LIVE.get(place);
        if (live != null && (live.isRemoved() || !live.isValidBlockState(state))) {
            drop(place, live);
            live = null;
        }
        if (!answer.getExists()) {
            if (live != null && BASES.containsKey(live) && BASES.get(live).server() != null) {
                drop(place, live);
                live = null;
            }
            if (live != null) return live;
            return create && state.getBlock() instanceof EntityBlock block
                ? register(level, place, block.newBlockEntity(place.pos(), state), null)
                : null;
        }

        CompoundTag data = read(answer.getNbt());
        if (live != null) {
            if (live.getBlockState() != state) live.setBlockState(state);
            Base base = BASES.get(live);
            if (base == null || !data.equals(base.server())) {
                // Loading is no change of a plugin.
                BASES.remove(live);
                load(level, live, data);
                BASES.put(live, new Base(data, save(level, live)));
            }
            return live;
        }
        BlockEntity loaded = BlockEntity.loadStatic(place.pos(), state, data, level.registryAccess());
        if (loaded == null) {
            throw new IllegalStateException("Java can't read the block entity at " + pos + ": " + data);
        }
        return register(level, place, loaded, data);
    }

    private static BlockEntity register(ServerLevel level, Place place, BlockEntity blockEntity, CompoundTag server) {
        if (blockEntity == null) return null;
        blockEntity.setLevel(level);
        blockEntity.clearRemoved();
        LIVE.put(place, blockEntity);
        // What a plugin has put into a block entity of its own goes to the server.
        Mirrors.adopt(blockEntity, place.world());
        BASES.put(blockEntity, new Base(server, save(level, blockEntity)));
        return blockEntity;
    }

    private static void drop(Place place, BlockEntity live) {
        LIVE.remove(place, live);
        BASES.remove(live);
        live.setRemoved();
    }

    private static void load(ServerLevel level, BlockEntity blockEntity, CompoundTag data) {
        try (var problems = new ProblemReporter.ScopedCollector(blockEntity.problemPath(), LogUtils.getLogger())) {
            blockEntity.loadWithComponents(TagValueInput.create(problems, level.registryAccess(), data));
        }
        // Loading has given it a list of its own.
        Mirrors.attach(blockEntity, level.getWorld().getUID());
    }

    private static CompoundTag save(ServerLevel level, BlockEntity blockEntity) {
        CompoundTag data = blockEntity.saveWithFullMetadata(level.registryAccess());
        // They go their own way, slot by slot.
        if (Mirrors.isAttached(blockEntity)) data.remove("Items");
        return data;
    }

    /** A plugin puts a block entity of its own into the world. */
    static void put(ServerLevel level, BlockEntity blockEntity) {
        Place place = place(level, blockEntity.getBlockPos());
        BlockEntity previous = LIVE.get(place);
        if (previous != null && previous != blockEntity) drop(place, previous);
        register(level, place, blockEntity, null);
        store(place, save(level, blockEntity));
        accept(level, place, blockEntity);
    }

    static void remove(ServerLevel level, BlockPos pos) {
        Place place = place(level, pos);
        BlockEntity live = LIVE.get(place);
        if (live != null) drop(place, live);
        WorldCalls.setBlockEntityNbt(request(place).setRemove(true).build());
    }

    /** Sends what a plugin has changed. The server may have changed something else since. */
    public static void changed(Level level, BlockPos pos) {
        if (!(level instanceof ServerLevel server)) return;
        Place place = place(server, pos);
        BlockEntity live = LIVE.get(place);
        Base base = live == null ? null : BASES.get(live);
        if (base == null) return;
        Mirrors.adopt(live, place.world());
        CompoundTag own = save(server, live);
        if (own.equals(base.own())) return;

        GetBlockEntityNbtResponse answer = fetch(place);
        store(place, merge(base.own(), own, answer.getExists() ? read(answer.getNbt()) : new CompoundTag()));
        accept(server, place, live);
    }

    /** From now on the object belongs to the data that the server has made of it. */
    private static void accept(ServerLevel level, Place place, BlockEntity blockEntity) {
        GetBlockEntityNbtResponse answer = fetch(place);
        CompoundTag data = answer.getExists() ? read(answer.getNbt()) : null;
        BASES.put(blockEntity, new Base(data, save(level, blockEntity)));
    }

    /** Applies the difference between two versions of the object to the data of the server. */
    static CompoundTag merge(CompoundTag before, CompoundTag after, CompoundTag server) {
        CompoundTag merged = server.copy();
        Set<String> keys = new HashSet<>(before.keySet());
        keys.addAll(after.keySet());
        for (String key : keys) {
            Tag old = before.get(key);
            Tag now = after.get(key);
            if (now == null ? old == null : now.equals(old)) continue;
            if (key.equals("Items")) {
                merged.put(key, mergeItems(before, after, server));
            } else if (now == null) {
                merged.remove(key);
            } else {
                merged.put(key, now.copy());
            }
        }
        return merged;
    }

    private static ListTag mergeItems(CompoundTag before, CompoundTag after, CompoundTag server) {
        Map<Integer, CompoundTag> old = slots(before);
        Map<Integer, CompoundTag> now = slots(after);
        Map<Integer, CompoundTag> merged = slots(server);
        Set<Integer> all = new HashSet<>(old.keySet());
        all.addAll(now.keySet());
        for (int slot : all) {
            CompoundTag item = now.get(slot);
            if (item == null) {
                merged.remove(slot);
            } else if (!item.equals(old.get(slot))) {
                merged.put(slot, item);
            }
        }
        ListTag items = new ListTag();
        merged.values().forEach(item -> items.add(item.copy()));
        return items;
    }

    private static Map<Integer, CompoundTag> slots(CompoundTag data) {
        Map<Integer, CompoundTag> slots = new TreeMap<>();
        for (Tag item : data.getListOrEmpty("Items")) {
            if (item instanceof CompoundTag stack) slots.put(stack.getByteOr("Slot", (byte) 0) & 255, stack);
        }
        return slots;
    }

    private static GetBlockEntityNbtResponse fetch(Place place) {
        return WorldCalls.getBlockEntityNbt(
            GetBlockEntityNbtRequest.newBuilder()
                .setWorldUuid(BridgeUtils.convertUuid(place.world()))
                .setX(place.pos().getX())
                .setY(place.pos().getY())
                .setZ(place.pos().getZ())
                .build()
        );
    }

    private static SetBlockEntityNbtRequest.Builder request(Place place) {
        return SetBlockEntityNbtRequest.newBuilder()
            .setWorldUuid(BridgeUtils.convertUuid(place.world()))
            .setX(place.pos().getX())
            .setY(place.pos().getY())
            .setZ(place.pos().getZ());
    }

    private static void store(Place place, CompoundTag data) {
        WorldCalls.setBlockEntityNbt(request(place).setNbt(write(data)).build());
    }

    static ByteString write(CompoundTag data) {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try {
            NbtIo.write(data, new DataOutputStream(bytes));
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        return ByteString.copyFrom(bytes.toByteArray());
    }

    static CompoundTag read(ByteString data) {
        try {
            return NbtIo.read(new DataInputStream(new ByteArrayInputStream(data.toByteArray())));
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }
}
