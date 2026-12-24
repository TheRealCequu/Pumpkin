package org.patchbukkit.bootstrap;

import com.mojang.logging.LogUtils;
import io.netty.channel.ChannelFuture;
import io.netty.channel.embedded.EmbeddedChannel;
import io.papermc.paper.command.brigadier.PaperCommands;
import io.papermc.paper.world.PaperWorldLoader;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Optional;
import net.minecraft.commands.CommandBuildContext;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.dedicated.DedicatedPlayerList;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.network.ServerConnectionListener;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.dimension.LevelStem;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.level.levelgen.flat.FlatLevelGeneratorSettings;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.PlayerDataStorage;
import org.bukkit.World;
import org.bukkit.event.world.WorldInitEvent;
import org.bukkit.event.world.WorldLoadEvent;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.world.ShadowChunks;
import org.patchbukkit.world.WorldSettings;
import org.slf4j.Logger;
import patchbukkit.common.EmptyRequest;
import patchbukkit.server.ServerCalls;
import patchbukkit.server.ServerInfoResponse;
import patchbukkit.world.GetWorldInfoRequest;
import patchbukkit.world.GetWorldInfoResponse;
import patchbukkit.world.WorldCalls;

/** What {@code DedicatedServer.initServer} and {@code loadLevel} do, without threads, connections and chunks. */
public final class PumpkinDedicatedServer {

    private static final Logger LOGGER = LogUtils.getLogger();

    private PumpkinDedicatedServer() {}

    static void init(DedicatedServer server) throws Exception {
        PaperCommands.INSTANCE.setDispatcher(
            server.getCommands().upstreamDispatcher,
            CommandBuildContext.simple(server.getWorldData().enabledFeatures())
        );
        PaperCommands.INSTANCE.setValid();

        // The player list reads the global settings.
        server.paperConfigurations.initializeGlobalConfiguration(server);
        server.paperConfigurations.initializeWorldDefaultsConfiguration(server.registryAccess());

        // Creates the CraftServer, too.
        Field playerData = MinecraftServer.class.getDeclaredField("playerDataStorage");
        playerData.setAccessible(true);
        server.setPlayerList(new DedicatedPlayerList(server, server.registries(), (PlayerDataStorage) playerData.get(server)));

        ServerInfoResponse info = ServerCalls.getServerInfo(EmptyRequest.getDefaultInstance());
        server.setUsesAuthentication(info.getOnlineMode());
        server.setPort(info.getPort());
        server.setLocalIp(info.getIp());

        openConnections(server);
    }

    /**
     * Packet libraries such as PacketEvents and ProtocolLib wait until the server listens and put
     * their handler into the pipeline of that channel.
     */
    @SuppressWarnings("unchecked")
    private static void openConnections(DedicatedServer server) throws ReflectiveOperationException {
        Field channels = ServerConnectionListener.class.getDeclaredField("channels");
        channels.setAccessible(true);
        ((List<ChannelFuture>) channels.get(server.getConnection())).add(new EmbeddedChannel().newSucceededFuture());
    }

    /** Creates a level without chunks for every world of the native server. */
    static void initWorlds(DedicatedServer server) throws Exception {
        List<patchbukkit.common.UUID> ids =
            WorldCalls.getWorlds(EmptyRequest.getDefaultInstance()).getWorldUuidsList();
        List<GetWorldInfoResponse> infos = new ArrayList<>();
        int overworld = -1;
        for (patchbukkit.common.UUID id : ids) {
            GetWorldInfoResponse info = info(id);
            if (overworld < 0 && environment(info) == World.Environment.NORMAL) overworld = infos.size();
            infos.add(info);
        }
        if (overworld < 0) throw new IllegalStateException("Paper needs an overworld");

        // The scoreboards belong to the overworld, so it has to be the first.
        createLevel(server, ids.get(overworld), infos.get(overworld), LevelStem.OVERWORLD, Level.OVERWORLD);
        for (int i = 0; i < infos.size(); i++) {
            if (i != overworld) addWorld(server, ids.get(i), infos.get(i));
        }
    }

    /** Creates the level of a further world. */
    public static World addWorld(DedicatedServer server, patchbukkit.common.UUID id) {
        World known = server.server.getWorld(BridgeUtils.convertUuid(id));
        if (known != null) return known;
        return addWorld(server, id, info(id));
    }

    private static World addWorld(DedicatedServer server, patchbukkit.common.UUID id, GetWorldInfoResponse info) {
        // For Bukkit "Arena" and "arena" are one name.
        if (server.server.getWorld(info.getName()) != null) {
            String name = info.getName() + "_" + mark(info);
            LOGGER.warn("Java plugins know the world in {} as {}, because there is another {}", info.getFolder(), name, info.getName());
            info = info.toBuilder().setName(name).build();
        }
        Identifier key = Identifier.parse(info.getDimension());
        if (isTaken(server, key)) key = key(server, info);
        return createLevel(
            server,
            id,
            info,
            ResourceKey.create(Registries.LEVEL_STEM, key),
            ResourceKey.create(Registries.DIMENSION, key)
        );
    }

    /** Bukkit names further worlds after their folder. */
    private static Identifier key(DedicatedServer server, GetWorldInfoResponse info) {
        String path = info.getName().toLowerCase(Locale.ROOT).replace(' ', '_');
        if (Identifier.isValidPath(path)) {
            Identifier key = Identifier.withDefaultNamespace(path);
            if (!isTaken(server, key)) return key;
        }
        // Many folders can have the same letters left, but the mark is only theirs.
        return Identifier.withDefaultNamespace(path.replaceAll("[^a-z0-9_./-]", "_") + "_" + mark(info));
    }

    /** The same after every start. */
    private static String mark(GetWorldInfoResponse info) {
        return Integer.toHexString((info.getName() + "/" + info.getDimension()).hashCode());
    }

    private static boolean isTaken(DedicatedServer server, Identifier key) {
        return server.getLevel(ResourceKey.create(Registries.DIMENSION, key)) != null;
    }

    private static GetWorldInfoResponse info(patchbukkit.common.UUID id) {
        return WorldCalls.getWorldInfo(GetWorldInfoRequest.newBuilder().setWorldUuid(id).build());
    }

    private static World.Environment environment(GetWorldInfoResponse info) {
        return switch (info.getDimension()) {
            case "minecraft:the_nether" -> World.Environment.NETHER;
            case "minecraft:the_end" -> World.Environment.THE_END;
            default -> World.Environment.NORMAL;
        };
    }

    private static World createLevel(
        DedicatedServer server,
        patchbukkit.common.UUID id,
        GetWorldInfoResponse info,
        ResourceKey<LevelStem> stemKey,
        ResourceKey<Level> key
    ) {
        RegistryAccess.Frozen registries = server.registryAccess();
        World.Environment environment = environment(info);
        Holder<DimensionType> type = registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(switch (environment) {
            case NETHER -> BuiltinDimensionTypes.NETHER;
            case THE_END -> BuiltinDimensionTypes.END;
            default -> BuiltinDimensionTypes.OVERWORLD;
        });
        FlatLevelGeneratorSettings empty = new FlatLevelGeneratorSettings(
            Optional.empty(),
            registries.lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.THE_VOID),
            List.of()
        );

        PaperWorldLoader.LoadedWorldData saved = PaperWorldLoader.loadWorldData(server, key, info.getName());
        PaperWorldLoader.LoadedWorldData data =
            new PaperWorldLoader.LoadedWorldData(
                info.getName(), BridgeUtils.convertUuid(id), WorldSettings.loadValues(server, key, info), saved.levelOverrides());
        BlockPos spawn = new BlockPos(info.getSpawnX(), info.getSpawnY(), info.getSpawnZ());
        data.levelOverrides().setSpawn(LevelData.RespawnData.of(key, spawn, info.getSpawnAngle(), 0.0F));
        data.levelOverrides().setInitialized(true);

        server.createLevel(
            new LevelStem(type, new FlatLevelSource(empty)),
            new PaperWorldLoader.WorldLoadingInfoAndData(
                new PaperWorldLoader.WorldLoadingInfo(environment, stemKey, key, true),
                data
            ),
            new LevelDataAndDimensions.WorldDataAndGenSettings(server.getWorldData(), server.getWorldGenSettings())
        );
        ShadowChunks.attach(server.getLevel(key));
        World world = server.getLevel(key).getWorld();
        new WorldInitEvent(world).callEvent();
        new WorldLoadEvent(world).callEvent();
        return world;
    }
}
