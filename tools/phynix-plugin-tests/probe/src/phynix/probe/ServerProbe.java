package phynix.probe;

import com.destroystokyo.paper.event.server.PaperServerListPingEvent;
import io.papermc.paper.event.connection.configuration.AsyncPlayerConnectionConfigureEvent;
import io.papermc.paper.event.player.PlayerServerFullCheckEvent;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import net.kyori.adventure.text.Component;
import org.bukkit.BanList;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.OfflinePlayer;
import org.bukkit.ban.IpBanList;
import org.bukkit.ban.ProfileBanList;

/** The lists and settings of the server, and the events before somebody plays. */
final class ServerProbe {
    void register(Map<String, Action> actions) {
        actions.put("lists", call -> {
            ProfileBanList bans = Bukkit.getBanList(BanList.Type.PROFILE);
            IpBanList addresses = Bukkit.getBanList(BanList.Type.IP);
            Map<String, Object> lists = new TreeMap<>();
            lists.put("operators", names(Bukkit.getOperators()));
            lists.put("whitelist", names(Bukkit.getWhitelistedPlayers()));
            lists.put("bans", bans.getEntries().stream()
                .map(ban -> ((com.destroystokyo.paper.profile.PlayerProfile) ban.getBanTarget()).getName() + ": " + ban.getReason())
                .sorted().toList());
            lists.put("addresses", addresses.getEntries().stream()
                .map(ban -> ((java.net.InetAddress) ban.getBanTarget()).getHostAddress() + ": " + ban.getReason())
                .sorted().toList());
            return lists;
        });
        // LIST NAME true|false
        actions.put("change-list", call -> {
            boolean add = Boolean.parseBoolean(call.word(2));
            OfflinePlayer player = call.word(0).equals("addresses") ? null : Bukkit.getOfflinePlayer(call.word(1));
            switch (call.word(0)) {
                case "operators" -> player.setOp(add);
                case "whitelist" -> player.setWhitelisted(add);
                case "bans" -> {
                    ProfileBanList bans = Bukkit.getBanList(BanList.Type.PROFILE);
                    if (add) {
                        bans.addBan(player.getPlayerProfile(), "of the probe", (java.util.Date) null, "Probe");
                    } else {
                        bans.pardon(player.getPlayerProfile());
                    }
                }
                default -> {
                    if (add) {
                        Bukkit.banIP(java.net.InetAddress.getByName(call.word(1)));
                    } else {
                        Bukkit.unbanIP(java.net.InetAddress.getByName(call.word(1)));
                    }
                }
            }
            return player == null ? null : player.getUniqueId();
        });
        actions.put("settings", call -> settings());
        actions.put("change-settings", call -> {
            Bukkit.motd(Component.text(call.word(0)));
            Bukkit.setMaxPlayers(call.number(1));
            Bukkit.setWhitelist(Boolean.parseBoolean(call.word(2)));
            Bukkit.setDefaultGameMode(GameMode.valueOf(call.word(3)));
            Bukkit.setIdleTimeout(call.number(4));
            Bukkit.getServerTickManager().setTickRate(call.number(5));
            Bukkit.getServerTickManager().setFrozen(Boolean.parseBoolean(call.word(6)));
            return settings();
        });
        actions.put("broadcast", call -> Bukkit.broadcast(Component.text(call.rest(0))));
        // In the event: what the client asked, and an answer with this text.
        actions.put("answer-ping", call -> {
            var event = (PaperServerListPingEvent) call.event();
            Map<String, Object> asked = Map.of(
                "host", String.valueOf(event.getClient().getVirtualHost()),
                "address", event.getAddress().getHostAddress(),
                "protocol", event.getClient().getProtocolVersion(),
                "max", event.getMaxPlayers()
            );
            event.motd(Component.text(call.word(0)));
            event.setMaxPlayers(77);
            event.setVersion("probe");
            event.getListedPlayers().add(new PaperServerListPingEvent.ListedPlayerInfo("Nobody", new java.util.UUID(1, 2)));
            return asked;
        });
        actions.put("let-in", call -> {
            var event = (PlayerServerFullCheckEvent) call.event();
            boolean allowed = event.isAllowed();
            if (event.getPlayerProfile().getName().startsWith(call.word(0))) {
                event.allow(true);
            } else {
                event.deny(Component.text("not you"));
            }
            return event.getPlayerProfile().getName() + " " + allowed;
        });
        actions.put("configure", call -> {
            var connection = ((AsyncPlayerConnectionConfigureEvent) call.event()).getConnection();
            String name = connection.getProfile().getName();
            if (name.startsWith(call.word(0))) {
                connection.disconnect(Component.text("no entry"));
            }
            return Map.of(
                "name", name,
                "locale", connection.getClientOption(com.destroystokyo.paper.ClientOption.LOCALE),
                "address", connection.getClientAddress().getAddress().getHostAddress(),
                "main thread", Bukkit.isPrimaryThread()
            );
        });
    }

    private static Map<String, Object> settings() {
        Map<String, Object> settings = new TreeMap<>();
        settings.put("motd", Journal.text(Bukkit.motd()));
        settings.put("max", Bukkit.getMaxPlayers());
        settings.put("whitelist", Bukkit.hasWhitelist());
        settings.put("game mode", Bukkit.getDefaultGameMode().name());
        settings.put("idle", Bukkit.getIdleTimeout());
        settings.put("tick rate", Bukkit.getServerTickManager().getTickRate());
        settings.put("frozen", Bukkit.getServerTickManager().isFrozen());
        return settings;
    }

    private static List<String> names(Collection<OfflinePlayer> players) {
        return players.stream().map(player -> String.valueOf(player.getName())).sorted().toList();
    }
}
