package org.patchbukkit.bootstrap;

import com.destroystokyo.paper.event.brigadier.AsyncPlayerSendCommandsEvent;
import com.google.protobuf.ByteString;
import com.google.protobuf.InvalidProtocolBufferException;
import com.mojang.brigadier.StringReader;
import com.mojang.brigadier.suggestion.Suggestions;
import com.mojang.brigadier.tree.ArgumentCommandNode;
import com.mojang.brigadier.tree.CommandNode;
import com.mojang.brigadier.tree.RootCommandNode;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import io.papermc.paper.command.brigadier.CommandSourceStackSuggestionContext;
import io.papermc.paper.command.brigadier.MessageComponentSerializer;
import io.papermc.paper.plugin.configuration.PluginMeta;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.VarHandle;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.SuggestionBox;
import net.minecraft.commands.arguments.SerializableArgument;
import net.minecraft.commands.arguments.SerializableArgumentTypes;
import net.minecraft.commands.suggestions.SuggestionContext;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.server.level.ServerPlayer;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.entity.CraftHumanEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.entity.Player;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.plugin.Plugin;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.bridge.NativeCall;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.world.ShadowBlockEntities;
import patchbukkit.command.CommandCalls;
import patchbukkit.command.CommandResult;
import patchbukkit.command.CommandTree;
import patchbukkit.command.PermissionRequest;
import patchbukkit.command.PluginList;
import patchbukkit.command.Suggestion;
import patchbukkit.command.SuggestionList;
import patchbukkit.command.SuggestionRequest;

/** What a player may see of the commands, and how a line can go on. src/commands/mod.rs calls it. */
public final class CommandTreeBridge {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static final VarHandle PERMISSIBLE;

    static {
        try {
            PERMISSIBLE = MethodHandles.privateLookupIn(CraftHumanEntity.class, MethodHandles.lookup())
                .findVarHandle(CraftHumanEntity.class, "perm", PermissibleBase.class);
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private CommandTreeBridge() {}

    /** The commands of the plugins for one player, in the way of Commands.sendCommands. */
    public static byte[] tree(byte[] message) throws InvalidProtocolBufferException {
        NativeCall.changed();
        ServerPlayer player = ((CraftPlayer) Convert.player(patchbukkit.common.UUID.parseFrom(message))).getHandle();
        // They get their commands again when they become an operator, which changes the defaults of Bukkit.
        player.getBukkitEntity().recalculatePermissions();
        RootCommandNode<SuggestionContext> root = CommandBridge.commands().suggestionBox().buildUsableCommandRoot(player);
        Map<String, CommandNode<SuggestionContext>> before = new HashMap<>();
        for (CommandNode<SuggestionContext> node : root.getChildren()) before.put(node.getName(), node);

        // Java fires it a second time if the first time was on another thread.
        new AsyncPlayerSendCommandsEvent<>(player.getBukkitEntity(), root, false).callEvent();

        CommandTree.Builder tree = CommandTree.newBuilder();
        for (String name : before.keySet()) {
            if (root.getChild(name) == null) tree.addHidden(name);
        }
        List<CommandNode<SuggestionContext>> ours = new ArrayList<>();
        for (CommandNode<SuggestionContext> node : root.getChildren()) {
            // A plugin can put its own node in the place of one of the server.
            if (before.get(node.getName()) != node || CommandBridge.isOfPlugin(node.getName())) ours.add(node);
        }
        return write(tree, root, ours).build().toByteArray();
    }

    private static CommandTree.Builder write(
        CommandTree.Builder tree,
        CommandNode<SuggestionContext> root,
        List<CommandNode<SuggestionContext>> commands
    ) {
        Map<CommandNode<SuggestionContext>, Integer> indices = new IdentityHashMap<>();
        List<CommandNode<SuggestionContext>> nodes = new ArrayList<>(List.of(root));
        indices.put(root, 0);
        for (int i = 0; i < nodes.size(); i++) {
            CommandNode<SuggestionContext> node = nodes.get(i);
            patchbukkit.command.CommandNode.Builder out = patchbukkit.command.CommandNode.newBuilder()
                .setName(node.getName())
                .setIsExecutable(SuggestionBox.COMMAND_NODE_INSPECTOR.isExecutable(node))
                .setIsRestricted(SuggestionBox.COMMAND_NODE_INSPECTOR.isRestricted(node));
            if (node instanceof ArgumentCommandNode<SuggestionContext, ?> argument) {
                out.setParser(parser(argument)).setHasSuggestions(argument.getCustomSuggestions() != null);
            }
            for (CommandNode<SuggestionContext> child : node == root ? commands : node.getChildren()) {
                out.addChildren(index(child, indices, nodes));
            }
            if (node.getRedirect() != null) out.setRedirect(index(node.getRedirect(), indices, nodes));
            tree.addNodes(out);
        }
        return tree;
    }

    private static int index(
        CommandNode<SuggestionContext> node,
        Map<CommandNode<SuggestionContext>, Integer> indices,
        List<CommandNode<SuggestionContext>> nodes
    ) {
        return indices.computeIfAbsent(node, added -> {
            nodes.add(added);
            return nodes.size() - 1;
        });
    }

    private static ByteString parser(ArgumentCommandNode<SuggestionContext, ?> argument) {
        RegistryFriendlyByteBuf buffer =
            new RegistryFriendlyByteBuf(Unpooled.buffer(), HeadlessPaperServer.get().registryAccess());
        SerializableArgumentTypes.STREAM_CODEC.encode(buffer, SerializableArgument.unwrapOrThrow(argument.getType()));
        return ByteString.copyFrom(ByteBufUtil.getBytes(buffer));
    }

    /** Asks how a line can go on. The answer is a call, because plugins may take their time. */
    public static void suggest(byte[] message) throws InvalidProtocolBufferException {
        NativeCall.changed();
        SuggestionRequest request = SuggestionRequest.parseFrom(message);
        CommandSourceStack source = CommandBridge.source(request.getCommand().getSender(), CommandResult.newBuilder());
        // Plugins look for the slash in their events.
        StringReader line = new StringReader("/" + request.getCommand().getLine());
        line.skip();
        Mirrors.begin();
        try {
            ShadowBlockEntities.job(() -> CommandBridge.commands().suggestionBox()
                .parse(line, CommandSourceStackSuggestionContext.from(source.getSender(), source))
                .computeSuggestions()
                .whenComplete((suggestions, error) -> {
                    if (error != null) {
                        LOGGER.log(Level.SEVERE, "No suggestions for "
                            + CommandBridge.commandLabel(request.getCommand().getLine()), CommandBridge.redacted(error));
                    }
                    CommandCalls.finishSuggestions(answer(request.getId(), suggestions));
                }));
        } finally {
            Mirrors.end();
        }
    }

    private static SuggestionList answer(long id, Suggestions suggestions) {
        SuggestionList.Builder answer = SuggestionList.newBuilder().setId(id);
        if (suggestions == null) return answer.build();
        // The server counts without the slash.
        answer.setStart(suggestions.getRange().getStart() - 1).setEnd(suggestions.getRange().getEnd() - 1);
        for (com.mojang.brigadier.suggestion.Suggestion suggestion : suggestions.getList()) {
            Suggestion.Builder out = Suggestion.newBuilder().setText(suggestion.getText());
            if (suggestion.getTooltip() != null) {
                out.setTooltip(Convert.json(MessageComponentSerializer.message().deserialize(suggestion.getTooltip())));
            }
            answer.addSuggestions(out);
        }
        return answer.build();
    }

    /**
     * 1 if a plugin gave the player this permission, -1 if one took it away. What Bukkit gives every
     * operator does not count, because the server has its own levels.
     */
    public static int decides(byte[] message) throws InvalidProtocolBufferException {
        NativeCall.changed();
        PermissionRequest request = PermissionRequest.parseFrom(message);
        Player player = Convert.player(request.getPlayer());
        String permission = request.getPermission();
        // Plugins like LuckPerms put their own class there.
        if (PERMISSIBLE.get((CraftHumanEntity) player).getClass() != PermissibleBase.class) {
            if (!player.isPermissionSet(permission)) return 0;
            return player.hasPermission(permission) ? 1 : -1;
        }
        return player.getEffectivePermissions().stream()
            .filter(info -> info.getAttachment() != null && info.getPermission().equalsIgnoreCase(permission))
            .findFirst().map(info -> info.getValue() ? 1 : -1).orElse(0);
    }

    public static byte[] plugins() {
        PluginList.Builder list = PluginList.newBuilder();
        for (Plugin plugin : Bukkit.getPluginManager().getPlugins()) {
            if (!plugin.isEnabled()) continue;
            PluginMeta meta = plugin.getPluginMeta();
            list.addPlugins(patchbukkit.command.Plugin.newBuilder()
                .setName(meta.getName())
                .setVersion(meta.getVersion())
                .addAllAuthors(meta.getAuthors())
                .setDescription(meta.getDescription() == null ? "" : meta.getDescription()));
        }
        return list.build().toByteArray();
    }
}
