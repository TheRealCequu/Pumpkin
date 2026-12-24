package org.patchbukkit.bootstrap;

import com.google.protobuf.Empty;
import com.destroystokyo.paper.event.server.WhitelistToggleEvent;
import java.lang.reflect.Field;
import java.util.Arrays;
import java.util.Map;
import java.util.logging.Level;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.legacy.LegacyComponentSerializer;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.permissions.PermissionLevel;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.World;
import org.bukkit.WorldCreator;
import org.bukkit.WorldType;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.world.WorldSettings;
import patchbukkit.common.EmptyRequest;
import patchbukkit.server.ChangeTicksRequest;
import patchbukkit.server.CreateWorldRequest;
import patchbukkit.server.ServerCalls;
import patchbukkit.server.ServerInfoResponse;
import patchbukkit.server.ServerSettings;
import patchbukkit.server.TicksResponse;

import static net.bytebuddy.matcher.ElementMatchers.isPublic;
import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.namedOneOf;
import static net.bytebuddy.matcher.ElementMatchers.returns;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;
import static net.bytebuddy.matcher.ElementMatchers.takesNoArguments;

/** The settings, ticks and worlds of the server. They belong to the server, Java keeps no copy. */
public final class ServerBridge {

    private ServerBridge() {}

    public static void patch() {
        UserListBridge.patch();
        BridgePatcher.register(CraftServer.class, "ServerBridge", builder -> builder
            .visit(Advice.to(Get.class).on(
                namedOneOf(
                    "motd", "getMotd", "getMaxPlayers", "hasWhitelist", "isWhitelistEnforced", "getIdleTimeout",
                    "getDefaultGameMode", "getAllowFlight", "getTPS", "getAverageTickTime", "getTickTimes"
                ).and(takesNoArguments())
            ))
            .visit(Advice.to(Change.class).on(
                namedOneOf(
                    "motd", "setMotd", "setMaxPlayers", "setWhitelist", "setWhitelistEnforced", "setIdleTimeout",
                    "setDefaultGameMode"
                ).and(takesArguments(1))
            ))
            .visit(Advice.to(SavePlayers.class).on(named("savePlayers")))
            .visit(Advice.to(Shutdown.class).on(named("shutdown")))
            .visit(Advice.to(CreateWorld.class).on(named("createWorld").and(takesArguments(WorldCreator.class))))
            .visit(Advice.to(UnloadWorld.class).on(
                named("unloadWorld").and(takesArguments(World.class, boolean.class))
            ))
        );
        BridgePatcher.register(tickManager(), "ServerBridge", builder -> builder
            .visit(Advice.to(GetTicks.class).on(isPublic().and(takesNoArguments())
                .and(namedOneOf(
                    "isRunningNormally", "isStepping", "isSprinting", "isFrozen", "getTickRate", "getFrozenTicksToRun"
                ))))
            .visit(Advice.to(ChangeTicks.class).on(namedOneOf(
                "setFrozen", "stepGameIfFrozen", "stopStepping", "requestGameToSprint", "stopSprinting"
            )))
            .visit(Advice.to(SetTickRate.class).on(named("setTickRate")))
            .visit(Advice.to(IsEntityFrozen.class).on(named("isFrozen").and(takesArguments(Entity.class))))
        );
        BridgePatcher.register(MinecraftServer.class, "ServerBridge", builder -> builder
            .visit(Advice.to(Stop.class).on(named("halt").and(takesArguments(boolean.class, boolean.class))))
        );
        BridgePatcher.register(DedicatedServer.class, "ServerBridge", builder -> builder
            .visit(Advice.to(Stop.class).on(named("stopServer").and(takesNoArguments())))
            .visit(Advice.to(InitServer.class).on(named("initServer").and(takesNoArguments())))
            .visit(Advice.to(OperatorPermissions.class).on(
                named("operatorUserPermissions").and(returns(LevelBasedPermissionSet.class))
            ))
        );
    }

    private static Class<?> tickManager() {
        try {
            return Class.forName("org.bukkit.craftbukkit.CraftServerTickManager");
        } catch (ClassNotFoundException e) {
            throw new IllegalStateException(e);
        }
    }

    public static ServerInfoResponse info() {
        return ServerCalls.getServerInfo(EmptyRequest.getDefaultInstance());
    }

    private static TicksResponse ticks() {
        return ServerCalls.getTicks(EmptyRequest.getDefaultInstance());
    }

    public static Object get(String method) {
        return switch (method) {
            case "motd" -> Convert.text(info().getMotd());
            case "getMotd" -> info().getMotdLegacy();
            case "getMaxPlayers" -> info().getMaxPlayers();
            case "hasWhitelist" -> info().getHasWhitelist();
            case "isWhitelistEnforced" -> info().getIsWhitelistEnforced();
            case "getIdleTimeout" -> info().getIdleTimeout();
            case "getDefaultGameMode" -> GameMode.valueOf(info().getDefaultGamemode());
            case "getAllowFlight" -> info().getAllowFlight();
            case "getAverageTickTime" -> ticks().getAverageMillis();
            case "getTickTimes" -> ticks().getTimesNanosList().stream().mapToLong(Long::longValue).toArray();
            case "getTPS" -> {
                // Bukkit wants those of 1, 5 and 15 minutes. The server only has the current ones.
                double[] tps = new double[3];
                Arrays.fill(tps, ticks().getTps());
                yield tps;
            }
            default -> throw new IllegalArgumentException(method);
        };
    }

    public static void change(String method, Object value) {
        ServerSettings.Builder settings = ServerSettings.newBuilder();
        switch (method) {
            case "motd" -> settings
                .setMotd(Convert.json((Component) value))
                .setMotdLegacy(LegacyComponentSerializer.legacySection().serialize((Component) value));
            case "setMotd" -> settings
                .setMotd(Convert.json(LegacyComponentSerializer.legacySection().deserialize((String) value)))
                .setMotdLegacy((String) value);
            case "setMaxPlayers" -> settings.setMaxPlayers((int) value);
            case "setWhitelist" -> {
                new WhitelistToggleEvent((boolean) value).callEvent();
                settings.setWhitelist((boolean) value);
            }
            case "setWhitelistEnforced" -> settings.setWhitelistEnforced((boolean) value);
            case "setIdleTimeout" -> settings.setIdleTimeout((int) value);
            case "setDefaultGameMode" -> settings.setDefaultGamemode(((GameMode) value).name().toLowerCase(java.util.Locale.ROOT));
            default -> throw new IllegalArgumentException(method);
        }
        ServerCalls.changeSettings(settings.build());
    }

    public static Object getTicks(String method) {
        TicksResponse ticks = ticks();
        return switch (method) {
            case "isRunningNormally" -> ticks.getIsRunningNormally();
            case "isStepping" -> ticks.getIsStepping();
            case "isSprinting" -> ticks.getIsSprinting();
            case "isFrozen" -> ticks.getIsFrozen();
            case "getTickRate" -> ticks.getTickRate();
            case "getFrozenTicksToRun" -> ticks.getFrozenTicksToRun();
            default -> throw new IllegalArgumentException(method);
        };
    }

    public static boolean changeTicks(String method, Object[] arguments) {
        ChangeTicksRequest.Builder request = ChangeTicksRequest.newBuilder();
        switch (method) {
            case "setTickRate" -> request.setTickRate((float) arguments[0]);
            case "setFrozen" -> request.setFrozen((boolean) arguments[0]);
            case "stepGameIfFrozen" -> request.setStep((int) arguments[0]);
            case "stopStepping" -> request.setStopStepping(Empty.getDefaultInstance());
            case "requestGameToSprint" -> request.setSprint((int) arguments[0]);
            case "stopSprinting" -> request.setStopSprinting(Empty.getDefaultInstance());
            default -> throw new IllegalArgumentException(method);
        }
        return ServerCalls.changeTicks(request.build()).getResult();
    }

    /** Like TickRateManager.isEntityFrozen. */
    public static boolean isFrozen(Entity entity) {
        return !ticks().getIsRunningNormally()
            && !(entity instanceof Player)
            && entity.getPassengers().stream().noneMatch(ServerBridge::carriesPlayer);
    }

    private static boolean carriesPlayer(Entity entity) {
        return entity instanceof Player || entity.getPassengers().stream().anyMatch(ServerBridge::carriesPlayer);
    }

    public static World createWorld(WorldCreator creator) {
        World existing = Bukkit.getWorld(creator.name());
        if (existing != null) return existing;
        if (creator.generator() != null || creator.type() != WorldType.NORMAL
            || !creator.generateStructures() || creator.biomeProvider() != null) {
            Bukkit.getLogger().log(
                Level.WARNING,
                "Phynix can''t create the world {0} yet, only normal terrain with structures",
                creator.name()
            );
            return null;
        }
        String dimension = switch (creator.environment()) {
            case NETHER -> "minecraft:the_nether";
            case THE_END -> "minecraft:the_end";
            default -> "minecraft:overworld";
        };
        return PumpkinDedicatedServer.addWorld(HeadlessPaperServer.get(), ServerCalls.createWorld(
            CreateWorldRequest.newBuilder()
                .setName(creator.name())
                .setDimension(dimension)
                .setSeed(creator.seed())
                .build()
        ));
    }

    /** Only the main thread unloads worlds. */
    private static volatile World unloading;

    public static boolean canUnload(World world) {
        return world != null && ServerCalls.canUnloadWorld(BridgeUtils.convertUuid(world.getUID())).getCanUnload();
    }

    public static void unloadWorld(World world, boolean save) {
        if (!save) {
            Bukkit.getLogger().log(
                Level.WARNING,
                "Phynix can''t unload the world {0} without saving it yet, so it is saved",
                world.getName()
            );
        }
        unloading = world;
        try {
            ServerCalls.unloadWorld(BridgeUtils.convertUuid(world.getUID()));
        } finally {
            unloading = null;
        }
        WorldSettings.detach(((CraftWorld) world).getHandle());
    }

    /** Whether a plugin is unloading it, so that Bukkit has called its event. */
    public static boolean isUnloading(World world) {
        return world.equals(unloading);
    }

    /** Takes a world out of Java's lists that the server no longer has. */
    @SuppressWarnings("unchecked")
    public static void remove(World world) {
        ServerLevel level = ((CraftWorld) world).getHandle();
        try {
            Field worlds = CraftServer.class.getDeclaredField("worlds");
            worlds.setAccessible(true);
            ((Map<String, World>) worlds.get(Bukkit.getServer())).values().remove(world);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
        level.getServer().removeLevel(level);
    }

    public static final class Get {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Object onEnter(@Advice.Origin("#m") String method) {
            return get(method);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Object value,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object answer
        ) {
            answer = value;
        }
    }

    public static final class Change {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.Origin("#m") String method, @Advice.AllArguments Object[] arguments) {
            change(method, arguments[0]);
            return true;
        }
    }

    public static final class GetTicks {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Object onEnter(@Advice.Origin("#m") String method) {
            return getTicks(method);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Object value,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object answer
        ) {
            answer = value;
        }
    }

    public static final class ChangeTicks {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Object onEnter(@Advice.Origin("#m") String method, @Advice.AllArguments Object[] arguments) {
            return changeTicks(method, arguments);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Object value,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object answer
        ) {
            answer = value;
        }
    }

    /** After Bukkit checked the number. */
    public static final class SetTickRate {
        @Advice.OnMethodExit
        public static void onExit(@Advice.AllArguments Object[] arguments) {
            changeTicks("setTickRate", arguments);
        }
    }

    public static final class IsEntityFrozen {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Object onEnter(@Advice.Argument(0) Entity entity) {
            return entity == null ? null : (Object) isFrozen(entity);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Object value,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object answer
        ) {
            answer = value;
        }
    }

    /** The server stops after the job that asked for it. */
    public static void pushShutdownToPumpkin() {
        ServerCalls.shutdownServer(EmptyRequest.getDefaultInstance());
    }

    public static final class SavePlayers {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            ServerCalls.savePlayers(EmptyRequest.getDefaultInstance());
            return true;
        }
    }

    public static final class Shutdown {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            pushShutdownToPumpkin();
            return true;
        }
    }

    public static final class CreateWorld {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            return true;
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Argument(0) WorldCreator creator,
            @Advice.Return(readOnly = false) World world
        ) {
            world = createWorld(creator);
        }
    }

    public static final class UnloadWorld {
        /** Skips the method, which then returns false. */
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.Argument(0) World world) {
            return !canUnload(world);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Argument(0) World world,
            @Advice.Argument(1) boolean save,
            @Advice.Return boolean unloaded
        ) {
            if (unloaded) unloadWorld(world, save);
        }
    }

    public static final class Stop {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.This MinecraftServer server) {
            server.hasFullyShutdown = true;
            return true;
        }
    }

    public static final class InitServer {
        /** Skips the method, which then returns false. */
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            return true;
        }
    }

    public static final class OperatorPermissions {
        @Advice.OnMethodExit
        public static void onExit(@Advice.Return(readOnly = false) LevelBasedPermissionSet permissions) {
            permissions = LevelBasedPermissionSet.forLevel(PermissionLevel.byId(info().getOpPermissionLevel()));
        }
    }
}
