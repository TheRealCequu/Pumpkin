package phynix.probe;

import java.util.LinkedHashMap;
import java.util.Map;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.title.Title;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.entity.Player;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerTeleportEvent;

/** Players, their state and what plugins do to them. */
final class PlayerProbe {
    void register(Map<String, Action> actions) {
        actions.put("players", call -> Bukkit.getOnlinePlayers());
        actions.put("player", call -> {
            Player player = call.player(0);
            Map<String, Object> state = new LinkedHashMap<>();
            state.put("name", player.getName());
            state.put("at", player.getLocation());
            state.put("health", player.getHealth());
            state.put("food", player.getFoodLevel());
            state.put("level", player.getLevel());
            state.put("gameMode", player.getGameMode());
            state.put("op", player.isOp());
            state.put("online", player.isOnline());
            state.put("displayName", player.displayName());
            state.put("locale", player.locale().toString());
            state.put("viewDistance", player.getClientViewDistance());
            return state;
        });
        actions.put("permission", call -> call.player(0).hasPermission(call.word(1)));
        actions.put("op", call -> {
            call.player(0).setOp(Boolean.parseBoolean(call.word(1)));
            return call.player(0).isOp();
        });
        actions.put("teleport", call -> call.player(0).teleport(call.location(1)));
        actions.put("game-mode", call -> {
            call.player(0).setGameMode(GameMode.valueOf(call.word(1)));
            return call.player(0).getGameMode();
        });
        actions.put("tell", call -> {
            call.player(0).sendMessage(Component.text(call.rest(1)));
            return "told";
        });
        actions.put("show", call -> {
            Player player = call.player(0);
            player.sendMessage(Component.text("a message"));
            player.sendActionBar(Component.text("an action bar"));
            player.showTitle(Title.title(Component.text("a title"), Component.text("a subtitle")));
            player.sendPlayerListHeaderAndFooter(Component.text("a header"), Component.text("a footer"));
            return "shown";
        });
        actions.put("say", call -> {
            call.player(0).chat(call.rest(1));
            return "said";
        });
        // What the player of an event is at this moment.
        actions.put("presence", call -> {
            Player player = Recorder.player(call.event());
            Map<String, Object> state = new LinkedHashMap<>();
            state.put("event", call.event().getClass().getSimpleName());
            state.put("name", player.getName());
            state.put("online", player.isOnline());
            state.put("found", Bukkit.getPlayer(player.getUniqueId()) == player);
            state.put("listed", Bukkit.getOnlinePlayers().contains(player));
            state.put("playedBefore", player.hasPlayedBefore());
            return state;
        });
        actions.put("refuse", call -> {
            ((PlayerLoginEvent) call.event()).disallow(PlayerLoginEvent.Result.KICK_OTHER, Component.text(call.rest(0)));
            return "refused";
        });
        actions.put("join-message", call -> {
            ((PlayerJoinEvent) call.event()).joinMessage(call.has(0) ? Component.text(call.rest(0)) : null);
            return "set";
        });
        actions.put("quit-message", call -> {
            ((PlayerQuitEvent) call.event()).quitMessage(call.has(0) ? Component.text(call.rest(0)) : null);
            return "set";
        });
        actions.put("chat-format", call -> {
            AsyncPlayerChatEvent event = (AsyncPlayerChatEvent) call.event();
            event.setFormat("[probe] %1$s: %2$s");
            event.setMessage(event.getMessage().toUpperCase(java.util.Locale.ROOT));
            return event.getFormat();
        });
        actions.put("chat-without", call -> {
            Player player = call.player(0);
            return ((AsyncPlayerChatEvent) call.event()).getRecipients().remove(player);
        });
        actions.put("teleport-to", call -> {
            ((PlayerTeleportEvent) call.event()).setTo(call.location(0));
            return "changed";
        });
        actions.put("kick", call -> {
            call.player(0).kick(Component.text(call.rest(1)));
            return "kicked";
        });
    }
}
