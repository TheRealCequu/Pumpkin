package phynix.probe;

import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.entity.Player;
import org.bukkit.permissions.PermissionAttachment;

/** Players, their state and what plugins do to them. */
final class PlayerProbe {
    private final Probe probe;
    private final Map<String, PermissionAttachment> granted = new HashMap<>();

    PlayerProbe(Probe probe) {
        this.probe = probe;
    }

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
        // PLAYER and permissions, which come on top of those of other plugins.
        actions.put("grant", call -> {
            var attachment = granted.computeIfAbsent(call.player(0).getName(), name -> call.player(0).addAttachment(probe));
            for (int index = 1; call.has(index); index++) {
                attachment.setPermission(call.word(index), true);
            }
            call.player(0).updateCommands();
            return "granted";
        });
        actions.put("deny", call -> {
            granted.computeIfAbsent(call.player(0).getName(), name -> call.player(0).addAttachment(probe))
                .setPermission(call.word(1), false);
            return "denied";
        });
        actions.put("ungrant", call -> {
            granted.remove(call.player(0).getName()).remove();
            call.player(0).updateCommands();
            return "gone";
        });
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
        actions.put("kick", call -> {
            call.player(0).kick(Component.text(call.rest(1)));
            return "kicked";
        });
    }
}
