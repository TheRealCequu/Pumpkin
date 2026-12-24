package org.patchbukkit.world;

import java.lang.reflect.Field;
import java.util.AbstractMap;
import java.util.AbstractSet;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.FullChunkStatus;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.ticks.LevelChunkTicks;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.NativeFastPathFfi;
import patchbukkit.world.ChunkRequest;
import patchbukkit.world.GetChunkBlockEntitiesRequest;
import patchbukkit.world.SetChunkDataRequest;
import patchbukkit.world.WorldCalls;

/**
 * A chunk of the server as Java sees it. It holds nothing itself: what a plugin reads comes from
 * the server and what it writes goes there.
 */
final class ShadowChunk extends LevelChunk {

    private static final Field BLOCK_ENTITIES;

    static {
        try {
            BLOCK_ENTITIES = ChunkAccess.class.getDeclaredField("blockEntities");
            BLOCK_ENTITIES.setAccessible(true);
        } catch (NoSuchFieldException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private final ServerLevel level;
    private final UUID world;

    ShadowChunk(ServerLevel level, int x, int z) {
        super(level, new ChunkPos(x, z), UpgradeData.EMPTY, new LevelChunkTicks<>(), new LevelChunkTicks<>(), 0L,
            sections(level, x, z), null, null);
        this.level = level;
        this.world = level.getWorld().getUID();
        for (Heightmap.Types type : Heightmap.Types.values()) {
            heightmaps.put(type, new ShadowHeightmap(this, type));
        }
        try {
            // Bukkit reads the field.
            BLOCK_ENTITIES.set(this, new BlockEntities());
        } catch (IllegalAccessException e) {
            throw new IllegalStateException(e);
        }
        setLightCorrect(true);
    }

    private static LevelChunkSection[] sections(ServerLevel level, int x, int z) {
        PalettedContainerFactory factory = level.palettedContainerFactory();
        LevelChunkSection[] sections = new LevelChunkSection[level.getSectionsCount()];
        for (int i = 0; i < sections.length; i++) {
            sections[i] = ShadowSection.create(factory, level.getWorld().getUID(), x, i, z, level.getMinY() + (i << 4));
        }
        return sections;
    }

    ChunkRequest request() {
        return ChunkRequest.newBuilder()
            .setWorldUuid(BridgeUtils.convertUuid(world)).setX(getPos().x()).setZ(getPos().z()).build();
    }

    @Override
    public long getInhabitedTime() {
        return WorldCalls.getChunkData(request()).getInhabitedTime();
    }

    @Override
    public void setInhabitedTime(long ticks) {
        WorldCalls.setChunkData(SetChunkDataRequest.newBuilder().setChunk(request()).setInhabitedTime(ticks).build());
    }

    UUID world() {
        return world;
    }

    /** The place in the world. Callers pass a place in the world or in the chunk. */
    int x(int x) {
        return getPos().getMinBlockX() + (x & 15);
    }

    int z(int z) {
        return getPos().getMinBlockZ() + (z & 15);
    }

    @Override
    public BlockState getBlockStateFinal(int x, int y, int z) {
        // Outside of the world it is air as in every chunk, only the level says void air.
        return Block.stateById(NativeFastPathFfi.getBlockStateId(world, x(x), y, z(z)));
    }

    @Override
    public FluidState getFluidState(int x, int y, int z) {
        return getBlockStateFinal(x, y, z).getFluidState();
    }

    /** Clients and the neighbours are up to the caller, as with every chunk. */
    @Override
    public BlockState setBlockState(BlockPos pos, BlockState state, int flags) {
        BlockState previous = getBlockStateFinal(pos.getX(), pos.getY(), pos.getZ());
        boolean changed = NativeFastPathFfi.setBlockStateId(world, x(pos.getX()), pos.getY(), z(pos.getZ()),
            Block.getId(state), flags & ~Block.UPDATE_CLIENTS | Block.UPDATE_KNOWN_SHAPE);
        return changed ? previous : null;
    }

    @Override
    public BlockEntity getBlockEntity(BlockPos pos, EntityCreationType creationType) {
        BlockEntity captured = level.capturedBlockEntities.get(pos);
        return captured != null ? captured : ShadowBlockEntities.get(level, pos, creationType == EntityCreationType.IMMEDIATE);
    }

    @Override
    public void addAndRegisterBlockEntity(BlockEntity blockEntity) {
        setBlockEntity(blockEntity);
    }

    @Override
    public void setBlockEntity(BlockEntity blockEntity) {
        // The constructor of the class above does not call it for a chunk without block entities.
        ShadowBlockEntities.put(level, blockEntity);
    }

    @Override
    public void removeBlockEntity(BlockPos pos) {
        ShadowBlockEntities.remove(level, pos);
    }

    @Override
    public FullChunkStatus getFullStatus() {
        return FullChunkStatus.ENTITY_TICKING;
    }

    @Override
    public ChunkStatus getPersistedStatus() {
        return NativeFastPathFfi.isChunkGenerated(
            world.getMostSignificantBits(), world.getLeastSignificantBits(), getPos().x(), getPos().z()) != 0
            ? ChunkStatus.FULL : ChunkStatus.EMPTY;
    }

    @Override
    public boolean isEmpty() {
        return false;
    }

    /** The block entities by their place. */
    private final class BlockEntities extends AbstractMap<BlockPos, BlockEntity> {

        private List<BlockPos> positions() {
            return WorldCalls.getChunkBlockEntities(
                GetChunkBlockEntitiesRequest.newBuilder()
                    .setWorldUuid(BridgeUtils.convertUuid(world))
                    .setX(getPos().x())
                    .setZ(getPos().z())
                    .build()
            ).getPositionsList().stream().map(at -> new BlockPos(at.getX(), at.getY(), at.getZ())).toList();
        }

        @Override
        public BlockEntity get(Object key) {
            return key instanceof BlockPos pos ? ShadowBlockEntities.get(level, pos, false) : null;
        }

        @Override
        public boolean containsKey(Object key) {
            return get(key) != null;
        }

        @Override
        public BlockEntity put(BlockPos pos, BlockEntity blockEntity) {
            BlockEntity previous = get(pos);
            ShadowBlockEntities.put(level, blockEntity);
            return previous;
        }

        @Override
        public BlockEntity remove(Object key) {
            BlockEntity previous = get(key);
            if (previous != null) ShadowBlockEntities.remove(level, previous.getBlockPos());
            return previous;
        }

        @Override
        public int size() {
            return positions().size();
        }

        @Override
        public Set<Entry<BlockPos, BlockEntity>> entrySet() {
            List<BlockPos> positions = positions();
            return new AbstractSet<>() {
                @Override
                public Iterator<Entry<BlockPos, BlockEntity>> iterator() {
                    return positions.stream().map(BlockEntities.this::entry).iterator();
                }

                @Override
                public int size() {
                    return positions.size();
                }
            };
        }

        /** Most callers only want the places, so the block entity waits until somebody asks for it. */
        private Entry<BlockPos, BlockEntity> entry(BlockPos pos) {
            return new Entry<>() {
                @Override
                public BlockPos getKey() {
                    return pos;
                }

                @Override
                public BlockEntity getValue() {
                    return BlockEntities.this.get(pos);
                }

                @Override
                public BlockEntity setValue(BlockEntity blockEntity) {
                    return put(pos, blockEntity);
                }
            };
        }
    }
}
