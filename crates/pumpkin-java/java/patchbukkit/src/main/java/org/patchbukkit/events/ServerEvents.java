package org.patchbukkit.events;

import com.destroystokyo.paper.event.server.AsyncTabCompleteEvent;
import com.destroystokyo.paper.event.server.PaperServerListPingEvent;
import com.destroystokyo.paper.event.server.PaperServerListPingEvent.ListedPlayerInfo;
import com.destroystokyo.paper.network.PaperNetworkClient;
import com.destroystokyo.paper.network.StatusClient;
import com.destroystokyo.paper.profile.CraftPlayerProfile;
import com.google.common.net.InetAddresses;
import com.mojang.authlib.GameProfile;
import io.netty.channel.embedded.EmbeddedChannel;
import io.papermc.paper.connection.PaperPlayerConfigurationConnection;
import io.papermc.paper.event.connection.configuration.AsyncPlayerConnectionConfigureEvent;
import io.papermc.paper.event.player.PlayerServerFullCheckEvent;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.Base64;
import net.kyori.adventure.text.Component;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ParticleStatus;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerConfigurationPacketListenerImpl;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.player.ChatVisiblity;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.util.CraftIconCache;
import org.bukkit.entity.Player;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerCommandSendEvent;
import org.bukkit.event.server.ServerCommandEvent;
import org.patchbukkit.bootstrap.CommandBridge;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.Completion;
import patchbukkit.events.Event;
import patchbukkit.events.ListedPlayer;
import patchbukkit.events.PlayerConfigureEvent;
import patchbukkit.events.ServerListPingEvent;

/** Events of the server and its commands. src/events/server.rs is the other half. */
final class ServerEvents {

    private static final String ICON_PREFIX = "data:image/png;base64,";

    private ServerEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case SERVER_COMMAND -> serverCommand(event.getServerCommand());
            case PLAYER_COMMAND_PREPROCESS -> commandPreprocess(event.getPlayerCommandPreprocess());
            case PLAYER_COMMAND_SEND -> commandSend(event.getPlayerCommandSend());
            case ASYNC_TAB_COMPLETE -> tabComplete(event.getAsyncTabComplete());
            case PLAYER_SERVER_FULL_CHECK -> fullCheck(event.getPlayerServerFullCheck(), event.getCancelled());
            case PLAYER_CONFIGURE -> configure(event.getPlayerConfigure());
            case SERVER_LIST_PING -> listPing(event.getServerListPing());
            default -> null;
        };
    }

    private static Fired serverCommand(patchbukkit.events.ServerCommandEvent data) {
        ServerCommandEvent event = new ServerCommandEvent(
            data.hasBlock() ? CommandBridge.blockSender(Convert.location(data.getBlock())) : Bukkit.getConsoleSender(),
            data.getCommand()
        );
        return new Fired(event, answer -> answer.setServerCommand(data.toBuilder().setCommand(event.getCommand())));
    }

    private static Fired commandPreprocess(patchbukkit.events.PlayerCommandPreprocessEvent data) {
        PlayerCommandPreprocessEvent event =
            new PlayerCommandPreprocessEvent(Convert.player(data.getPlayerUuid()), data.getCommand());
        return new Fired(event, answer ->
            answer.setPlayerCommandPreprocess(data.toBuilder().setCommand(event.getMessage())));
    }

    private static Fired commandSend(patchbukkit.events.PlayerCommandSendEvent data) {
        PlayerCommandSendEvent event =
            new PlayerCommandSendEvent(Convert.player(data.getPlayerUuid()), new ArrayList<>(data.getCommandsList()));
        return new Fired(event, answer ->
            answer.setPlayerCommandSend(data.toBuilder().clearCommands().addAllCommands(event.getCommands())));
    }

    private static Fired tabComplete(patchbukkit.events.AsyncTabCompleteEvent data) {
        AsyncTabCompleteEvent event =
            new AsyncTabCompleteEvent(Convert.player(data.getPlayerUuid()), data.getBuffer(), true, null);
        return new Fired(event, answer -> {
            var completions = data.toBuilder().clearCompletions().setHandled(event.isHandled());
            for (AsyncTabCompleteEvent.Completion completion : event.completions()) {
                Component tooltip = completion.tooltip();
                completions.addCompletions(Completion.newBuilder()
                    .setText(completion.suggestion())
                    .setTooltip(tooltip == null ? "" : Convert.json(tooltip)));
            }
            answer.setAsyncTabComplete(completions);
        });
    }

    private static Fired fullCheck(patchbukkit.events.PlayerServerFullCheckEvent data, boolean isFull) {
        PlayerServerFullCheckEvent event = new PlayerServerFullCheckEvent(
            new CraftPlayerProfile(new GameProfile(BridgeUtils.convertUuid(data.getPlayerUuid()), data.getPlayerName())),
            Convert.text(data.getKickMessage()),
            isFull
        );
        return new Fired(event, answer -> answer
            .setCancelled(!event.isAllowed())
            .setPlayerServerFullCheck(data.toBuilder().setKickMessage(Convert.json(event.kickMessage()))));
    }

    private static Fired configure(PlayerConfigureEvent data) {
        Connection connection = new Connection(PacketFlow.SERVERBOUND);
        connection.channel = new EmbeddedChannel();
        connection.address = address(data.getClientAddress(), data.getClientPort());
        connection.virtualHost = PaperNetworkClient.prepareVirtualHost(data.getHost(), data.getPort());
        CommonListenerCookie initial = CommonListenerCookie.createInitial(
            new GameProfile(BridgeUtils.convertUuid(data.getPlayerUuid()), data.getPlayerName()), false
        );
        Configuring player = new Configuring(
            new ServerConfigurationPacketListenerImpl(HeadlessPaperServer.get(), connection, initial), data
        );
        return new Fired(new AsyncPlayerConnectionConfigureEvent(player), answer -> {
            if (player.kickMessage != null) {
                answer.setPlayerConfigure(data.toBuilder().setKickMessage(Convert.json(player.kickMessage)));
            }
        });
    }

    /** A client that is about to enter the game. What plugins send it here gets lost. */
    private static final class Configuring extends PaperPlayerConfigurationConnection {

        private final ClientInformation settings;
        private volatile Component kickMessage;

        Configuring(ServerConfigurationPacketListenerImpl listener, PlayerConfigureEvent data) {
            super(listener);
            this.settings = new ClientInformation(
                data.getLocale(),
                data.getViewDistance(),
                ChatVisiblity.values()[data.getChatVisibility()],
                data.getChatColors(),
                data.getSkinParts(),
                data.getIsRightHanded() ? HumanoidArm.RIGHT : HumanoidArm.LEFT,
                data.getTextFiltering(),
                data.getAllowsListing(),
                ParticleStatus.ALL
            );
        }

        @Override
        public ClientInformation getClientInformation() {
            return this.settings;
        }

        @Override
        public void disconnect(Component reason) {
            this.kickMessage = reason;
        }

        @Override
        public boolean isConnected() {
            return this.kickMessage == null;
        }
    }

    private static Fired listPing(ServerListPingEvent data) {
        InetSocketAddress address = address(data.getClientAddress(), data.getClientPort());
        InetSocketAddress host = PaperNetworkClient.prepareVirtualHost(data.getHost(), data.getPort());
        StatusClient client = new StatusClient() {
            @Override
            public InetSocketAddress getSocketAddress() {
                return address;
            }

            @Override
            public InetSocketAddress getAddress() {
                return address;
            }

            @Override
            public int getProtocolVersion() {
                return data.getClientProtocol();
            }

            @Override
            public InetSocketAddress getVirtualHost() {
                return host;
            }
        };
        CraftIconCache icon = data.getFavicon().startsWith(ICON_PREFIX)
            ? new CraftIconCache(Base64.getDecoder().decode(data.getFavicon().substring(ICON_PREFIX.length())))
            : null;
        Ping event = new Ping(client, data, icon);
        for (ListedPlayer player : data.getSampleList()) {
            event.getListedPlayers().add(new ListedPlayerInfo(player.getName(), BridgeUtils.convertUuid(player.getId())));
        }
        return new Fired(event, answer -> {
            ServerListPingEvent.Builder changed = data.toBuilder()
                .setMotd(Convert.json(event.motd()))
                .setMaxPlayers(Math.max(0, event.getMaxPlayers()))
                .setNumPlayers(Math.max(0, event.getNumPlayers()))
                .setVersion(event.getVersion())
                .setProtocol(event.getProtocolVersion())
                .setHidesPlayers(event.shouldHidePlayers())
                .clearFavicon()
                .clearSample();
            if (event.getServerIcon() != null && !event.getServerIcon().isEmpty()) {
                changed.setFavicon(event.getServerIcon().getData());
            }
            for (ListedPlayerInfo player : event.getListedPlayers()) {
                changed.addSample(ListedPlayer.newBuilder()
                    .setId(BridgeUtils.convertUuid(player.id()))
                    .setName(player.name()));
            }
            answer.setServerListPing(changed);
        });
    }

    private static final class Ping extends PaperServerListPingEvent {

        Ping(StatusClient client, ServerListPingEvent data, CraftIconCache icon) {
            super(client, Convert.text(data.getMotd()), data.getNumPlayers(), data.getMaxPlayers(),
                data.getVersion(), data.getProtocol(), icon, "");
        }

        @Override
        protected Object[] getOnlinePlayers() {
            return Bukkit.getOnlinePlayers().toArray();
        }

        @Override
        protected Player getBukkitPlayer(Object player) {
            return (Player) player;
        }
    }

    private static InetSocketAddress address(String address, int port) {
        return new InetSocketAddress(InetAddresses.forString(address), port);
    }
}
