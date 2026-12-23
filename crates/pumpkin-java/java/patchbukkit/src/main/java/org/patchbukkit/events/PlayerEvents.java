package org.patchbukkit.events;

import com.google.common.net.InetAddresses;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.HashSet;
import java.util.List;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import net.minecraft.network.Connection;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent.Result;
import org.bukkit.event.player.PlayerChangedWorldEvent;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerExpChangeEvent;
import org.bukkit.event.player.PlayerGameModeChangeEvent;
import org.bukkit.event.player.PlayerItemHeldEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerKickEvent;
import org.bukkit.event.player.PlayerLevelChangeEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.player.PlayerToggleFlightEvent;
import org.bukkit.event.player.PlayerToggleSneakEvent;
import org.bukkit.event.player.PlayerToggleSprintEvent;
import org.bukkit.event.player.PlayerVelocityEvent;
import org.bukkit.util.Vector;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import org.patchbukkit.bootstrap.PlayerBridge;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.network.ShadowChat;
import org.patchbukkit.network.ShadowPlayers;
import patchbukkit.events.ChatDelivery;
import patchbukkit.events.Event;

/** Events of players. src/events/player.rs is the other half. */
final class PlayerEvents {

    private PlayerEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case ASYNC_PLAYER_PRE_LOGIN -> asyncPreLogin(event.getAsyncPlayerPreLogin(), event.getCancelled());
            case PLAYER_LOGIN -> login(event.getPlayerLogin(), event.getCancelled());
            case PLAYER_JOIN -> join(event.getPlayerJoin());
            case PLAYER_LEAVE -> quit(event.getPlayerLeave());
            case PLAYER_KICK -> kick(event.getPlayerKick());
            case PLAYER_CHAT -> chat(event.getPlayerChat(), event.getCancelled());
            case PLAYER_TELEPORT -> teleport(event.getPlayerTeleport());
            case PLAYER_CHANGED_WORLD -> changedWorld(event.getPlayerChangedWorld());
            case PLAYER_RESPAWN -> respawn(event.getPlayerRespawn());
            case PLAYER_COMMAND_PREPROCESS -> commandPreprocess(event.getPlayerCommandPreprocess());
            case PLAYER_TOGGLE_SNEAK -> {
                var data = event.getPlayerToggleSneak();
                yield new Fired(new PlayerToggleSneakEvent(Convert.player(data.getPlayerUuid()), data.getIsSneaking()));
            }
            case PLAYER_TOGGLE_SPRINT -> {
                var data = event.getPlayerToggleSprint();
                yield new Fired(new PlayerToggleSprintEvent(Convert.player(data.getPlayerUuid()), data.getIsSprinting()));
            }
            case PLAYER_TOGGLE_FLIGHT -> {
                var data = event.getPlayerToggleFlight();
                yield new Fired(new PlayerToggleFlightEvent(Convert.player(data.getPlayerUuid()), data.getIsFlying()));
            }
            case PLAYER_GAMEMODE_CHANGE -> {
                var data = event.getPlayerGamemodeChange();
                yield new Fired(new PlayerGameModeChangeEvent(
                    Convert.player(data.getPlayerUuid()), GameMode.getByValue(data.getNewGamemode()),
                    PlayerBridge.gameModeCause(), null));
            }
            case PLAYER_ITEM_HELD -> {
                var data = event.getPlayerItemHeld();
                yield new Fired(new PlayerItemHeldEvent(
                    Convert.player(data.getPlayerUuid()), data.getPreviousSlot(), data.getNewSlot()));
            }
            case PLAYER_LEVEL_CHANGE -> {
                var data = event.getPlayerLevelChange();
                yield new Fired(new PlayerLevelChangeEvent(
                    Convert.player(data.getPlayerUuid()), data.getOldLevel(), data.getNewLevel()));
            }
            case PLAYER_EXP_CHANGE -> expChange(event.getPlayerExpChange());
            case PLAYER_VELOCITY -> velocity(event.getPlayerVelocity());
            default -> null;
        };
    }

    private static Fired asyncPreLogin(patchbukkit.events.AsyncPlayerPreLoginEvent data, boolean refused) {
        AsyncPlayerPreLoginEvent event = new AsyncPlayerPreLoginEvent(
            data.getPlayerName(),
            InetAddresses.forString(data.getIpAddress()),
            BridgeUtils.convertUuid(data.getPlayerUuid())
        );
        if (refused) event.disallow(Result.KICK_OTHER, Convert.text(data.getKickMessage()));
        return new Fired(event, answer -> {
            boolean kicked = event.getLoginResult() != Result.ALLOWED;
            answer.setCancelled(kicked);
            if (kicked) {
                answer.setAsyncPlayerPreLogin(data.toBuilder().setKickMessage(Convert.json(event.kickMessage())));
            }
        });
    }

    private static Fired login(patchbukkit.events.PlayerLoginEvent data, boolean refused) {
        UUID id = BridgeUtils.convertUuid(data.getPlayerUuid());
        CraftPlayer player = ShadowPlayers.logIn(id);
        Connection connection = player.getHandle().connection.connection;
        InetAddress address = ((InetSocketAddress) connection.getRemoteAddress()).getAddress();
        String hostname = connection.virtualHost == null
            ? ""
            : connection.virtualHost.getHostString() + ":" + connection.virtualHost.getPort();
        PlayerLoginEvent event = new PlayerLoginEvent(player, hostname, address, address);
        if (refused) event.disallow(PlayerLoginEvent.Result.KICK_OTHER, Convert.text(data.getKickMessage()));
        return new Fired(event, answer -> {
            boolean kicked = event.getResult() != PlayerLoginEvent.Result.ALLOWED;
            answer.setCancelled(kicked);
            if (kicked) {
                ShadowPlayers.refuse(id);
                answer.setPlayerLogin(data.toBuilder().setKickMessage(Convert.json(event.kickMessage())));
            }
        });
    }

    private static Fired join(patchbukkit.events.PlayerJoinEvent data) {
        CraftPlayer player = ShadowPlayers.join(BridgeUtils.convertUuid(data.getPlayerUuid()));
        Component before = Convert.text(data.getJoinMessage());
        PlayerJoinEvent event = new PlayerJoinEvent(player, before);
        return new Fired(event, answer -> {
            Component message = event.joinMessage();
            if (isEmpty(message)) {
                answer.setPlayerJoin(data.toBuilder().setClearJoinMessage(true));
            } else if (!message.equals(before)) {
                answer.setPlayerJoin(data.toBuilder().setJoinMessage(Convert.json(message)));
            }
        });
    }

    private static Fired quit(patchbukkit.events.PlayerLeaveEvent data) {
        UUID id = BridgeUtils.convertUuid(data.getPlayerUuid());
        Component before = Convert.text(data.getLeaveMessage());
        PlayerQuitEvent event = new PlayerQuitEvent(
            Convert.player(data.getPlayerUuid()),
            before,
            data.getKicked() ? PlayerQuitEvent.QuitReason.KICKED : PlayerQuitEvent.QuitReason.DISCONNECTED
        );
        return new Fired(event, answer -> {
            ShadowPlayers.leave(id);
            Component message = event.quitMessage();
            if (isEmpty(message)) {
                answer.setPlayerLeave(data.toBuilder().setClearLeaveMessage(true));
            } else if (!message.equals(before)) {
                answer.setPlayerLeave(data.toBuilder().setLeaveMessage(Convert.json(message)));
            }
        });
    }

    private static boolean isEmpty(Component message) {
        return message == null || message.equals(Component.empty());
    }

    private static Fired kick(patchbukkit.events.PlayerKickEvent data) {
        PlayerKickEvent.Cause cause = PlayerBridge.kickCause(BridgeUtils.convertUuid(data.getPlayerUuid()));
        if (cause == null) cause = data.getTimeout() ? PlayerKickEvent.Cause.TIMEOUT : PlayerKickEvent.Cause.UNKNOWN;
        Component reason = Convert.text(data.getReason());
        Component leaveMessage = Convert.text(data.getLeaveMessage());
        PlayerKickEvent event = new PlayerKickEvent(Convert.player(data.getPlayerUuid()), reason, leaveMessage, cause);
        return new Fired(event, answer -> {
            var changed = data.toBuilder();
            if (!event.reason().equals(reason)) changed.setReason(Convert.json(event.reason()));
            if (!event.leaveMessage().equals(leaveMessage)) changed.setLeaveMessage(Convert.json(event.leaveMessage()));
            answer.setPlayerKick(changed);
        });
    }

    /** Runs all chat events, each with what the one before left of the message. */
    private static Fired chat(patchbukkit.events.PlayerChatEvent data, boolean cancelled) {
        if (cancelled) return new Fired(null);
        CraftPlayer player = (CraftPlayer) Convert.player(data.getPlayerUuid());
        if (player.isConversing()) {
            HeadlessPaperServer.get().processQueue.add(() -> player.acceptConversationInput(data.getMessage()));
            return new Fired(null, answer -> answer.setCancelled(true));
        }
        List<ChatDelivery> deliveries = ShadowChat.process(player.getHandle(), data.getMessage());
        return new Fired(null, answer -> answer
            .setCancelled(deliveries.isEmpty())
            .setPlayerChat(data.toBuilder().setHandled(true).addAllDeliveries(deliveries)));
    }

    private static Fired teleport(patchbukkit.events.PlayerTeleportEvent data) {
        Location from = new Location(
            Convert.world(data.getFromWorldUuid()),
            data.getFromX(), data.getFromY(), data.getFromZ(), data.getFromYaw(), data.getFromPitch());
        Location to = new Location(
            Convert.world(data.getToWorldUuid()),
            data.getToX(), data.getToY(), data.getToZ(), data.getToYaw(), data.getToPitch());
        PlayerTeleportEvent event = new PlayerTeleportEvent(
            Convert.player(data.getPlayerUuid()), from, to, PlayerTeleportEvent.TeleportCause.valueOf(data.getCause()));
        return new Fired(event, answer -> {
            Location target = event.getTo();
            answer.setPlayerTeleport(data.toBuilder()
                .setToX(target.getX())
                .setToY(target.getY())
                .setToZ(target.getZ())
                .setToYaw(target.getYaw())
                .setToPitch(target.getPitch())
                .setToWorldUuid(BridgeUtils.convertUuid(target.getWorld().getUID())));
        });
    }

    private static Fired changedWorld(patchbukkit.events.PlayerChangedWorldEvent data) {
        return new Fired(new PlayerChangedWorldEvent(Convert.player(data.getPlayerUuid()), Convert.world(data.getFromWorldUuid())));
    }

    private static Fired respawn(patchbukkit.events.PlayerRespawnEvent data) {
        Location place = new Location(
            Convert.world(data.getRespawnedWorldUuid()),
            data.getPosX(), data.getPosY(), data.getPosZ(), data.getYaw(), data.getPitch());
        PlayerRespawnEvent event = new PlayerRespawnEvent(
            Convert.player(data.getPlayerUuid()),
            place,
            data.getBed(),
            data.getAnchor(),
            data.getMissingBlock(),
            data.getAlive() ? PlayerRespawnEvent.RespawnReason.END_PORTAL : PlayerRespawnEvent.RespawnReason.DEATH
        );
        return new Fired(event, answer -> {
            Location target = event.getRespawnLocation();
            answer.setPlayerRespawn(data.toBuilder()
                .setPosX(target.getX())
                .setPosY(target.getY())
                .setPosZ(target.getZ())
                .setYaw(target.getYaw())
                .setPitch(target.getPitch())
                .setRespawnedWorldUuid(BridgeUtils.convertUuid(target.getWorld().getUID())));
        });
    }

    private static Fired commandPreprocess(patchbukkit.events.PlayerCommandPreprocessEvent data) {
        PlayerCommandPreprocessEvent event = new PlayerCommandPreprocessEvent(
            Convert.player(data.getPlayerUuid()), "/" + data.getCommand(), new HashSet<>(Bukkit.getOnlinePlayers()));
        return new Fired(event, answer -> answer.setPlayerCommandPreprocess(data.toBuilder().setCommand(event.getMessage().substring(1))));
    }

    private static Fired expChange(patchbukkit.events.PlayerExpChangeEvent data) {
        PlayerExpChangeEvent event = new PlayerExpChangeEvent(Convert.player(data.getPlayerUuid()), data.getAmount());
        return new Fired(event, answer -> answer.setPlayerExpChange(data.toBuilder().setAmount(event.getAmount())));
    }

    private static Fired velocity(patchbukkit.events.PlayerVelocityEvent data) {
        PlayerVelocityEvent event = new PlayerVelocityEvent(
            Convert.player(data.getPlayerUuid()), new Vector(data.getVelocityX(), data.getVelocityY(), data.getVelocityZ()));
        return new Fired(event, answer -> answer.setPlayerVelocity(data.toBuilder()
            .setVelocityX(event.getVelocity().getX())
            .setVelocityY(event.getVelocity().getY())
            .setVelocityZ(event.getVelocity().getZ())));
    }
}
