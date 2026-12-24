package org.patchbukkit.world;

import java.util.UUID;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.lighting.LayerLightEventListener;
import org.patchbukkit.bridge.NativeFastPathFfi;

/** The light of a world, which the server calculates. */
public record ShadowLight(ServerLevel level, LightLayer layer) implements LayerLightEventListener {

    private boolean sky() {
        return layer == LightLayer.SKY;
    }

    @Override
    public int getLightValue(BlockPos pos) {
        if (sky() && !level.dimensionType().hasSkyLight()) return 0;
        UUID world = level.getWorld().getUID();
        // Asking for light does not load a chunk. Minecraft says the same for one that is not there.
        if (pos.getY() > level.getMaxY() || !NativeFastPathFfi.isChunkLoaded(world, pos.getX() >> 4, pos.getZ() >> 4)) {
            return sky() ? 15 : 0;
        }
        int light = NativeFastPathFfi.getLight(world, pos.getX(), Math.max(pos.getY(), level.getMinY()), pos.getZ());
        return sky() ? light >> 4 : light & 15;
    }

    @Override
    public DataLayer getDataLayerData(SectionPos pos) {
        UUID world = level.getWorld().getUID();
        int section = level.getSectionIndexFromSectionY(pos.y());
        if (section < 0 || section >= level.getSectionsCount() || !NativeFastPathFfi.isChunkLoaded(world, pos.x(), pos.z())) {
            return null;
        }
        return new DataLayer(NativeFastPathFfi.readSectionLight(world, pos.x(), section, pos.z(), sky()));
    }

    /** The server sees every new block itself. */
    @Override
    public void checkBlock(BlockPos pos) {}

    @Override
    public boolean hasLightWork() {
        return false;
    }

    @Override
    public int runLightUpdates() {
        return 0;
    }

    @Override
    public void updateSectionStatus(SectionPos pos, boolean sectionEmpty) {}

    @Override
    public void setLightEnabled(ChunkPos pos, boolean enable) {}

    @Override
    public void propagateLightSources(ChunkPos pos) {}
}
