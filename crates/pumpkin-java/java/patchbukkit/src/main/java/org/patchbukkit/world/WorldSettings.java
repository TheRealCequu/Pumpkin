package org.patchbukkit.world;

import java.io.File;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Collections;
import java.util.WeakHashMap;
import net.minecraft.core.RegistryAccess;
import org.bukkit.craftbukkit.CraftServer;
import patchbukkit.common.EmptyRequest;
import static net.bytebuddy.matcher.ElementMatchers.isMethod;
import static net.bytebuddy.matcher.ElementMatchers.isPublic;
import static net.bytebuddy.matcher.ElementMatchers.isStatic;
import static net.bytebuddy.matcher.ElementMatchers.nameStartsWith;
import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.not;
import static net.bytebuddy.matcher.ElementMatchers.takesArgument;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;

import com.google.protobuf.ByteString;
import com.mojang.logging.LogUtils;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import io.papermc.paper.world.saveddata.PaperWorldPDC;
import it.unimi.dsi.fastutil.longs.LongOpenHashSet;
import it.unimi.dsi.fastutil.longs.LongSet;
import it.unimi.dsi.fastutil.longs.LongSets;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;
import java.util.stream.Stream;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.MethodDelegation;
import net.bytebuddy.implementation.bind.annotation.Argument;
import net.bytebuddy.implementation.bind.annotation.This;
import net.minecraft.core.Holder;
import net.minecraft.core.particles.ParticleOptions;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.Tag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.players.PlayerList;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.Difficulty;
import net.minecraft.world.clock.ClockState;
import net.minecraft.world.clock.ServerClockManager;
import net.minecraft.world.clock.WorldClock;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LightningBolt;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.ExplosionDamageCalculator;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.border.BorderChangeListener;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.gamerules.GameRule;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.saveddata.WeatherData;
import net.minecraft.world.level.storage.LevelResource;
import net.minecraft.world.level.storage.SavedDataStorage;
import net.minecraft.world.phys.Vec3;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.block.Biome;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.CraftWorldBorder;
import org.bukkit.craftbukkit.util.CraftBiomeSearchResult;
import org.bukkit.craftbukkit.util.CraftDifficulty;
import org.bukkit.craftbukkit.util.CraftStructureSearchResult;
import org.bukkit.entity.SpawnCategory;
import org.bukkit.event.weather.LightningStrikeEvent;
import org.bukkit.event.weather.ThunderChangeEvent;
import org.bukkit.event.weather.WeatherChangeEvent;
import org.bukkit.generator.structure.Structure;
import org.bukkit.util.BiomeSearchResult;
import org.bukkit.util.StructureSearchResult;
import org.patchbukkit.bootstrap.BridgePatcher;
import org.patchbukkit.bootstrap.ServerBridge;
import org.patchbukkit.bridge.BridgeUtils;
import org.slf4j.Logger;
import patchbukkit.world.BroadcastPacketRequest;
import patchbukkit.world.ChunkCoordProto;
import patchbukkit.world.ChunkRequest;
import patchbukkit.world.CreateWorldExplosionRequest;
import patchbukkit.world.GetForceLoadedChunksRequest;
import patchbukkit.world.GetWorldBorderRequest;
import patchbukkit.world.GetWorldGamerulesRequest;
import patchbukkit.world.GetWorldInfoRequest;
import patchbukkit.world.GetWorldInfoResponse;
import patchbukkit.world.HoldChunkRequest;
import patchbukkit.world.LocateRequest;
import patchbukkit.world.LocateResponse;
import patchbukkit.world.SaveWorldRequest;
import patchbukkit.world.SetChunkForceLoadedRequest;
import patchbukkit.world.SetWorldBorderRequest;
import patchbukkit.world.SetWorldDifficultyRequest;
import patchbukkit.world.SetWorldLimitsRequest;
import patchbukkit.world.SetWorldGameruleRequest;
import patchbukkit.world.SetWorldSpawnRequest;
import patchbukkit.world.SetWorldTimeRequest;
import patchbukkit.world.SetWorldWeatherRequest;
import patchbukkit.world.StrikeLightningRequest;
import patchbukkit.world.WorldBorderData;
import patchbukkit.world.WorldCalls;

/**
 * Time, weather, game rules, border, difficulty and spawn of a world, and what happens in it as a whole:
 * explosions, lightning, sounds and particles. The server has them; what Java keeps is brought up to
 * date when somebody asks for it.
 */
public final class WorldSettings {

    private static final Logger LOGGER = LogUtils.getLogger();
    private static final String SOURCE = "WorldSettings";
    /** The levels that the server knows. Before that, Java builds them from its own values. */
    private static final Set<ServerLevel> LIVE = ConcurrentHashMap.newKeySet();
    private static final Map<GameRules, Map<String, String>> KNOWN_RULES = new ConcurrentHashMap<>();
    private static final Map<WorldBorder, WorldBorderData> KNOWN_BORDERS = new ConcurrentHashMap<>();
    /** What plugins had stored on a world when it was written last. */
    private static final Map<ServerLevel, Map<String, Tag>> SAVED_VALUES = new ConcurrentHashMap<>();
    /** A plugin may still ask for the folder of a world that is unloaded. */
    private static final Map<ServerLevel, Place> PLACES = Collections.synchronizedMap(new WeakHashMap<>());
    private static volatile Path mainFolder;

    /**
     * @param dimension what belongs to this world alone
     * @param level where its level.dat is, which other dimensions can share
     */
    private record Place(Path dimension, Path level) {
        static Place of(GetWorldInfoResponse info) {
            return new Place(Path.of(info.getFolder()), Path.of(info.getLevelFolder()));
        }

        boolean isShared() {
            Path dimensions = level.resolve("dimensions/minecraft");
            return Stream.of(
                level.resolve("region"), level.resolve("DIM-1"), level.resolve("DIM1"),
                dimensions.resolve("overworld"), dimensions.resolve("the_nether"), dimensions.resolve("the_end")
            ).anyMatch(other -> Files.exists(other) && !other.startsWith(dimension));
        }
    }
    private static final int SAVE_EVERY = 6000;
    private static int ticks;
    private static final Set<String> NOT_CONNECTED = ConcurrentHashMap.newKeySet();

    private WorldSettings() {}

    public static void patch() {
        BridgePatcher.register(WeatherData.class, SOURCE, builder -> builder
            .visit(Advice.to(IsRaining.class).on(named("isRaining")))
            .visit(Advice.to(IsThundering.class).on(named("isThundering")))
            .visit(Advice.to(RainTime.class).on(named("getRainTime")))
            .visit(Advice.to(ThunderTime.class).on(named("getThunderTime")))
            .visit(Advice.to(ClearWeatherTime.class).on(named("getClearWeatherTime")))
            .visit(Advice.to(SetRaining.class).on(named("setRaining").and(takesArguments(2))))
            .visit(Advice.to(SetThundering.class).on(named("setThundering").and(takesArguments(2))))
            .visit(Advice.to(SetRainTime.class).on(named("setRainTime")))
            .visit(Advice.to(SetThunderTime.class).on(named("setThunderTime")))
            .visit(Advice.to(SetClearWeatherTime.class).on(named("setClearWeatherTime")))
        );
        BridgePatcher.register(ServerClockManager.class, SOURCE, builder -> builder
            .visit(Advice.to(ClockChanged.class).on(named("broadcastUpdates")))
        );
        BridgePatcher.register(MinecraftServer.class, SOURCE, builder -> builder
            .visit(Advice.to(GameRuleChanged.class).on(named("onGameRuleChanged")))
            .visit(Advice.to(DifficultyChanged.class).on(named("setDifficulty")))
            .visit(Advice.to(NewLevel.class).on(named("initWorld")))
        );
        BridgePatcher.register(PlayerList.class, SOURCE, builder -> builder
            .method(named("broadcast").and(takesArguments(7)))
            .intercept(MethodDelegation.to(Broadcast.class))
        );
        BridgePatcher.register(ServerLevel.class, SOURCE, builder -> builder
            .visit(Advice.to(Clock.class).on(named("clockManager").and(isPublic())
                .and(net.bytebuddy.matcher.ElementMatchers.returns(ServerClockManager.class))))
            .visit(Advice.to(SeaLevel.class).on(named("getSeaLevel")))
            .visit(Advice.to(Rules.class).on(named("getGameRules")))
            .visit(Advice.to(Border.class).on(named("getWorldBorder")))
            .visit(Advice.to(Particles.class).on(named("sendParticlesSource").and(takesArguments(16))
                .and(takesArgument(0, List.class))))
            .method(named("getForceLoadedChunks")
                .or(named("setChunkForced"))
                .or(named("strikeLightning").and(takesArguments(2)))
                .or(named("explode0").and(takesArguments(14))))
            .intercept(MethodDelegation.to(LevelMethods.class))
        );
        BridgePatcher.register(CraftWorld.class, SOURCE, builder -> builder
            .visit(Advice.to(GameTime.class).on(named("getGameTime")))
            .visit(Advice.to(GetDifficulty.class).on(named("getDifficulty")))
            .visit(Advice.to(WorldPath.class).on(named("getWorldPath")))
            .visit(Advice.to(NotConnected.class).on(named("vanillaBiomeProvider")
                .or(named("getStructures").and(takesArguments(2)))
                .or(named("getStructures").and(takesArguments(3)).and(isPublic()))))
            .method(named("locateNearestStructure").and(takesArgument(1, List.class)))
            .intercept(MethodDelegation.to(LocateStructure.class))
            .method(named("locateNearestBiome").and(takesArguments(5)))
            .intercept(MethodDelegation.to(LocateBiome.class))
            .visit(Advice.to(IsAutoSave.class).on(named("isAutoSave")))
            .visit(Advice.to(SetAutoSave.class).on(named("setAutoSave")))
            .visit(Advice.to(SetSpawnLimit.class).on(named("setSpawnLimit").and(takesArgument(0, SpawnCategory.class))))
            .visit(Advice.to(GetSeed.class).on(named("getSeed")))
            .visit(Advice.to(GetSpawn.class).on(named("getSpawnLocation")))
            .visit(Advice.to(SetSpawn.class).on(named("setSpawnLocation").and(takesArguments(5))))
            .visit(Advice.to(NotConnected.class).on(named("setAllowMonsterSpawning")
                .or(named("setSpawnFlags"))
                .or(named("setHardcore"))
                .or(named("setTicksPerSpawns"))
                .or(named("setSendViewDistance"))
                .or(nameStartsWith("setVoidDamage"))))
            .method(named("save").and(takesArguments(boolean.class)))
            .intercept(MethodDelegation.to(Save.class))
        );
        BridgePatcher.register(CraftServer.class, SOURCE, builder -> builder
            .visit(Advice.to(LevelDirectory.class).on(named("getLevelDirectory")))
            .visit(Advice.to(WorldContainer.class).on(named("getWorldContainer")))
        );
        BridgePatcher.register(CraftWorldBorder.class, SOURCE, builder -> builder
            .visit(Advice.to(BorderUsed.class).on(isMethod().and(isPublic()).and(not(isStatic()))
                .and(not(named("getWorld"))).and(not(named("isVirtual")))
                .and(not(named("getMaxSize"))).and(not(named("getMaxCenterCoordinate")))))
        );
    }

    /** From here on the server is asked for everything of this level. */
    static void attach(ServerLevel level) {
        level.getWorldBorder().addListener(new BorderPusher(level));
        SAVED_VALUES.put(level, level.persistentDataContainer.getTagsCloned());
        LIVE.add(level);
        PLACES.put(level, Place.of(info(level)));
        syncBorder(level, level.getWorldBorder());
    }

    /** The end of {@link #attach}, when the server has unloaded the world. */
    public static void detach(ServerLevel level) {
        if (!LIVE.contains(level)) return;
        saveValues(level);
        // Java saves them there too when it unloads a level. A new world would get them.
        try {
            Files.deleteIfExists(cachedValues(level.getServer(), level.dimension()));
        } catch (IOException e) {
            LOGGER.warn("Can't delete the old data of plugins for {}", level.getWorld().getName(), e);
        }
        forget(level);
    }

    private static void forget(ServerLevel level) {
        LIVE.remove(level);
        SAVED_VALUES.remove(level);
        KNOWN_RULES.remove(level.getGameRules());
        KNOWN_BORDERS.remove(level.getWorldBorder());
    }

    /** What stays the same for plugins during a tick of Java. */
    public static void tick() {
        if (++ticks % SAVE_EVERY == 0) LIVE.forEach(WorldSettings::saveValues);
        for (ServerLevel level : LIVE) {
            GetWorldInfoResponse info;
            try {
                info = info(level);
            } catch (RuntimeException e) {
                if (isInServer(level)) throw e;
                // The server has unloaded it by itself.
                if (Files.exists(PLACES.get(level).dimension())) saveValues(level);
                forget(level);
                ServerBridge.remove(level.getWorld());
                continue;
            }
            level.serverLevelData.setGameTime(info.getGameTime());
            level.serverLevelData.setDifficulty(difficulty(info));
            level.environmentAttributes().invalidateTickCache();
            level.updateSkyBrightness();
        }
    }

    /** The files next to those of the server that hold what plugins have stored on a world. */
    private static SavedDataStorage values(Path folder, RegistryAccess registries) {
        return new SavedDataStorage(
            folder.resolve(LevelResource.DATA.id()), DataFixers.getDataFixer(), registries);
    }

    private static Path valuesFile() {
        return PaperWorldPDC.TYPE.id().withSuffix(".dat").resolveAgainst(Path.of(LevelResource.DATA.id()));
    }

    private static Path cachedValues(MinecraftServer server, ResourceKey<Level> key) {
        return server.storageSource.getDimensionPath(key).resolve(valuesFile());
    }

    /** What plugins have stored on a world, or {@code null}. */
    public static PaperWorldPDC loadValues(MinecraftServer server, ResourceKey<Level> key, GetWorldInfoResponse info) {
        Path folder = Path.of(info.getFolder());
        Path target = folder.resolve(valuesFile());
        // Where it was at first.
        Path old = cachedValues(server, key);
        if (Files.exists(old) && !Files.exists(target)) {
            try {
                Files.createDirectories(target.getParent());
                Files.move(old, target);
            } catch (IOException e) {
                throw new UncheckedIOException("Can't move " + old + " to " + target, e);
            }
        }
        try (SavedDataStorage storage = values(folder, server.registryAccess())) {
            return storage.get(PaperWorldPDC.TYPE);
        }
    }

    /** Where a world is. One that is alone with its level.dat is all of that folder. */
    public static Path folder(ServerLevel level) {
        Place place = PLACES.computeIfAbsent(level, key -> Place.of(info(key)));
        return place.level().equals(mainFolder()) || place.isShared() ? place.dimension() : place.level();
    }

    public static Path mainFolder() {
        if (mainFolder == null) {
            patchbukkit.common.UUID first = WorldCalls.getWorlds(EmptyRequest.getDefaultInstance()).getWorldUuids(0);
            mainFolder = Path.of(WorldCalls.getWorldInfo(
                GetWorldInfoRequest.newBuilder().setWorldUuid(first).build()).getLevelFolder());
        }
        return mainFolder;
    }

    public static final class WorldPath {
        @Advice.OnMethodExit(onThrowable = Throwable.class)
        public static void exit(@Advice.FieldValue("world") ServerLevel level, @Advice.Return(readOnly = false) Path value) {
            value = folder(level);
        }
    }

    public static final class LevelDirectory {
        @Advice.OnMethodExit
        public static void exit(@Advice.Return(readOnly = false) Path value) {
            value = mainFolder();
        }
    }

    public static final class WorldContainer {
        @Advice.OnMethodExit
        public static void exit(@Advice.Return(readOnly = false) File value) {
            Path parent = mainFolder().getParent();
            value = parent == null ? new File(".") : parent.toFile();
        }
    }

    /** Writes what plugins have stored on a world. The server knows nothing about it. */
    private static void saveValues(ServerLevel level) {
        try {
            writeValues(level);
        } catch (RuntimeException e) {
            // The other worlds still have to be saved.
            LOGGER.error("Can't save what plugins stored on {}", level.getWorld().getName(), e);
        }
    }

    private static void writeValues(ServerLevel level) {
        Map<String, Tag> values = level.persistentDataContainer.getTagsCloned();
        if (values.equals(SAVED_VALUES.getOrDefault(level, Map.of()))) return;
        PaperWorldPDC data = PaperWorldPDC.TYPE.constructor().get();
        data.persistentData().putAll(values);
        // Not with the storage of the level: it would write files that belong to the server.
        try (SavedDataStorage storage = values(PLACES.get(level).dimension(), level.registryAccess())) {
            storage.set(PaperWorldPDC.TYPE, data);
        }
        SAVED_VALUES.put(level, values);
    }

    /** When the plugins are gone. */
    public static void saveValues() {
        LIVE.forEach(WorldSettings::saveValues);
    }

    private static boolean isInServer(ServerLevel level) {
        return WorldCalls.getWorlds(EmptyRequest.getDefaultInstance()).getWorldUuidsList().contains(id(level));
    }

    public static boolean isLive(ServerLevel level) {
        return level != null && LIVE.contains(level);
    }

    private static patchbukkit.common.UUID id(ServerLevel level) {
        return BridgeUtils.convertUuid(level.getWorld().getUID());
    }

    private static ChunkRequest chunk(ServerLevel level, int x, int z) {
        return ChunkRequest.newBuilder().setWorldUuid(id(level)).setX(x).setZ(z).build();
    }

    public static boolean resendChunk(ServerLevel level, int x, int z) {
        return WorldCalls.resendChunk(chunk(level, x, z)).getDone();
    }

    static boolean unloadChunk(ServerLevel level, int x, int z) {
        return WorldCalls.unloadChunk(chunk(level, x, z)).getDone();
    }

    public static GetWorldInfoResponse info(ServerLevel level) {
        return WorldCalls.getWorldInfo(GetWorldInfoRequest.newBuilder().setWorldUuid(id(level)).build());
    }

    private static Difficulty difficulty(GetWorldInfoResponse info) {
        return Difficulty.valueOf(info.getDifficulty().toUpperCase(java.util.Locale.ROOT));
    }

    // Weather

    public static SetWorldWeatherRequest.Builder weather(ServerLevel level) {
        return SetWorldWeatherRequest.newBuilder().setWorldUuid(id(level));
    }

    public static void push(SetWorldWeatherRequest.Builder weather) {
        if (!Bukkit.isPrimaryThread()) throw new IllegalStateException("The weather may only be changed synchronously.");
        WorldCalls.setWorldWeather(weather.build());
    }

    public static final class IsRaining {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Return(readOnly = false) boolean value) {
            if (isLive(level)) value = info(level).getIsStorm();
        }
    }

    public static final class IsThundering {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Return(readOnly = false) boolean value) {
            if (isLive(level)) value = info(level).getIsThundering();
        }
    }

    public static final class RainTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Return(readOnly = false) int value) {
            if (isLive(level)) value = info(level).getWeatherDuration();
        }
    }

    public static final class ThunderTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Return(readOnly = false) int value) {
            if (isLive(level)) value = info(level).getThunderDuration();
        }
    }

    public static final class ClearWeatherTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Return(readOnly = false) int value) {
            if (isLive(level)) value = info(level).getClearWeatherDuration();
        }
    }

    /** The server fires the event. */
    public static final class SetRaining {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.FieldValue("level") ServerLevel level,
            @Advice.Argument(0) boolean raining,
            @Advice.Argument(1) WeatherChangeEvent.Cause cause
        ) {
            if (!isLive(level)) return false;
            push(weather(level).setStorm(raining).setCause(cause.name()));
            return true;
        }
    }

    public static final class SetThundering {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.FieldValue("level") ServerLevel level,
            @Advice.Argument(0) boolean thundering,
            @Advice.Argument(1) ThunderChangeEvent.Cause cause
        ) {
            if (!isLive(level)) return false;
            push(weather(level).setThundering(thundering).setCause(cause.name()));
            return true;
        }
    }

    public static final class SetRainTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Argument(0) int ticks) {
            if (isLive(level)) push(weather(level).setWeatherDuration(ticks));
        }
    }

    public static final class SetThunderTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Argument(0) int ticks) {
            if (isLive(level)) push(weather(level).setThunderDuration(ticks));
        }
    }

    public static final class SetClearWeatherTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.FieldValue("level") ServerLevel level, @Advice.Argument(0) int ticks) {
            if (isLive(level)) push(weather(level).setClearWeatherDuration(ticks));
        }
    }

    // Time

    public static final class Clock {
        @Advice.OnMethodExit
        public static void exit(@Advice.This ServerLevel level, @Advice.Return ServerClockManager clocks) {
            if (isLive(level)) syncClock(level, clocks);
        }
    }

    /** A world has one clock on the server, the one of its dimension. */
    public static void syncClock(ServerLevel level, ServerClockManager clocks) {
        level.dimensionType().defaultClock().ifPresent(clock -> {
            GetWorldInfoResponse info = info(level);
            clocks.getInstance(clock).loadFrom(
                new ClockState(info.getClockTicks(), info.getClockPartialTick(), info.getClockRate(), info.getClockPaused()));
        });
    }

    /** In place of the packets that tell the players: the server sends them. */
    public static final class ClockChanged {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.FieldValue("level") ServerLevel level,
            @Advice.Argument(0) Holder<WorldClock> clock,
            @Advice.Argument(1) ServerClockManager.ServerClockInstance instance
        ) {
            if (!isLive(level)) return false;
            pushClock(level, clock, instance);
            return true;
        }
    }

    public static void pushClock(ServerLevel level, Holder<WorldClock> clock, ServerClockManager.ServerClockInstance instance) {
        if (level.dimensionType().defaultClock().filter(clock::equals).isEmpty()) return;
        WorldCalls.setWorldTime(SetWorldTimeRequest.newBuilder()
            .setWorldUuid(id(level))
            .setClockTicks(instance.totalTicks())
            .setClockRate(instance.rate())
            .setClockPaused(instance.isPaused())
            .build());
    }

    public static final class GameTime {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Return(readOnly = false) long time) {
            if (isLive(world.getHandle())) time = info(world.getHandle()).getGameTime();
        }
    }

    // Game rules and difficulty

    public static final class Rules {
        @Advice.OnMethodExit
        public static void exit(@Advice.This ServerLevel level, @Advice.Return GameRules rules) {
            if (isLive(level)) syncRules(level, rules);
        }
    }

    public static void syncRules(ServerLevel level, GameRules rules) {
        Map<String, String> known = KNOWN_RULES.computeIfAbsent(rules, key -> new ConcurrentHashMap<>());
        WorldCalls.getWorldGamerules(GetWorldGamerulesRequest.newBuilder().setWorldUuid(id(level)).build())
            .getGamerulesMap()
            .forEach((name, value) -> {
                if (value.equals(known.get(name))) return;
                GameRule<?> rule = BuiltInRegistries.GAME_RULE.getValue(net.minecraft.resources.Identifier.parse(name));
                if (rule != null && rules.rules.has(rule)) setRule(rules, rule, value);
                known.put(name, value);
            });
    }

    private static <T> void setRule(GameRules rules, GameRule<T> rule, String value) {
        rules.rules.set(rule, rule.deserialize(value).getOrThrow());
    }

    /** The first event of a level comes in this method, and a plugin may change the level there already. */
    public static final class NewLevel {
        @Advice.OnMethodEnter
        public static void enter(@Advice.Argument(0) ServerLevel level) {
            ShadowChunks.attach(level);
        }
    }

    public static final class GameRuleChanged {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.Argument(0) ServerLevel level,
            @Advice.Argument(1) GameRule<?> rule,
            @Advice.Argument(2) Object value
        ) {
            if (!isLive(level)) return false;
            pushRule(level, rule, value);
            return true;
        }
    }

    @SuppressWarnings("unchecked")
    public static <T> void pushRule(ServerLevel level, GameRule<T> rule, Object value) {
        String text = rule.serialize((T) value);
        WorldCalls.setWorldGamerule(SetWorldGameruleRequest.newBuilder()
            .setWorldUuid(id(level))
            .setRule(rule.id())
            .setValue(text)
            .build());
        // Java has the new value already, and the next look at the server must see a difference if it refused.
        KNOWN_RULES.values().forEach(known -> known.remove(rule.id()));
    }

    public static final class DifficultyChanged {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.Argument(0) ServerLevel level,
            @Advice.Argument(1) Difficulty difficulty,
            @Advice.Argument(3) boolean ignoreLock
        ) {
            if (isLive(level)) pushDifficulty(level, difficulty, ignoreLock);
        }
    }

    public static void pushDifficulty(ServerLevel level, Difficulty difficulty, boolean ignoreLock) {
        WorldCalls.setWorldDifficulty(SetWorldDifficultyRequest.newBuilder()
            .setWorldUuid(id(level))
            .setDifficulty(difficulty.name())
            .setIgnoreLock(ignoreLock)
            .build());
    }

    public static final class GetDifficulty {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Return(readOnly = false) org.bukkit.Difficulty value) {
            if (isLive(world.getHandle())) value = difficultyOf(world);
        }
    }

    public static org.bukkit.Difficulty difficultyOf(CraftWorld world) {
        return CraftDifficulty.toBukkit(difficulty(info(world.getHandle())));
    }

    public static final class GetSeed {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Return(readOnly = false) long seed) {
            if (isLive(world.getHandle())) seed = info(world.getHandle()).getSeed();
        }
    }

    public static final class SeaLevel {
        @Advice.OnMethodExit
        public static void exit(@Advice.This ServerLevel level, @Advice.Return(readOnly = false) int height) {
            if (isLive(level)) height = info(level).getSeaLevel();
        }
    }

    /** The server also reports structures that somebody has already found. */
    public static final class LocateStructure {
        public static StructureSearchResult locate(
            @This CraftWorld world,
            @Argument(0) Location origin,
            @Argument(1) List<Structure> structures,
            @Argument(2) int radius,
            @Argument(3) boolean findUnexplored
        ) {
            LocateRequest.Builder request = locateFrom(world, origin).setRadius(radius);
            Map<String, Structure> wanted = new HashMap<>();
            for (Structure structure : structures) wanted.put(structure.getKey().toString(), structure);
            LocateResponse found = WorldCalls.locateStructure(request.addAllKeys(wanted.keySet()).build());
            return found.getKey().isEmpty() ? null : new CraftStructureSearchResult(
                wanted.get(found.getKey()), new Location(world, found.getX(), found.getY(), found.getZ()));
        }
    }

    public static final class LocateBiome {
        public static BiomeSearchResult locate(
            @This CraftWorld world,
            @Argument(0) Location origin,
            @Argument(1) int radius,
            @Argument(2) int horizontalInterval,
            @Argument(3) int verticalInterval,
            @Argument(4) Biome[] biomes
        ) {
            Map<String, Biome> wanted = new HashMap<>();
            for (Biome biome : biomes) wanted.put(biome.getKey().toString(), biome);
            LocateResponse found = WorldCalls.locateBiome(locateFrom(world, origin)
                .setRadius(radius)
                .setHorizontalStep(horizontalInterval)
                .setVerticalStep(verticalInterval)
                .addAllKeys(wanted.keySet())
                .build());
            return found.getKey().isEmpty() ? null : new CraftBiomeSearchResult(
                wanted.get(found.getKey()), new Location(world, found.getX(), found.getY(), found.getZ()));
        }
    }

    private static LocateRequest.Builder locateFrom(CraftWorld world, Location origin) {
        return LocateRequest.newBuilder()
            .setWorldUuid(id(world.getHandle()))
            .setX(origin.getBlockX()).setY(origin.getBlockY()).setZ(origin.getBlockZ());
    }

    // Spawn. The server has one, in one of its worlds; the others keep what Java has.

    public static final class GetSpawn {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Return(readOnly = false) Location spawn) {
            if (isLive(world.getHandle())) spawn = spawn(world, spawn);
        }
    }

    public static Location spawn(CraftWorld world, Location own) {
        GetWorldInfoResponse info = info(world.getHandle());
        if (!info.getHasSpawn()) return own;
        return new Location(world, info.getSpawnX(), info.getSpawnY(), info.getSpawnZ(), info.getSpawnAngle(), info.getSpawnPitch());
    }

    // Limits

    private static SetWorldLimitsRequest.Builder limits(ServerLevel level) {
        return SetWorldLimitsRequest.newBuilder().setWorldUuid(id(level));
    }

    public static int viewDistance(ServerLevel level) {
        return isLive(level) ? info(level).getViewDistance() : level.getServer().getPlayerList().getViewDistance();
    }

    public static int simulationDistance(ServerLevel level) {
        return isLive(level) ? info(level).getSimulationDistance() : level.getServer().getPlayerList().getSimulationDistance();
    }

    public static void setViewDistance(ServerLevel level, int distance) {
        if (distance < 2 || distance > 32) {
            throw new IllegalArgumentException("View distance " + distance + " is out of range of [2, 32]");
        }
        if (isLive(level)) WorldCalls.setWorldLimits(limits(level).setViewDistance(distance).build());
    }

    public static void setSimulationDistance(ServerLevel level, int distance) {
        if (distance < 2 || distance > 32) {
            throw new IllegalArgumentException("Simulation distance " + distance + " is out of range of [2, 32]");
        }
        if (isLive(level)) WorldCalls.setWorldLimits(limits(level).setSimulationDistance(distance).build());
    }

    public static final class IsAutoSave {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Return(readOnly = false) boolean enabled) {
            if (isLive(world.getHandle())) enabled = info(world.getHandle()).getAutoSave();
        }
    }

    public static final class SetAutoSave {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftWorld world, @Advice.Argument(0) boolean enabled) {
            pushAutoSave(world.getHandle(), enabled);
        }
    }

    public static void pushAutoSave(ServerLevel level, boolean enabled) {
        if (isLive(level)) WorldCalls.setWorldLimits(limits(level).setAutoSave(enabled).build());
    }

    public static final class SetSpawnLimit {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftWorld world,
            @Advice.Argument(0) SpawnCategory category,
            @Advice.Argument(1) int limit
        ) {
            pushSpawnLimit(world.getHandle(), category, limit);
        }
    }

    public static void pushSpawnLimit(ServerLevel level, SpawnCategory category, int limit) {
        if (isLive(level)) WorldCalls.setWorldLimits(limits(level).putSpawns(category.name(), limit).build());
    }

    /** Settings that the server has once for all worlds, or not at all. */
    public static final class NotConnected {
        @Advice.OnMethodExit
        public static void exit(@Advice.Origin("#m") String method) {
            sayNotConnected(method);
        }
    }

    public static void sayNotConnected(String method) {
        if (NOT_CONNECTED.add(method)) {
            LogUtils.getLogger().warn(
                "A Java plugin called World.{}: The server does not follow this yet. This is logged once.", method);
        }
    }

    /** The server fires the event. */
    public static final class SetSpawn {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This CraftWorld world,
            @Advice.Argument(0) int x,
            @Advice.Argument(1) int y,
            @Advice.Argument(2) int z,
            @Advice.Argument(3) float yaw,
            @Advice.Argument(4) float pitch
        ) {
            return pushSpawn(world, x, y, z, yaw, pitch);
        }

        @Advice.OnMethodExit
        public static void exit(@Advice.Enter boolean done, @Advice.Return(readOnly = false) boolean answer) {
            if (done) answer = true;
        }
    }

    public static boolean pushSpawn(CraftWorld world, int x, int y, int z, float yaw, float pitch) {
        ServerLevel level = world.getHandle();
        if (!isLive(level) || !info(level).getHasSpawn()) return false;
        WorldCalls.setWorldSpawn(SetWorldSpawnRequest.newBuilder()
            .setWorldUuid(id(level)).setX(x).setY(y).setZ(z).setAngle(yaw).setPitch(pitch).build());
        return true;
    }

    // Border

    public static final class Border {
        @Advice.OnMethodExit
        public static void exit(@Advice.This ServerLevel level, @Advice.Return WorldBorder border) {
            if (isLive(level)) syncBorder(level, border);
        }
    }

    /** Plugins keep the object of a border, so each use brings it up to date. */
    public static final class BorderUsed {
        @Advice.OnMethodEnter
        public static void enter(@Advice.FieldValue("handle") WorldBorder border) {
            if (isLive(border.world)) syncBorder(border.world, border);
        }
    }

    /** The setters of a border tell the plugins and the listeners that something changes, so this goes past them. */
    public static synchronized void syncBorder(ServerLevel level, WorldBorder border) {
        WorldBorderData data = WorldCalls.getWorldBorder(GetWorldBorderRequest.newBuilder().setWorldUuid(id(level)).build());
        if (data.equals(KNOWN_BORDERS.put(border, data))) return;
        try {
            set(border, "centerX", data.getCenterX());
            set(border, "centerZ", data.getCenterZ());
            set(border, "damagePerBlock", data.getDamagePerBlock());
            set(border, "safeZone", data.getDamageBuffer());
            set(border, "warningTime", data.getWarningTime());
            set(border, "warningBlocks", data.getWarningBlocks());
            // After the center, which it reads.
            set(border, "extent", data.getLerpTicks() > 0
                ? extent("Moving", double.class, double.class, long.class, long.class)
                    .newInstance(border, data.getSize(), data.getTargetSize(), data.getLerpTicks(), level.getGameTime())
                : extent("Static", double.class).newInstance(border, data.getSize()));
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException("The border of a world has changed its form", e);
        }
    }

    private static void set(WorldBorder border, String name, Object value) throws ReflectiveOperationException {
        Field field = WorldBorder.class.getDeclaredField(name);
        field.setAccessible(true);
        field.set(border, value);
    }

    private static Constructor<?> extent(String kind, Class<?>... parameters) throws ReflectiveOperationException {
        Class<?>[] all = new Class<?>[parameters.length + 1];
        all[0] = WorldBorder.class;
        System.arraycopy(parameters, 0, all, 1, parameters.length);
        Constructor<?> constructor = Class.forName(WorldBorder.class.getName() + "$" + kind + "BorderExtent").getDeclaredConstructor(all);
        constructor.setAccessible(true);
        return constructor;
    }

    /** What a plugin changes about the border goes to the server. */
    private record BorderPusher(ServerLevel level) implements BorderChangeListener {

        private void push(Consumer<SetWorldBorderRequest.Builder> change) {
            SetWorldBorderRequest.Builder request = SetWorldBorderRequest.newBuilder().setWorldUuid(id(level));
            change.accept(request);
            WorldCalls.setWorldBorder(request.build());
        }

        @Override
        public void onSetSize(WorldBorder border, double size) {
            push(request -> request.setSize(size));
        }

        @Override
        public void onLerpSize(WorldBorder border, double from, double to, long ticks, long gameTime) {
            push(request -> request.setSize(to).setLerpTicks(ticks));
        }

        @Override
        public void onSetCenter(WorldBorder border, double x, double z) {
            push(request -> request.setCenterX(x).setCenterZ(z));
        }

        @Override
        public void onSetWarningTime(WorldBorder border, int ticks) {
            push(request -> request.setWarningTime(ticks));
        }

        @Override
        public void onSetWarningBlocks(WorldBorder border, int blocks) {
            push(request -> request.setWarningBlocks(blocks));
        }

        @Override
        public void onSetDamagePerBlock(WorldBorder border, double damage) {
            push(request -> request.setDamagePerBlock(damage));
        }

        @Override
        public void onSetSafeZone(WorldBorder border, double blocks) {
            push(request -> request.setDamageBuffer(blocks));
        }
    }

    // What happens in the world

    public static final class LevelMethods {

        public static LongSet getForceLoadedChunks(@This ServerLevel level) {
            LongSet chunks = new LongOpenHashSet();
            for (ChunkCoordProto chunk : WorldCalls.getForceLoadedChunks(
                GetForceLoadedChunksRequest.newBuilder().setWorldUuid(id(level)).build()).getChunksList()) {
                chunks.add(ChunkPos.pack(chunk.getX(), chunk.getZ()));
            }
            return LongSets.unmodifiable(chunks);
        }

        public static boolean setChunkForced(@This ServerLevel level, @Argument(0) int x, @Argument(1) int z, @Argument(2) boolean forced) {
            boolean changed = WorldCalls.setChunkForceLoaded(SetChunkForceLoadedRequest.newBuilder()
                .setWorldUuid(id(level)).setX(x).setZ(z).setForced(forced).build()).getChanged();
            if (forced && changed) level.getChunk(x, z);
            return changed;
        }

        /** The server fires the event, so that plugins of every kind hear it. */
        public static boolean strikeLightning(
            @This ServerLevel level, @Argument(0) Entity lightning, @Argument(1) LightningStrikeEvent.Cause cause
        ) {
            boolean allowed = WorldCalls.strikeLightning(StrikeLightningRequest.newBuilder()
                .setWorldUuid(id(level))
                .setX(lightning.getX()).setY(lightning.getY()).setZ(lightning.getZ())
                .setEffectOnly(lightning instanceof LightningBolt bolt && bolt.isEffect)
                .setCause(cause.name())
                .build()).getDone();
            return allowed && level.addFreshEntity(lightning);
        }

        public static ServerExplosion explode0(
            @This ServerLevel level,
            @Argument(0) Entity source,
            @Argument(1) DamageSource damage,
            @Argument(2) ExplosionDamageCalculator calculator,
            @Argument(3) double x,
            @Argument(4) double y,
            @Argument(5) double z,
            @Argument(6) float power,
            @Argument(7) boolean fire,
            @Argument(8) Level.ExplosionInteraction interaction,
            @Argument(13) Consumer<ServerExplosion> configurator
        ) {
            ServerExplosion explosion = new ServerExplosion(level, source, damage, calculator, new Vec3(x, y, z), power, fire,
                net.minecraft.world.level.Explosion.BlockInteraction.KEEP);
            if (configurator != null) configurator.accept(explosion);
            CreateWorldExplosionRequest.Builder request = CreateWorldExplosionRequest.newBuilder()
                .setWorldUuid(id(level))
                .setX(x).setY(y).setZ(z)
                .setPower(power)
                .setSetFire(fire)
                .setInteraction(interaction.name())
                .setHurtSource(!explosion.excludeSourceFromDamage);
            if (source != null) request.setSource(BridgeUtils.convertUuid(source.getUUID()));
            explosion.wasCanceled = !WorldCalls.createWorldExplosion(request.build()).getDone();
            return explosion;
        }
    }

    public static final class Save {
        public static void save(@This CraftWorld world, @Argument(0) boolean flush) {
            saveValues(world.getHandle());
            WorldCalls.saveWorld(SaveWorldRequest.newBuilder().setWorldUuid(id(world.getHandle())).build());
        }
    }

    /** Keeps a chunk loaded and ticking for the plugins, apart from those that commands force. */
    public static void holdChunk(ServerLevel level, int x, int z, boolean hold) {
        WorldCalls.holdChunk(HoldChunkRequest.newBuilder().setWorldUuid(id(level)).setX(x).setZ(z).setHold(hold).build());
    }

    /** Sounds and effects for everybody near a place. The server knows who that is. */
    public static final class Broadcast {
        public static void broadcast(
            @This PlayerList players,
            @Argument(0) Player except,
            @Argument(1) double x,
            @Argument(2) double y,
            @Argument(3) double z,
            @Argument(4) double range,
            @Argument(5) ResourceKey<Level> dimension,
            @Argument(6) Packet<?> packet
        ) {
            broadcastPacket(players.getServer().getLevel(dimension), except, null, x, y, z, range, packet);
        }
    }

    @SuppressWarnings("unchecked")
    private static int broadcastPacket(ServerLevel level, Entity except, Entity only, double x, double y, double z, double range, Packet<?> packet) {
        ByteBuf bytes = Unpooled.buffer();
        try {
            GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(level.registryAccess()))
                .codec().encode(bytes, (Packet<? super ClientGamePacketListener>) packet);
            BroadcastPacketRequest.Builder request = BroadcastPacketRequest.newBuilder()
                .setWorldUuid(id(level))
                .setX(x).setY(y).setZ(z)
                .setRange(range)
                .setPacket(ByteString.copyFrom(bytes.nioBuffer()));
            if (except != null) request.setExcept(BridgeUtils.convertUuid(except.getUUID()));
            if (only != null) request.setOnly(BridgeUtils.convertUuid(only.getUUID()));
            return WorldCalls.broadcastPacket(request.build()).getPlayers();
        } finally {
            bytes.release();
        }
    }

    public static final class Particles {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This ServerLevel level
        ) {
            return isLive(level);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This ServerLevel level,
            @Advice.Enter boolean live,
            @Advice.AllArguments Object[] arguments,
            @Advice.Return(readOnly = false) int count
        ) {
            if (live) count = particles(level, arguments);
        }
    }

    public static int particles(ServerLevel level, Object[] a) {
        boolean far = (boolean) a[3];
        double x = (double) a[5];
        double y = (double) a[6];
        double z = (double) a[7];
        ClientboundLevelParticlesPacket packet = new ClientboundLevelParticlesPacket(
            (ParticleOptions) a[2], far, (boolean) a[4], x, y, z,
            (float) (double) a[9], (float) (double) a[10], (float) (double) a[11],
            (float) (double) a[12], (float) (double) a[13], (float) (double) a[14],
            (int) a[8], (ClientboundLevelParticlesPacket.RandomizationType) a[15]);
        // ServerLevel.sendParticles
        double range = far ? 512.0 : 32.0;
        List<?> receivers = (List<?>) a[0];
        Entity sender = (Entity) a[1];
        if (receivers == level.players() && sender == null) return broadcastPacket(level, null, null, x, y, z, range, packet);
        int count = 0;
        for (Object receiver : receivers) {
            ServerPlayer player = (ServerPlayer) receiver;
            // A hidden sender is not seen by them either.
            if (sender instanceof ServerPlayer hidden && !player.getBukkitEntity().canSee(hidden.getBukkitEntity())) continue;
            count += broadcastPacket(level, null, player, x, y, z, range, packet);
        }
        return count;
    }
}
