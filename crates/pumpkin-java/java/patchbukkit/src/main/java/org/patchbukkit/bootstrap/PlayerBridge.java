package org.patchbukkit.bootstrap;

import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.namedOneOf;
import static net.bytebuddy.matcher.ElementMatchers.takesArgument;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;

import com.google.common.base.Preconditions;
import io.papermc.paper.adventure.PaperAdventure;
import io.papermc.paper.entity.TeleportFlag;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.minecraft.network.DisconnectionDetails;
import net.minecraft.network.chat.ChatType;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.OutgoingChatMessage;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.ServerCommonPacketListenerImpl;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.food.FoodData;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftHumanEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.event.player.PlayerGameModeChangeEvent;
import org.bukkit.event.player.PlayerKickEvent;
import org.bukkit.event.player.PlayerTeleportEvent.TeleportCause;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.network.PatchBukkitVirtualChannel;
import org.patchbukkit.network.ShadowChat;
import org.patchbukkit.network.ShadowPlayers;
import org.spigotmc.AsyncCatcher;
import patchbukkit.common.Vec3;
import patchbukkit.common.World;
import patchbukkit.player.ChangePlayerRequest;
import patchbukkit.player.Experience;
import patchbukkit.player.Food;
import patchbukkit.player.KickPlayerRequest;
import patchbukkit.player.PlayerAbilities;
import patchbukkit.player.PlayerCalls;
import patchbukkit.player.TeleportPlayerRequest;

/**
 * What plugins do with a player. Before a plugin reads something, the player gets the state of the
 * server. What a plugin changes happens on the server, which also tells the client and the other
 * plugins. Everything that only shows something to a client (messages, titles, sounds, boss bars,
 * scoreboards) needs no hook, its packets go out as they are.
 */
public final class PlayerBridge {

    /** The player that a plugin is kicking right now, and what for. */
    private static final ThreadLocal<Map.Entry<UUID, PlayerKickEvent.Cause>> KICKING = new ThreadLocal<>();

    /** Whether a plugin is changing a game mode right now. */
    private static final ThreadLocal<Boolean> CHANGING_GAME_MODE = ThreadLocal.withInitial(() -> false);

    private PlayerBridge() {}

    public static void patch() {
        BridgePatcher.register(CraftEntity.class, "PlayerBridge", builder -> builder
            .visit(Advice.to(Fresh.class).on(namedOneOf("getWorld", "getLocation")))
            .visit(Advice.to(TeleportAsync.class).on(named("teleportAsync")))
        );
        BridgePatcher.register(CraftHumanEntity.class, "PlayerBridge", builder -> builder
            .visit(Advice.to(Fresh.class).on(namedOneOf("getFoodLevel", "getSaturation", "getExhaustion", "isSleeping", "isBlocking")))
            .visit(Advice.to(ChangeFood.class).on(namedOneOf("setFoodLevel", "setSaturation", "setExhaustion")))
        );
        BridgePatcher.register(CraftPlayer.class, "PlayerBridge", builder -> builder
            .visit(Advice.to(Fresh.class).on(
                namedOneOf(
                    "getHealth", "getGameMode", "getPreviousGameMode", "getExp", "getLevel", "getTotalExperience",
                    "calculateTotalExperiencePoints", "getExperiencePointsNeededForNextLevel", "getAllowFlight", "isFlying",
                    "getFlySpeed", "getWalkSpeed", "isSneaking", "isSprinting", "getPing", "getClientViewDistance", "locale",
                    "getLocale", "getClientOption", "getClientBrandName", "getRespawnLocation", "isAllowingServerListings"
                )
            ))
            .visit(Advice.to(IsOp.class).on(named("isOp")))
            .visit(Advice.to(SetOp.class).on(named("setOp")))
            .visit(Advice.to(SetGameMode.class).on(named("setGameMode").and(takesArguments(GameMode.class))))
            .visit(Advice.to(ChangeAbilities.class).on(namedOneOf("setAllowFlight", "setFlying", "setFlySpeed", "setWalkSpeed")))
            .visit(Advice.to(ChangeExperience.class).on(
                namedOneOf("setExp", "setLevel", "setTotalExperience", "giveExpLevels", "setExperienceLevelAndProgress")
                    .or(named("giveExp").and(takesArguments(int.class, boolean.class)))
            ))
            .visit(Advice.to(SetSneaking.class).on(named("setSneaking")))
            .visit(Advice.to(SetSprinting.class).on(named("setSprinting")))
            .visit(Advice.to(Teleport.class).on(named("teleport0")))
        );
        BridgePatcher.register(ServerPlayer.class, "PlayerBridge", builder -> builder
            .visit(Advice.to(SendChat.class).on(named("sendChatMessage").and(takesArguments(4))))
        );
        BridgePatcher.register(ServerCommonPacketListenerImpl.class, "PlayerBridge", builder -> builder
            .visit(Advice.to(Disconnect.class).on(named("disconnect").and(takesArgument(0, DisconnectionDetails.class))))
        );
    }

    /** What a plugin kicks the player for, or {@code null} if it is not a plugin. */
    public static PlayerKickEvent.Cause kickCause(UUID player) {
        Map.Entry<UUID, PlayerKickEvent.Cause> kicking = KICKING.get();
        return kicking != null && kicking.getKey().equals(player) ? kicking.getValue() : null;
    }

    /** The server only changes it for commands and for its own menu, which says it is one. */
    public static PlayerGameModeChangeEvent.Cause gameModeCause() {
        return CHANGING_GAME_MODE.get() ? PlayerGameModeChangeEvent.Cause.PLUGIN : PlayerGameModeChangeEvent.Cause.COMMAND;
    }

    private static ChangePlayerRequest.Builder change(CraftPlayer player) {
        return ChangePlayerRequest.newBuilder().setUuid(BridgeUtils.convertUuid(player.getUniqueId()));
    }

    private static void send(CraftPlayer player, ChangePlayerRequest.Builder change) {
        if (player.isOnline()) PlayerCalls.changePlayer(change.build());
    }

    public static final class Fresh {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This CraftEntity entity) {
            if (entity instanceof CraftPlayer player) ShadowPlayers.refresh(player.getHandle());
        }
    }

    /** The body checks the arguments and changes the copy, afterwards the server gets the result. */
    public static void beginChange(CraftPlayer player) {
        ShadowPlayers.lock(player.getHandle());
        PatchBukkitVirtualChannel.quiet();
    }

    private static void endChange(CraftPlayer player) {
        PatchBukkitVirtualChannel.loud();
        ShadowPlayers.unlock(player.getHandle());
    }

    public static void endAbilities(CraftPlayer player, Throwable failed) {
        Abilities abilities = player.getHandle().getAbilities();
        ChangePlayerRequest.Builder change = change(player).setAbilities(PlayerAbilities.newBuilder()
            .setInvulnerable(abilities.invulnerable)
            .setFlying(abilities.flying)
            .setMayFly(abilities.mayfly)
            .setInstantBuild(abilities.instabuild)
            .setMayBuild(abilities.mayBuild)
            .setFlySpeed(abilities.getFlyingSpeed())
            .setWalkSpeed(abilities.getWalkingSpeed()));
        endChange(player);
        if (failed == null) send(player, change);
    }

    public static void endExperience(CraftPlayer player, Throwable failed) {
        ServerPlayer handle = player.getHandle();
        ChangePlayerRequest.Builder change = change(player).setExperience(Experience.newBuilder()
            .setLevel(handle.experienceLevel)
            .setProgress(handle.experienceProgress));
        endChange(player);
        if (failed == null) send(player, change);
    }

    public static void endFood(CraftPlayer player, Throwable failed) {
        FoodData food = player.getHandle().getFoodData();
        ChangePlayerRequest.Builder change = change(player).setFood(Food.newBuilder()
            .setLevel(food.getFoodLevel())
            .setSaturation(food.getSaturationLevel())
            .setExhaustion(food.exhaustionLevel));
        endChange(player);
        if (failed == null) send(player, change);
    }

    public static final class ChangeAbilities {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This CraftPlayer player) {
            beginChange(player);
        }

        @Advice.OnMethodExit(onThrowable = Throwable.class)
        public static void exit(@Advice.This CraftPlayer player, @Advice.Thrown Throwable failed) {
            endAbilities(player, failed);
        }
    }

    public static final class ChangeExperience {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This CraftPlayer player) {
            beginChange(player);
        }

        @Advice.OnMethodExit(onThrowable = Throwable.class)
        public static void exit(@Advice.This CraftPlayer player, @Advice.Thrown Throwable failed) {
            endExperience(player, failed);
        }
    }

    public static final class ChangeFood {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This CraftHumanEntity human) {
            if (human instanceof CraftPlayer player) beginChange(player);
        }

        @Advice.OnMethodExit(onThrowable = Throwable.class)
        public static void exit(@Advice.This CraftHumanEntity human, @Advice.Thrown Throwable failed) {
            if (human instanceof CraftPlayer player) endFood(player, failed);
        }
    }

    public static final class SetGameMode {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftPlayer player, @Advice.Argument(0) GameMode mode) {
            return setGameMode(player, mode);
        }
    }

    public static boolean setGameMode(CraftPlayer player, GameMode mode) {
        Preconditions.checkArgument(mode != null, "GameMode cannot be null");
        CHANGING_GAME_MODE.set(true);
        try {
            send(player, change(player).setGameMode(mode.getValue()));
        } finally {
            CHANGING_GAME_MODE.remove();
        }
        return true;
    }

    public static final class SetSneaking {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftPlayer player, @Advice.Argument(0) boolean sneaking) {
            return setSneaking(player, sneaking);
        }
    }

    public static boolean setSneaking(CraftPlayer player, boolean sneaking) {
        send(player, change(player).setSneaking(sneaking));
        return true;
    }

    public static final class SetSprinting {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftPlayer player, @Advice.Argument(0) boolean sprinting) {
            return setSprinting(player, sprinting);
        }
    }

    public static boolean setSprinting(CraftPlayer player, boolean sprinting) {
        send(player, change(player).setSprinting(sprinting));
        return true;
    }

    public static final class IsOp {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftPlayer player, @Advice.Return(readOnly = false) boolean op) {
            op = ShadowPlayers.isOperator(player.getHandle());
        }
    }

    public static final class SetOp {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftPlayer player, @Advice.Argument(0) boolean op) {
            return setOp(player, op);
        }
    }

    public static boolean setOp(CraftPlayer player, boolean op) {
        if (op != player.isOp()) {
            send(player, change(player).setOp(op));
            ShadowPlayers.refresh(player.getHandle());
        }
        return true;
    }

    public static final class Teleport {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter() {
            return true;
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftPlayer player,
            @Advice.Argument(0) Location location,
            @Advice.Argument(1) TeleportCause cause,
            @Advice.Return(readOnly = false) boolean teleported
        ) {
            teleported = teleport(player, location, cause);
        }
    }

    public static boolean teleport(CraftPlayer player, Location location, TeleportCause cause) {
        AsyncCatcher.catchOp("player teleport");
        if (!player.isOnline()) return false;
        return PlayerCalls.teleportPlayer(TeleportPlayerRequest.newBuilder()
            .setUuid(BridgeUtils.convertUuid(player.getUniqueId()))
            .setLocation(patchbukkit.common.Location.newBuilder()
                .setWorld(World.newBuilder().setUuid(BridgeUtils.convertUuid(location.getWorld().getUID())))
                .setPosition(Vec3.newBuilder().setX(location.getX()).setY(location.getY()).setZ(location.getZ()))
                .setYaw(location.getYaw())
                .setPitch(location.getPitch()))
            .setCause(cause.name())
            .build()).getTeleported();
    }

    public static final class TeleportAsync {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return entity instanceof CraftPlayer;
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Argument(0) Location location,
            @Advice.Argument(1) TeleportCause cause,
            @Advice.Argument(2) TeleportFlag[] flags,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) CompletableFuture<Boolean> teleported
        ) {
            if (entity instanceof CraftPlayer player) teleported = teleportAsync(player, location, cause, flags);
        }
    }

    /** The server loads the chunk without stopping the world, so there is nothing to wait for before. */
    public static CompletableFuture<Boolean> teleportAsync(CraftPlayer player, Location location, TeleportCause cause, TeleportFlag[] flags) {
        Preconditions.checkArgument(location != null, "location cannot be null");
        Preconditions.checkArgument(location.getWorld() != null, "Target world cannot be null");
        location.checkFinite();
        Location target = location.clone();
        CompletableFuture<Boolean> done = new CompletableFuture<>();
        HeadlessPaperServer.get().processQueue.add(() -> {
            try {
                done.complete(player.teleport(target, cause, flags));
            } catch (Throwable t) {
                done.completeExceptionally(t);
            }
        });
        return done;
    }

    public static final class SendChat {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This ServerPlayer player,
            @Advice.Argument(0) OutgoingChatMessage message,
            @Advice.Argument(2) ChatType.Bound type,
            @Advice.Argument(3) Component unsigned
        ) {
            ShadowChat.send(player, message, type, unsigned);
            return true;
        }
    }

    public static final class Disconnect {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This ServerCommonPacketListenerImpl listener, @Advice.Argument(0) DisconnectionDetails details) {
            return kick(listener, details);
        }
    }

    /** @return false if the body has to do it. It takes other threads to the main thread. */
    public static boolean kick(ServerCommonPacketListenerImpl listener, DisconnectionDetails details) {
        if (!Bukkit.isPrimaryThread() || !(listener instanceof ServerGamePacketListenerImpl connection)) return false;
        CraftPlayer player = connection.player.getBukkitEntity();
        // Nobody can kick a player who is still logging in, the login event refuses them.
        if (!player.isOnline()) return true;
        PlayerKickEvent.Cause cause = details.disconnectionReason()
            .flatMap(reason -> reason.game())
            .orElse(PlayerKickEvent.Cause.UNKNOWN);
        Map.Entry<UUID, PlayerKickEvent.Cause> outer = KICKING.get();
        KICKING.set(Map.entry(player.getUniqueId(), cause));
        try {
            PlayerCalls.kickPlayer(KickPlayerRequest.newBuilder()
                .setUuid(BridgeUtils.convertUuid(player.getUniqueId()))
                .setMessage(Convert.json(PaperAdventure.asAdventure(details.reason())))
                .build());
        } finally {
            KICKING.set(outer);
        }
        return true;
    }
}
