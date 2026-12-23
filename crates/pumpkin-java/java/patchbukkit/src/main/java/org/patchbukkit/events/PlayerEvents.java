package org.patchbukkit.events;

import com.google.common.net.InetAddresses;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent.Result;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.Event;

/** Events of players. src/events/player.rs is the other half. */
final class PlayerEvents {

    private PlayerEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case ASYNC_PLAYER_PRE_LOGIN -> asyncPreLogin(event.getAsyncPlayerPreLogin(), event.getCancelled());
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
}
