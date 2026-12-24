package org.patchbukkit.bootstrap;

import com.destroystokyo.paper.profile.PaperServicesDiscoveryService;
import io.papermc.paper.command.brigadier.PaperCommands;
import io.papermc.paper.configuration.PaperConfigurationsInitializer;
import io.papermc.paper.datapack.DynamicBuiltinPacks;
import io.papermc.paper.plugin.PluginInitializerManager;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventRunner;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import io.papermc.paper.threadedregions.RegionizedServerInitEvent;
import io.papermc.paper.world.migration.WorldFolderMigration;
import java.io.File;
import java.lang.reflect.Field;
import java.net.Proxy;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.atomic.AtomicReference;
import joptsimple.OptionParser;
import joptsimple.OptionSet;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.registries.Registries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.Main;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.Services;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.dedicated.DedicatedServerProperties;
import net.minecraft.server.dedicated.DedicatedServerSettings;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.Util;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.LevelStorageSource.LevelStorageAccess;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.craftbukkit.help.SimpleHelpMap;
import org.bukkit.craftbukkit.util.ServerShutdownThread;
import org.bukkit.event.server.ServerLoadEvent;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginLoadOrder;
import org.patchbukkit.log.LogBridge;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.network.ShadowPlayers;
import org.patchbukkit.network.VirtualChannelManager;
import org.patchbukkit.world.ChunkValues;
import org.patchbukkit.world.ShadowBlockEntities;
import org.patchbukkit.world.WorldSettings;
import org.spigotmc.WatchdogThread;

/**
 * Starts the real Paper server on the way of Paper's own {@code net.minecraft.server.Main}, but its
 * thread never ticks: worlds, players and connections are in the native server. It gives the plugins
 * the registries, the {@link DedicatedServer} and the {@link CraftServer} they know.
 *
 * <p>src/lib.rs calls {@link #boot}, {@link #ready} and {@link #disablePlugins} on the Server thread.
 */
public final class HeadlessPaperServer {

    private static volatile DedicatedServer server;

    private HeadlessPaperServer() {}

    /** @return the server, or {@code null} before it exists */
    public static DedicatedServer get() {
        return server;
    }

    public static boolean isBooted() {
        return server != null;
    }

    /**
     * Starts Paper and enables the plugins.
     *
     * @param plugins the folder of the plugins. The settings of Bukkit, Spigot and Paper are next to it.
     * @param cache for everything the owner of the server need not see
     */
    public static void boot(String plugins, String cache) throws Exception {
        LogBridge.init();
        WorldBridge.patch();
        EntityBridge.patch();
        PlayerBridge.patch();
        InventoryBridge.patch();
        ServerBridge.patch();
        EventBridge.patch();
        CommandBridge.patch();
        ExitBridge.patch(new File(cache, "bridge"));
        BridgePatcher.applyAll();

        server = create(createOptions(relative(plugins), relative(cache)));

        CraftServer craftServer = server.server;
        craftServer.loadPlugins();
        craftServer.enablePlugins(PluginLoadOrder.STARTUP);
        PumpkinDedicatedServer.initWorlds(server);
        craftServer.enablePlugins(PluginLoadOrder.POSTWORLD);
    }

    /** The second half of the start: from here on the plugins get events and ticks. */
    public static void ready() {
        CraftServer craftServer = server.server;
        PaperCommands.INSTANCE.setValid();
        LifecycleEventRunner.INSTANCE.callReloadableRegistrarEvent(
            LifecycleEvents.COMMANDS,
            PaperCommands.INSTANCE,
            Plugin.class,
            ReloadableRegistrarEvent.Cause.INITIAL
        );
        craftServer.getCommandMap().registerServerAliases();
        ((SimpleHelpMap) craftServer.getHelpMap()).initializeCommands();
        new ServerLoadEvent(ServerLoadEvent.LoadType.STARTUP).callEvent();
        new RegionizedServerInitEvent().callEvent();
        CommandBridge.sync();
        VirtualChannelManager.getInstance().refreshPacketInterceptionState();
    }

    public static void disablePlugins() throws ReflectiveOperationException {
        // Bukkit.isStopping() reads it.
        Field stopped = MinecraftServer.class.getDeclaredField("hasStopped");
        stopped.setAccessible(true);
        stopped.setBoolean(server, true);

        Mirrors.begin();
        ShadowBlockEntities.job(server.server::disablePlugins);
        server.server.waitForAsyncTasksShutdown();
        WorldSettings.saveValues();
        // A plugin may have kept the container of a chunk from earlier.
        ChunkValues.flush();
        ShadowPlayers.leaveAll();
        Mirrors.flushAll();
        Mirrors.end();
    }

    /** Plugins show such paths and take them apart, and on Paper they start with "plugins". */
    private static Path relative(String path) {
        Path here = Path.of("").toAbsolutePath();
        Path absolute = Path.of(path).toAbsolutePath();
        return absolute.startsWith(here) ? here.relativize(absolute) : absolute;
    }

    private static DedicatedServer create(OptionSet options) throws Exception {
        org.bukkit.craftbukkit.Main.useConsole = false;
        org.bukkit.craftbukkit.Main.useJline = false;
        SharedConstants.tryDetectVersion();
        // It names the folder that new versions of plugins come from.
        PaperConfigurationsInitializer.load(options);
        // Not the container of an old bukkit.yml: old settings are converted into this folder.
        PaperConfigurationsInitializer.earlyGlobalConfig().misc.worldContainer = options.valueOf("world-dir").toString();
        PluginInitializerManager.load(options);
        Bootstrap.bootStrap();
        Bootstrap.validate();

        DedicatedServerSettings settings = new DedicatedServerSettings(options);
        settings.forceSave();
        DedicatedServerProperties properties = settings.getProperties();

        File universe = (File) options.valueOf("world-dir");
        Files.createDirectories(universe.toPath());
        Services services = Services.create(
            PaperServicesDiscoveryService.create(Proxy.NO_PROXY, SharedConstants.getCurrentVersion().id()),
            universe,
            new File(universe.getParentFile(), "usercache.json"),
            options
        );
        NotificationManager notificationManager = new NotificationManager();

        LevelStorageAccess access = LevelStorageSource.createDefault(universe.toPath())
            .validateAndCreateAccess(properties.levelName);
        WorldFolderMigration.didInitialLoad = true;

        PackRepository packRepository = ServerPacksSource.createPackRepository(access);
        DynamicBuiltinPacks.refreshAllMetadata(access);

        // Always a new world: it only brings the registries, the real worlds are in the native server.
        WorldLoader.InitConfig initConfig = new WorldLoader.InitConfig(
            new WorldLoader.PackConfig(
                packRepository,
                new WorldDataConfiguration(properties.initialDataPackConfiguration, FeatureFlags.DEFAULT_FLAGS),
                false,
                true
            ),
            Commands.CommandSelection.DEDICATED,
            properties.functionPermissions
        );
        AtomicReference<WorldLoader.DataLoadContext> loadContext = new AtomicReference<>();
        WorldStem worldStem = Util.blockUntilDone(
            executor -> WorldLoader.load(
                initConfig,
                context -> {
                    loadContext.set(context);
                    return Main.createNewWorldData(
                        settings,
                        context,
                        context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM),
                        false,
                        false
                    );
                },
                WorldStem::new,
                Util.backgroundExecutor(),
                executor
            )
        ).get();

        DedicatedServer created = new DedicatedServer(
            options,
            loadContext.get(),
            Thread.currentThread(),
            access,
            packRepository,
            worldStem,
            Optional.empty(),
            settings,
            DataFixers.getDataFixer(),
            services,
            null,
            notificationManager
        );
        notificationManager.setServer(created);
        removeShutdownHook();
        PumpkinDedicatedServer.init(created);
        installWatchdog();
        return created;
    }

    /**
     * Plugins such as WorldEdit tick Spigot's watchdog and expect that it exists. This one is never
     * started: it would stop the whole process.
     */
    private static void installWatchdog() throws ReflectiveOperationException {
        var constructor = WatchdogThread.class.getDeclaredConstructor(long.class, boolean.class);
        constructor.setAccessible(true);
        Field instance = WatchdogThread.class.getDeclaredField("instance");
        instance.setAccessible(true);
        instance.set(null, constructor.newInstance(Long.MAX_VALUE / 4, false));
    }

    /** The hook of MinecraftServer waits for the end of its tick loop, which never runs here. */
    @SuppressWarnings("unchecked")
    private static void removeShutdownHook() throws ReflectiveOperationException {
        Class<?> hooksClass = Class.forName("java.lang.ApplicationShutdownHooks");
        Field hooksField = hooksClass.getDeclaredField("hooks");
        hooksField.setAccessible(true);
        List<Thread> hooks;
        synchronized (hooksClass) {
            hooks = List.copyOf(((IdentityHashMap<Thread, Thread>) hooksField.get(null)).keySet());
        }
        for (Thread hook : hooks) {
            if (hook instanceof ServerShutdownThread) Runtime.getRuntime().removeShutdownHook(hook);
        }
    }

    /** The options of {@code org.bukkit.craftbukkit.Main}. */
    private static OptionSet createOptions(Path plugins, Path cache) {
        Path root = plugins.resolveSibling("");
        OptionParser parser = new OptionParser();
        file(parser, List.of("c", "config"), cache.resolve("server.properties"));
        file(parser, List.of("P", "plugins"), plugins);
        file(parser, List.of("W", "world-dir", "universe", "world-container"), cache.resolve("worlds"));
        file(parser, List.of("b", "bukkit-settings"), root.resolve("bukkit.yml"));
        file(parser, List.of("C", "commands-settings"), root.resolve("commands.yml"));
        file(parser, List.of("S", "spigot-settings"), root.resolve("spigot.yml"));
        file(parser, List.of("paper-dir", "paper-settings-directory"), root.resolve("config"));
        file(parser, List.of("paper", "paper-settings"), root.resolve("paper.yml"));
        for (String none : List.of("add-plugin", "add-extra-plugin-jar", "add-plugin-dir", "add-extra-plugin-dir")) {
            parser.accepts(none).withRequiredArg().ofType(File.class).defaultsTo(new File[0]);
        }
        for (String text : List.of("host", "server-ip", "world", "level-name", "serverId", "pidFile", "server-name")) {
            parser.accepts(text).withRequiredArg();
        }
        for (String number : List.of("port", "server-port", "size", "max-players")) {
            parser.accepts(number).withRequiredArg().ofType(Integer.class);
        }
        parser.accepts("online-mode").withRequiredArg().ofType(Boolean.class);
        for (String flag : List.of(
            "jfrProfile", "forceUpgrade", "eraseCache", "recreateRegionFiles", "safeMode",
            "nogui", "nojline", "noconsole", "version", "demo", "bonusChest", "initSettings"
        )) {
            parser.accepts(flag);
        }
        return parser.parse("--nogui", "--noconsole");
    }

    private static void file(OptionParser parser, List<String> names, Path path) {
        parser.acceptsAll(names).withRequiredArg().ofType(File.class).defaultsTo(path.toFile());
    }
}
