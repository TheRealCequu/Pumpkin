package org.patchbukkit.network;

import io.papermc.paper.adventure.PaperAdventure;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.network.chat.ChatType;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.OutgoingChatMessage;
import net.minecraft.network.chat.PlayerChatMessage;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.entity.player.ChatVisiblity;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.ChatDelivery;
import patchbukkit.player.PlayerCalls;
import patchbukkit.player.SendChatRequest;

/**
 * Chat messages to players. The server sends them, because it knows their signatures and has its own
 * numbers for the chat types.
 */
public final class ShadowChat {

    private static final ThreadLocal<List<ChatDelivery>> COLLECTED = new ThreadLocal<>();

    private ShadowChat() {}

    /** Runs a message of the player through the chat events of the plugins. */
    public static List<ChatDelivery> process(ServerPlayer player, String message) {
        List<ChatDelivery> deliveries = new ArrayList<>();
        COLLECTED.set(deliveries);
        try {
            player.connection.chat(message, PlayerChatMessage.unsigned(player.getUUID(), message), true);
        } finally {
            COLLECTED.remove();
        }
        return deliveries;
    }

    /** Stands in for {@code ServerPlayer.sendChatMessage}. */
    public static void send(ServerPlayer player, OutgoingChatMessage message, ChatType.Bound type, Component unsigned) {
        if (player.getChatVisibility() != ChatVisiblity.FULL) return;
        Component text = unsigned != null ? unsigned : message instanceof OutgoingChatMessage.Player signed
            ? signed.message().unsignedContent()
            : message.content();
        String chatType = type.chatType().unwrapKey().orElseThrow().identifier().getPath();
        List<ChatDelivery> collected = COLLECTED.get();
        if (collected != null) {
            ChatDelivery.Builder delivery = ChatDelivery.newBuilder()
                .setRecipient(BridgeUtils.convertUuid(player.getUUID()))
                .setChatType(chatType)
                .setSenderName(json(type.name()));
            if (text != null) delivery.setMessage(json(text));
            type.targetName().ifPresent(target -> delivery.setTargetName(json(target)));
            collected.add(delivery.build());
            return;
        }
        if (text == null) text = message.content();
        SendChatRequest.Builder request = SendChatRequest.newBuilder()
            .setUuid(BridgeUtils.convertUuid(player.getUUID()))
            .setMessage(json(text))
            .setChatType(chatType)
            .setSenderName(json(type.name()));
        type.targetName().ifPresent(target -> request.setTargetName(json(target)));
        PlayerCalls.sendChat(request.build());
    }

    private static String json(Component text) {
        return Convert.json(PaperAdventure.asAdventure(text));
    }
}
