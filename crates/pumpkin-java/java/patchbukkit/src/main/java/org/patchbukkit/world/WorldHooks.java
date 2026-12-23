package org.patchbukkit.world;

import static net.bytebuddy.matcher.ElementMatchers.isAbstract;
import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.namedOneOf;
import static net.bytebuddy.matcher.ElementMatchers.not;
import static net.bytebuddy.matcher.ElementMatchers.takesArgument;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;
import static net.bytebuddy.matcher.ElementMatchers.takesNoArguments;

import io.papermc.paper.world.chunk.ChunkGenerationState;
import java.util.Arrays;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.description.method.MethodDescription;
import net.bytebuddy.implementation.MethodDelegation;
import net.bytebuddy.implementation.bind.annotation.Argument;
import net.bytebuddy.implementation.bind.annotation.This;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.bytebuddy.matcher.ElementMatcher;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.SectionPos;
import net.minecraft.server.level.ChunkHolder;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ChunkResult;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.AbstractFurnaceBlockEntity;
import net.minecraft.world.level.block.entity.BarrelBlockEntity;
import net.minecraft.world.level.block.entity.BaseContainerBlockEntity;
import net.minecraft.world.level.block.entity.BrewingStandBlockEntity;
import net.minecraft.world.level.block.entity.ChestBlockEntity;
import net.minecraft.world.level.block.entity.ChiseledBookShelfBlockEntity;
import net.minecraft.world.level.block.entity.CrafterBlockEntity;
import net.minecraft.world.level.block.entity.DecoratedPotBlockEntity;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.block.entity.HopperBlockEntity;
import net.minecraft.world.level.block.entity.JukeboxBlockEntity;
import net.minecraft.world.level.block.entity.RandomizableContainerBlockEntity;
import net.minecraft.world.level.block.entity.ShelfBlockEntity;
import net.minecraft.world.level.block.entity.ShulkerBoxBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.LightChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.lighting.LayerLightEventListener;
import net.minecraft.world.level.lighting.LevelLightEngine;
import net.minecraft.world.level.redstone.Orientation;
import org.bukkit.Bukkit;
import org.bukkit.Chunk;
import org.bukkit.craftbukkit.CraftChunk;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.persistence.PersistentDataContainer;
import org.patchbukkit.bootstrap.BridgePatcher;
import org.patchbukkit.bridge.NativeFastPathFfi;

/** Leads everything that a plugin does with blocks and chunks to the server. */
public final class WorldHooks {

    private static final String SOURCE = "WorldHooks";
    /** Plugins that load whole areas in advance ask for about fifty chunks at once. */
    private static final int MOST_LOADERS = 32;

    private WorldHooks() {}

    public static void patch() {
        BridgePatcher.register(Level.class, SOURCE, builder -> builder
            .visit(Advice.to(GetBlockState.class).on(named("getBlockState").and(takesArguments(BlockPos.class))))
            .visit(Advice.to(SetBlock.class).on(named("setBlock").and(takesArguments(4))))
            .method(named("blockEntityChanged")
                .or(named("updateNeighbourForOutputSignal"))
                .or(named("neighborShapeChanged")))
            .intercept(MethodDelegation.to(LevelMethods.class))
        );
        BridgePatcher.register(ServerLevel.class, SOURCE, builder -> builder
            .method(named("sendBlockUpdated")
                .or(named("updateNeighborsAt").and(takesArguments(3)))
                .or(named("updateNeighborsAtExceptFromFacing"))
                .or(named("neighborChanged")))
            .intercept(MethodDelegation.to(ServerLevelMethods.class))
            .method(named("moonrise$getAnyChunkIfLoaded").or(named("moonrise$getSpecificChunkIfLoaded")))
            .intercept(MethodDelegation.to(LoadedChunk.class))
        );
        BridgePatcher.register(ServerChunkCache.class, SOURCE, builder -> builder
            .method(named("getChunk").and(takesArguments(4)))
            .intercept(MethodDelegation.to(ChunkCacheMethods.class))
            .method(coordinates(named("isChunkLoaded").or(named("hasChunk"))))
            .intercept(MethodDelegation.to(IsLoaded.class))
            .method(coordinates(named("getChunkNow")
                .or(named("getChunkAtIfLoadedImmediately"))
                .or(named("getChunkAtIfCachedImmediately"))
                .or(named("getChunkAtImmediately"))
                .or(named("getChunkForLighting"))
                .or(named("moonrise$getFullChunkIfLoaded"))))
            .intercept(MethodDelegation.to(LoadedChunkOfCache.class))
            .method(named("getChunkFuture").or(named("getChunkFutureMainThread")))
            .intercept(MethodDelegation.to(ChunkFuture.class))
            .method(named("blockChanged").or(named("getFullChunksCount")).or(named("getLoadedChunksCount")))
            .intercept(MethodDelegation.to(ChunkCacheMethods.class))
        );
        BridgePatcher.register(LevelLightEngine.class, SOURCE, builder -> builder
            .visit(Advice.to(LayerListener.class).on(named("getLayerListener")))
            .visit(Advice.to(RawBrightness.class).on(named("getRawBrightness")))
        );
        BridgePatcher.register(ThreadedLevelLightEngine.class, SOURCE, builder -> builder
            .visit(Advice.to(Nothing.class).on(named("checkBlock").or(named("updateSectionStatus"))))
        );
        for (Class<?> container : List.of(
            BaseContainerBlockEntity.class, RandomizableContainerBlockEntity.class, ChestBlockEntity.class,
            BarrelBlockEntity.class, ShulkerBoxBlockEntity.class, HopperBlockEntity.class, DispenserBlockEntity.class,
            AbstractFurnaceBlockEntity.class, BrewingStandBlockEntity.class, CrafterBlockEntity.class,
            ChiseledBookShelfBlockEntity.class, ShelfBlockEntity.class, JukeboxBlockEntity.class, DecoratedPotBlockEntity.class
        )) {
            BridgePatcher.register(container, SOURCE, builder -> builder
                .visit(Advice.to(Refresh.class).on(not(isAbstract()).and(namedOneOf(
                    "getItems", "getContents", "getItem", "setItem", "removeItem", "removeItemNoUpdate", "clearContent",
                    "isEmpty", "getTheItem", "setTheItem", "splitTheItem"))))
            );
        }
        BridgePatcher.register(ChunkMap.class, SOURCE, builder -> builder
            .method(named("resendBiomesForChunks"))
            .intercept(MethodDelegation.to(ResendBiomes.class))
        );
        BridgePatcher.register(CraftChunk.class, SOURCE, builder -> builder
            .method(named("getPersistentDataContainer").and(takesNoArguments())
                .or(named("getTileEntities").and(takesArguments(boolean.class))))
            .intercept(MethodDelegation.to(CraftChunkMethods.class))
        );
        BridgePatcher.register(CraftWorld.class, SOURCE, builder -> builder
            .method(coordinates(named("isChunkGenerated")
                .or(named("getChunkGenerationState"))
                .or(named("getChunkGenerationStateAsync"))
                .or(named("unloadChunkRequest"))))
            .intercept(MethodDelegation.to(CraftWorldMethods.class))
            .method(named("getLoadedChunks")
                .or(named("getTileEntityCount"))
                .or(named("unloadChunk0"))
                .or(named("loadChunk").and(takesArguments(3)))
                .or(named("getChunkAtAsync").and(takesArgument(4, Consumer.class)))
                .or(named("getChunksAtAsync").and(takesArgument(5, Runnable.class))))
            .intercept(MethodDelegation.to(CraftWorldMethods.class))
        );
    }

    private static ElementMatcher.Junction<MethodDescription> coordinates(ElementMatcher.Junction<MethodDescription> name) {
        return name.and(takesArguments(int.class, int.class));
    }

    private static UUID id(Level level) {
        return level.getWorld().getUID();
    }

    private static boolean loaded(Level level, int x, int z) {
        return NativeFastPathFfi.isChunkLoaded(id(level), x, z);
    }

    private static LevelChunk chunkIfLoaded(ServerLevel level, int x, int z) {
        return loaded(level, x, z) ? ShadowChunks.get(level, x, z) : null;
    }

    /** @return false if the chunk was never generated and must not be generated now */
    private static boolean load(UUID world, int x, int z, boolean generate) {
        return NativeFastPathFfi.loadChunk(
            world.getMostSignificantBits(), world.getLeastSignificantBits(), x, z, generate ? 1 : 0) != 0;
    }

    private static void update(Level level, BlockPos pos, int kind, int argument, int more) {
        NativeFastPathFfi.updateBlock(id(level), pos.getX(), pos.getY(), pos.getZ(), kind, argument, more);
    }

    private static int state(Block block) {
        return Block.getId(block.defaultBlockState());
    }

    /** Both servers number the block states in the same way. */
    public static BlockState blockState(Level level, BlockPos pos) {
        // A tree that a plugin only wants to look at is in a list of the level.
        if (level.captureTreeGeneration || !(level instanceof ServerLevel)) return null;
        if (!level.isInValidBounds(pos)) return Blocks.VOID_AIR.defaultBlockState();
        return Block.stateById(NativeFastPathFfi.getBlockStateId(id(level), pos.getX(), pos.getY(), pos.getZ()));
    }

    /** Sets a block of the server and ends what plugins still have of the old one. */
    static boolean set(Level level, BlockPos pos, BlockState state, int flags) {
        ServerLevel server = (ServerLevel) level;
        ShadowBlockEntities.changed(server, pos);
        boolean other = ShadowBlockEntities.has(server, pos)
            && blockState(level, pos).getBlock() != state.getBlock();
        boolean changed = NativeFastPathFfi.setBlockStateId(
            id(level), pos.getX(), pos.getY(), pos.getZ(), Block.getId(state), flags);
        if (changed && other) ShadowBlockEntities.replaced(server, pos);
        ShadowBlockEntities.pass();
        return changed;
    }

    /** @return 0 if the level has to do it itself, 1 if the block was there already, 2 if it is new */
    public static int setBlock(Level level, BlockPos pos, BlockState state, int flags) {
        if (level.captureTreeGeneration || level.captureBlockStates || !(level instanceof ServerLevel)) return 0;
        if (!level.isInValidBounds(pos)) return 1;
        if (!Bukkit.isPrimaryThread()) throw new IllegalStateException("Asynchronous block set!");
        return set(level, pos, state, flags) ? 2 : 1;
    }

    public static LayerLightEventListener light(Object level, LightLayer layer) {
        return level instanceof ServerLevel server ? new ShadowLight(server, layer) : null;
    }

    public static final class GetBlockState {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static BlockState enter(@Advice.This Level level, @Advice.Argument(0) BlockPos pos) {
            return WorldHooks.blockState(level, pos);
        }

        @Advice.OnMethodExit
        public static void exit(@Advice.Enter BlockState found, @Advice.Return(readOnly = false) BlockState answer) {
            if (found != null) answer = found;
        }
    }

    public static final class SetBlock {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static int enter(
            @Advice.This Level level,
            @Advice.Argument(0) BlockPos pos,
            @Advice.Argument(1) BlockState state,
            @Advice.Argument(2) int flags
        ) {
            return WorldHooks.setBlock(level, pos, state, flags);
        }

        @Advice.OnMethodExit
        public static void exit(@Advice.Enter int done, @Advice.Return(readOnly = false) boolean changed) {
            if (done != 0) changed = done == 2;
        }
    }

    public static final class LayerListener {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static LayerLightEventListener enter(
            @Advice.FieldValue(value = "levelHeightAccessor", typing = Assigner.Typing.DYNAMIC) Object level,
            @Advice.Argument(0) LightLayer layer
        ) {
            return WorldHooks.light(level, layer);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.Enter LayerLightEventListener found,
            @Advice.Return(readOnly = false) LayerLightEventListener answer
        ) {
            if (found != null) answer = found;
        }
    }

    public static final class RawBrightness {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.This LevelLightEngine engine,
            @Advice.Argument(0) BlockPos pos,
            @Advice.Argument(1) int skyDampen,
            @Advice.Return(readOnly = false) int brightness
        ) {
            brightness = Math.max(
                engine.getLayerListener(LightLayer.SKY).getLightValue(pos) - skyDampen,
                engine.getLayerListener(LightLayer.BLOCK).getLightValue(pos)
            );
        }
    }

    /** The server does it when the block changes. */
    public static final class Nothing {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter() {
            return true;
        }
    }

    public static final class LevelMethods {
        public static void blockEntityChanged(@This Level level, @Argument(0) BlockPos pos) {
            ShadowBlockEntities.changed(level, pos);
        }

        public static void updateNeighbourForOutputSignal(
            @This Level level,
            @Argument(0) BlockPos pos,
            @Argument(1) Block block
        ) {
            update(level, pos, NativeFastPathFfi.UPDATE_COMPARATORS, state(block), 0);
        }

        public static void neighborShapeChanged(
            @This Level level,
            @Argument(0) Direction direction,
            @Argument(1) BlockPos pos,
            @Argument(2) BlockPos neighbor,
            @Argument(3) BlockState neighborState,
            @Argument(4) int flags,
            @Argument(5) int limit
        ) {
            update(level, pos, NativeFastPathFfi.UPDATE_SHAPE, direction.ordinal(), flags);
        }
    }

    public static final class ServerLevelMethods {
        public static void sendBlockUpdated(
            @This ServerLevel level,
            @Argument(0) BlockPos pos,
            @Argument(1) BlockState old,
            @Argument(2) BlockState current,
            @Argument(3) int flags
        ) {
            update(level, pos, NativeFastPathFfi.SHOW_BLOCK, 0, 0);
        }

        public static void updateNeighborsAt(
            @This ServerLevel level,
            @Argument(0) BlockPos pos,
            @Argument(1) Block block,
            @Argument(2) Orientation orientation
        ) {
            // As in the method itself: whoever collects blocks does this at the end.
            if (!level.captureBlockStates) update(level, pos, NativeFastPathFfi.UPDATE_NEIGHBORS, state(block), -1);
        }

        public static void updateNeighborsAtExceptFromFacing(
            @This ServerLevel level,
            @Argument(0) BlockPos pos,
            @Argument(1) Block block,
            @Argument(2) Direction skip,
            @Argument(3) Orientation orientation
        ) {
            update(level, pos, NativeFastPathFfi.UPDATE_NEIGHBORS, state(block), skip == null ? -1 : skip.ordinal());
        }

        public static void neighborChanged(
            @This ServerLevel level,
            @Argument(0) BlockPos pos,
            @Argument(1) Block block,
            @Argument(2) Orientation orientation
        ) {
            update(level, pos, NativeFastPathFfi.UPDATE_FROM_NEIGHBOR, state(block), 0);
        }

        public static void neighborChanged(
            @This ServerLevel level,
            @Argument(0) BlockState state,
            @Argument(1) BlockPos pos,
            @Argument(2) Block block,
            @Argument(3) Orientation orientation,
            @Argument(4) boolean movedByPiston
        ) {
            update(level, pos, NativeFastPathFfi.UPDATE_FROM_NEIGHBOR, state(block), 0);
        }
    }

    public static final class LoadedChunk {
        public static ChunkAccess get(@This ServerLevel level, @Argument(0) int x, @Argument(1) int z) {
            return chunkIfLoaded(level, x, z);
        }
    }

    public static final class IsLoaded {
        public static boolean get(@This ServerChunkCache cache, @Argument(0) int x, @Argument(1) int z) {
            return loaded(cache.getLevel(), x, z);
        }
    }

    public static final class LoadedChunkOfCache {
        public static LevelChunk get(@This ServerChunkCache cache, @Argument(0) int x, @Argument(1) int z) {
            return chunkIfLoaded((ServerLevel) cache.getLevel(), x, z);
        }
    }

    public static final class ChunkFuture {
        public static CompletableFuture<ChunkResult<ChunkAccess>> get(
            @This ServerChunkCache cache,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) ChunkStatus status,
            @Argument(3) boolean create
        ) {
            ChunkAccess chunk = cache.getChunk(x, z, status, create);
            return CompletableFuture.completedFuture(chunk == null ? ChunkHolder.UNLOADED_CHUNK : ChunkResult.of(chunk));
        }
    }

    public static final class ChunkCacheMethods {
        public static ChunkAccess getChunk(
            @This ServerChunkCache cache,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) ChunkStatus status,
            @Argument(3) boolean load
        ) {
            ServerLevel level = (ServerLevel) cache.getLevel();
            if (!load) return chunkIfLoaded(level, x, z);
            // Whoever wants an empty one only asks how far the chunk is.
            if (status != ChunkStatus.EMPTY) WorldHooks.load(id(level), x, z, true);
            return ShadowChunks.get(level, x, z);
        }

        public static void blockChanged(@This ServerChunkCache cache, @Argument(0) BlockPos pos) {
            update(cache.getLevel(), pos, NativeFastPathFfi.SHOW_BLOCK, 0, 0);
        }

        /** Both ways to count them. */
        public static int count(@This ServerChunkCache cache) {
            return ShadowChunks.loaded((ServerLevel) cache.getLevel()).size();
        }
    }

    public static final class Refresh {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This Object container) {
            ShadowBlockEntities.refresh(container);
        }
    }

    public static final class ResendBiomes {
        public static void resendBiomesForChunks(@Argument(0) List<ChunkAccess> chunks) {
            for (ChunkAccess chunk : chunks) {
                if (chunk instanceof ShadowChunk shadow && shadow.getLevel() instanceof ServerLevel level) {
                    WorldSettings.resendChunk(level, shadow.getPos().x(), shadow.getPos().z());
                }
            }
        }
    }

    public static final class CraftChunkMethods {
        private static ShadowChunk shadow(CraftChunk chunk) {
            ServerLevel level = ((CraftWorld) chunk.getWorld()).getHandle();
            WorldHooks.load(id(level), chunk.getX(), chunk.getZ(), true);
            return ShadowChunks.get(level, chunk.getX(), chunk.getZ());
        }

        public static PersistentDataContainer getPersistentDataContainer(@This CraftChunk chunk) {
            return ChunkValues.get(shadow(chunk));
        }

        /** Others may add and remove some meanwhile. */
        public static org.bukkit.block.BlockState[] getTileEntities(
            @This CraftChunk chunk,
            @Argument(0) boolean useSnapshot
        ) {
            return shadow(chunk).blockEntities.keySet().stream()
                .map(pos -> chunk.getWorld().getBlockAt(pos.getX(), pos.getY(), pos.getZ()).getState(useSnapshot))
                .filter(org.bukkit.block.TileState.class::isInstance)
                .toArray(org.bukkit.block.BlockState[]::new);
        }
    }

    /** Waiting for a chunk blocks a thread, and those that Java shares are few. */
    private static final Executor LOADERS = loaders();

    private static Executor loaders() {
        ThreadPoolExecutor loaders = new ThreadPoolExecutor(MOST_LOADERS, MOST_LOADERS, 10, TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(), Thread.ofPlatform().daemon().name("Java chunk loader ", 1).factory());
        loaders.allowCoreThreadTimeOut(true);
        return loaders;
    }

    public static final class CraftWorldMethods {
        public static boolean isChunkGenerated(@This CraftWorld world, @Argument(0) int x, @Argument(1) int z) {
            UUID id = world.getUID();
            return NativeFastPathFfi.isChunkGenerated(id.getMostSignificantBits(), id.getLeastSignificantBits(), x, z) != 0;
        }

        public static ChunkGenerationState getChunkGenerationState(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z
        ) {
            return isChunkGenerated(world, x, z) ? ChunkGenerationState.GENERATED : ChunkGenerationState.NOT_GENERATED;
        }

        public static CompletableFuture<ChunkGenerationState> getChunkGenerationStateAsync(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z
        ) {
            return CompletableFuture.supplyAsync(() -> getChunkGenerationState(world, x, z), LOADERS);
        }

        /** The server unloads chunks that nobody needs. A plugin can only wait for it. */
        public static boolean unloadChunkRequest(@This CraftWorld world, @Argument(0) int x, @Argument(1) int z) {
            return true;
        }

        public static boolean unloadChunk0(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) boolean save
        ) {
            return !world.isChunkLoaded(x, z) || WorldSettings.unloadChunk(world.getHandle(), x, z);
        }

        public static Chunk[] getLoadedChunks(@This CraftWorld world) {
            return ShadowChunks.loaded(world.getHandle()).stream()
                .map(chunk -> new CraftChunk(world.getHandle(), chunk.getX(), chunk.getZ()))
                .toArray(Chunk[]::new);
        }

        public static int getTileEntityCount(@This CraftWorld world) {
            return ShadowChunks.loaded(world.getHandle()).stream()
                .mapToInt(chunk -> ShadowChunks.get(world.getHandle(), chunk.getX(), chunk.getZ()).blockEntities.size())
                .sum();
        }

        public static boolean loadChunk(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) boolean generate
        ) {
            return load(world.getUID(), x, z, generate);
        }

        public static void getChunkAtAsync(
            @This CraftWorld world,
            @Argument(0) int x,
            @Argument(1) int z,
            @Argument(2) boolean generate,
            @Argument(3) boolean urgent,
            @Argument(4) Consumer<? super Chunk> done
        ) {
            ServerLevel level = world.getHandle();
            // Some plugins wait on the main thread for a chunk that is there.
            if (level.getServer().isSameThread() && world.isChunkLoaded(x, z)) {
                done.accept(new CraftChunk(level, x, z));
                return;
            }
            UUID id = world.getUID();
            CompletableFuture.supplyAsync(() -> load(id, x, z, generate), LOADERS).whenCompleteAsync((there, failure) -> {
                if (failure != null) level.getServer().server.getLogger().log(
                    java.util.logging.Level.SEVERE, "Chunk " + x + ", " + z + " could not be loaded", failure);
                // Nothing has kept it until now.
                done.accept(failure == null && there && load(id, x, z, generate) ? new CraftChunk(level, x, z) : null);
            }, level.getServer());
        }

        public static void getChunksAtAsync(
            @This CraftWorld world,
            @Argument(0) int minX,
            @Argument(1) int minZ,
            @Argument(2) int maxX,
            @Argument(3) int maxZ,
            @Argument(4) boolean urgent,
            @Argument(5) Runnable done
        ) {
            UUID id = world.getUID();
            CompletableFuture.runAsync(() -> {
                for (int x = minX; x <= maxX; x++) {
                    for (int z = minZ; z <= maxZ; z++) {
                        load(id, x, z, true);
                    }
                }
            }, LOADERS).whenCompleteAsync((nothing, failure) -> {
                if (failure != null) world.getHandle().getServer().server.getLogger().log(
                    java.util.logging.Level.SEVERE, "The chunks could not be loaded", failure);
                done.run();
            }, world.getHandle().getServer());
        }
    }
}
