package org.patchbukkit.world;

import net.minecraft.util.Mth;
import net.minecraft.util.SimpleBitStorage;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.levelgen.Heightmap;
import org.patchbukkit.bridge.NativeFastPathFfi;

/** The heights of a chunk, which the server keeps. */
final class ShadowHeightmap extends Heightmap {

    private final ShadowChunk chunk;
    private final Types type;

    ShadowHeightmap(ShadowChunk chunk, Types type) {
        super(chunk, type);
        this.chunk = chunk;
        this.type = type;
    }

    private int height(int x, int z) {
        return NativeFastPathFfi.getHeight(chunk.world(), type.ordinal(), chunk.x(x), chunk.z(z));
    }

    @Override
    public int getFirstAvailable(int x, int z) {
        return chunk.getMinY() + height(x, z);
    }

    @Override
    public int getHighestTaken(int x, int z) {
        return getFirstAvailable(x, z) - 1;
    }

    /** The server does it when the block changes. */
    @Override
    public boolean update(int x, int y, int z, BlockState state) {
        return false;
    }

    @Override
    public void setRawData(ChunkAccess chunk, Types type, long[] data) {}

    @Override
    public long[] getRawData() {
        SimpleBitStorage heights = new SimpleBitStorage(Mth.ceillog2(chunk.getHeight() + 1), 16 * 16);
        for (int column = 0; column < 16 * 16; column++) {
            heights.set(column, height(column & 15, column >> 4));
        }
        return heights.getRaw();
    }
}
