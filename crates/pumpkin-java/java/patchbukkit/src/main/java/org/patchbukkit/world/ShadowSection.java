package org.patchbukkit.world;

import java.util.UUID;
import net.minecraft.core.Holder;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainer;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.material.FluidState;
import org.patchbukkit.bridge.NativeFastPathFfi;

/** 16x16x16 blocks of a chunk, which the server has. */
final class ShadowSection extends LevelChunkSection {

    /** A section only stores blocks. Everything else that belongs to a new block is up to the caller. */
    private static final int ONLY_STORE =
        Block.UPDATE_KNOWN_SHAPE | Block.UPDATE_SKIP_ON_PLACE | Block.UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS;

    private final Blocks blocks;
    /** The state of the blocks that the numbers of the class above belong to. */
    private int counted;

    private ShadowSection(Blocks blocks, Biomes biomes) {
        super(blocks, biomes);
        this.blocks = blocks;
    }

    static ShadowSection create(PalettedContainerFactory factory, UUID world, int chunkX, int index, int chunkZ, int minY) {
        return new ShadowSection(
            new Blocks(factory, world, chunkX, index, chunkZ, minY),
            new Biomes(factory, world, chunkX, index, chunkZ, minY)
        );
    }

    private static final class Blocks extends ShadowContainer<BlockState> {
        private final UUID world;
        private final int chunkX;
        private final int index;
        private final int chunkZ;
        private final int minY;

        Blocks(PalettedContainerFactory factory, UUID world, int chunkX, int index, int chunkZ, int minY) {
            super(factory.defaultBlockState(), factory.blockStatesStrategy(), Block::stateById);
            this.world = world;
            this.chunkX = chunkX;
            this.index = index;
            this.chunkZ = chunkZ;
            this.minY = minY;
        }

        @Override
        char[] readAll() {
            return NativeFastPathFfi.readSectionBlocks(world, chunkX, index, chunkZ);
        }

        @Override
        BlockState read(int x, int y, int z) {
            return Block.stateById(NativeFastPathFfi.getBlockStateId(world, chunkX << 4 | x, minY + y, chunkZ << 4 | z));
        }

        @Override
        void write(int x, int y, int z, BlockState value) {
            NativeFastPathFfi.setBlockStateId(world, chunkX << 4 | x, minY + y, chunkZ << 4 | z, Block.getId(value), ONLY_STORE);
        }
    }

    private static final class Biomes extends ShadowContainer<Holder<Biome>> {
        private final UUID world;
        private final int chunkX;
        private final int index;
        private final int chunkZ;
        private final int minY;

        Biomes(PalettedContainerFactory factory, UUID world, int chunkX, int index, int chunkZ, int minY) {
            super(factory.defaultBiome(), factory.biomeStrategy(), ShadowBiomes::get);
            this.world = world;
            this.chunkX = chunkX;
            this.index = index;
            this.chunkZ = chunkZ;
            this.minY = minY;
        }

        @Override
        char[] readAll() {
            return NativeFastPathFfi.readSectionBiomes(world, chunkX, index, chunkZ);
        }

        @Override
        Holder<Biome> read(int x, int y, int z) {
            return ShadowBiomes.get(NativeFastPathFfi.getBiomeId(world, chunkX << 4 | x, minY + y, chunkZ << 4 | z));
        }

        @Override
        void write(int x, int y, int z, Holder<Biome> value) {
            NativeFastPathFfi.setBiomeId(world, chunkX << 4 | x, minY + y, chunkZ << 4 | z, ShadowBiomes.number(value));
        }
    }

    /** The class above counts the blocks to answer the questions below. */
    private synchronized void count() {
        int version = blocks.refresh();
        if (version == counted) return;
        super.recalcBlockCounts();
        counted = version;
    }

    /** The constructor of the class above calls it before there is a world. An empty section is right then. */
    @Override
    public void recalcBlockCounts() {
        if (blocks != null) count();
    }

    @Override
    public BlockState setBlockState(int x, int y, int z, BlockState state, boolean checkThreading) {
        return blocks.getAndSet(x, y, z, state);
    }

    @Override
    public FluidState getFluidState(int x, int y, int z) {
        return blocks.get(x, y, z).getFluidState();
    }

    @Override
    public void fillBiome(BiomeResolver resolver, int minX, int minY, int minZ) {
        PalettedContainer<Holder<Biome>> biomes = (PalettedContainer<Holder<Biome>>) getBiomes();
        PalettedContainer<Holder<Biome>> filled = resolver.fillSection(biomes.copy(), minX, minY, minZ);
        for (int index = 0; index < 16 * 16 * 16; index++) {
            biomes.set(index, filled.get(index));
        }
    }

    @Override
    public boolean hasOnlyAir() {
        count();
        return super.hasOnlyAir();
    }

    @Override
    public boolean hasFluid() {
        count();
        return super.hasFluid();
    }

    @Override
    public boolean isRandomlyTickingBlocks() {
        count();
        return super.isRandomlyTickingBlocks();
    }

    @Override
    public boolean isRandomlyTickingFluids() {
        count();
        return super.isRandomlyTickingFluids();
    }

    /** A section of its own that no longer follows the server. */
    @Override
    public LevelChunkSection copy() {
        count();
        return super.copy();
    }
}
