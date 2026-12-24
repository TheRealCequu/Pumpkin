package org.patchbukkit.bootstrap;

import com.google.protobuf.Empty;
import com.google.protobuf.InvalidProtocolBufferException;
import com.mojang.brigadier.tree.CommandNode;
import io.papermc.paper.adventure.PaperAdventure;
import io.papermc.paper.command.brigadier.PaperCommands;
import io.papermc.paper.command.brigadier.bukkit.BukkitCommandNode;
import io.papermc.paper.commands.FeedbackForwardingSender;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.bytebuddy.matcher.ElementMatchers;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.format.NamedTextColor;
import net.minecraft.commands.CommandSource;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.Commands;
import net.minecraft.commands.ParseContext;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.permissions.PermissionLevel;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.CommandBlockEntity;
import net.minecraft.world.phys.Vec2;
import net.minecraft.world.phys.Vec3;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.command.BlockCommandSender;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.command.FormattedCommandAlias;
import org.bukkit.command.PluginIdentifiableCommand;
import org.bukkit.command.ProxiedCommandSender;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.command.CraftBlockCommandSender;
import org.bukkit.craftbukkit.command.VanillaCommandWrapper;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.bridge.NativeCall;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.world.ShadowBlockEntities;
import patchbukkit.command.CommandCalls;
import patchbukkit.command.CommandRequest;
import patchbukkit.command.CommandResult;
import patchbukkit.command.PluginCommand;
import patchbukkit.command.RegisterCommandsRequest;

/**
 * Tells the server the commands of the plugins, runs them, and runs those of the server for the
 * plugins. src/commands/mod.rs is the other half.
 */
public final class CommandBridge {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static volatile boolean changed;
    /** Commands that the server does not leave to any plugin. */
    private static volatile Set<String> refused = Set.of();

    private CommandBridge() {}

    public static void patch() {
        // Every command ends up in one of these two, whoever registers it.
        BridgePatcher.registerByName(
            "io.papermc.paper.command.brigadier.bukkit.BukkitBrigForwardingMap",
            "CommandBridge",
            builder -> builder.visit(Advice.to(ChangeAdvice.class).on(
                ElementMatchers.named("put").or(ElementMatchers.named("remove")).or(ElementMatchers.named("clear"))
            ))
        );
        BridgePatcher.register(PaperCommands.class, "CommandBridge", builder -> builder
            .visit(Advice.to(ChangeAdvice.class).on(ElementMatchers.named("registerWithFlagsInternal")))
        );
        BridgePatcher.register(CraftServer.class, "CommandBridge", builder -> builder
            .visit(Advice.to(ChangeAdvice.class).on(ElementMatchers.named("syncCommands")))
            .visit(Advice.to(DispatchAdvice.class).on(ElementMatchers.named("dispatchCommand")))
        );
        BridgePatcher.register(VanillaCommandWrapper.class, "CommandBridge", builder -> builder
            .visit(Advice.to(VanillaAdvice.class).on(ElementMatchers.named("execute")))
        );
        BridgePatcher.register(Commands.class, "CommandBridge", builder -> builder
            .visit(Advice.to(SendCommandsAdvice.class).on(ElementMatchers.named("sendCommands")))
            .visit(Advice.to(PerformAdvice.class).on(
                ElementMatchers.named("performCommand").and(ElementMatchers.takesArguments(3))
            ))
        );
    }

    public static final class ChangeAdvice {
        @Advice.OnMethodExit
        public static void onExit() {
            CommandBridge.onChange();
        }
    }

    public static final class DispatchAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Boolean onEnter(@Advice.Argument(0) CommandSender sender, @Advice.Argument(1) String line) {
            return CommandBridge.runOnServer(sender, line);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Boolean known,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) boolean result
        ) {
            if (known != null) result = known;
        }
    }

    public static final class VanillaAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Boolean onEnter(
            @Advice.This VanillaCommandWrapper command,
            @Advice.Argument(0) CommandSender sender,
            @Advice.Argument(2) String[] args
        ) {
            return CommandBridge.runOnServer(sender, command.getName() + " " + String.join(" ", args));
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter Boolean known,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) boolean result
        ) {
            if (known != null) result = true;
        }
    }

    /** Player.chat("/...") ends here, after its event. */
    public static final class PerformAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static Boolean onEnter(
            @Advice.Argument(0) CommandSourceStack source,
            @Advice.Argument(2) String line
        ) {
            return CommandBridge.runOnServer(source.getBukkitSender(), line);
        }
    }

    public static final class SendCommandsAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.Argument(0) ServerPlayer player) {
            CommandCalls.sendCommands(BridgeUtils.convertUuid(player.getUUID()));
            return true;
        }
    }

    public static void onChange() {
        changed = true;
    }

    /** Sends the list of the commands if it changed. */
    static void sync() {
        if (!changed) return;
        changed = false;
        RegisterCommandsRequest.Builder request = RegisterCommandsRequest.newBuilder();
        for (CommandNode<io.papermc.paper.command.brigadier.CommandSourceStack> node : List.copyOf(root().getChildren())) {
            if (!isOfPlugin(node)) continue;
            String description = node instanceof BukkitCommandNode bukkit
                ? bukkit.getBukkitCommand().getDescription()
                : node.apiCommandMeta.description();
            request.addCommands(PluginCommand.newBuilder()
                .setName(node.getName())
                .setDescription(description == null ? "" : description));
        }
        refused = Set.copyOf(CommandCalls.registerCommands(request.build()).getRefusedList());
    }

    static Commands commands() {
        return HeadlessPaperServer.get().getCommands();
    }

    private static CommandNode<io.papermc.paper.command.brigadier.CommandSourceStack> root() {
        return PaperCommands.INSTANCE.getDispatcherInternal().getRoot();
    }

    /** Whether the command with this name comes from a plugin. All others are for the server. */
    static boolean isOfPlugin(String name) {
        CommandNode<io.papermc.paper.command.brigadier.CommandSourceStack> node = root().getChild(name);
        return node != null && !refused.contains(name.toLowerCase(Locale.ROOT)) && isOfPlugin(node);
    }

    private static boolean isOfPlugin(CommandNode<io.papermc.paper.command.brigadier.CommandSourceStack> node) {
        if (!(node instanceof BukkitCommandNode bukkit)) {
            return node.apiCommandMeta != null && node.apiCommandMeta.pluginMeta() != null;
        }
        Command command = bukkit.getBukkitCommand();
        return command instanceof PluginIdentifiableCommand
            // The aliases of commands.yml. Bukkit's example is no use here.
            || command instanceof FormattedCommandAlias && !command.getName().equals("icanhasbukkit")
            || command.getClass().getClassLoader() != Command.class.getClassLoader();
    }

    /**
     * Runs a command of the server for a plugin. Java has versions of them, but those would not
     * find any world or player here.
     *
     * @return whether there is such a command, or {@code null} if Java has to run the line
     */
    public static Boolean runOnServer(CommandSender sender, String line) {
        if (sender == null || line == null || !Bukkit.isPrimaryThread()) return null;
        String command = line.strip();
        if (command.isEmpty() || isOfPlugin(command.split("\\s+", 2)[0])) return null;

        patchbukkit.command.CommandSender.Builder from = patchbukkit.command.CommandSender.newBuilder()
            .setName(sender.getName())
            .setPermissionLevel(sender.isOp() ? PermissionLevel.OWNERS.id() : PermissionLevel.ALL.id());
        if (sender instanceof ProxiedCommandSender proxied && proxied.getCallee() instanceof Entity callee) {
            from.setLocation(BridgeUtils.convertLocation(callee.getLocation()));
            if (callee instanceof Player player) from.setExecutor(BridgeUtils.convertUuid(player.getUniqueId()));
        }
        CommandSender caller = sender instanceof ProxiedCommandSender proxied ? proxied.getCaller() : sender;
        if (caller instanceof Player player) {
            from.setPlayer(BridgeUtils.convertUuid(player.getUniqueId()));
        } else if (caller == Bukkit.getConsoleSender()) {
            from.setConsole(Empty.getDefaultInstance());
        } else {
            from.setOther(Empty.getDefaultInstance());
            if (caller instanceof BlockCommandSender block) {
                from.setPermissionLevel(PermissionLevel.GAMEMASTERS.id())
                    .setLocation(BridgeUtils.convertLocation(block.getBlock().getLocation().add(0.5, 0.5, 0.5)));
            }
        }
        CommandResult result = CommandCalls.runCommand(
            CommandRequest.newBuilder().setSender(from).setLine(command).build());
        for (String message : result.getMessagesList()) sender.sendMessage(Convert.text(message));
        return result.getKnown();
    }

    /** Runs a command of a plugin for the server. */
    public static byte[] run(byte[] message) throws InvalidProtocolBufferException {
        NativeCall.changed();
        CommandRequest request = CommandRequest.parseFrom(message);
        CommandResult.Builder result = CommandResult.newBuilder().setKnown(true);
        CommandSourceStack source = source(request.getSender(), result).withCallback((success, value) -> result
            .setSuccess(success)
            .setValue(value));
        String line = request.getLine();
        Mirrors.begin();
        try {
            ShadowBlockEntities.job(() -> Commands.performCommand(
                source, commands().parseBox().parse(line, ParseContext.of(source)), line, true));
        } catch (RuntimeException | LinkageError e) {
            failed(source, line, e);
        } finally {
            Mirrors.end();
        }
        return result.build().toByteArray();
    }

    private static void failed(CommandSourceStack source, String line, Throwable thrown) {
        LOGGER.log(Level.SEVERE, "The command " + commandLabel(line) + " failed", redacted(thrown));
        source.getSender().sendMessage(Component.translatable("command.failed", NamedTextColor.RED));
    }

    /** @param answer gets the messages for a sender that is not in Java */
    static CommandSourceStack source(patchbukkit.command.CommandSender sender, CommandResult.Builder answer) {
        Location location = Convert.location(sender.getLocation());
        LevelBasedPermissionSet permissions =
            LevelBasedPermissionSet.forLevel(PermissionLevel.byId(sender.getPermissionLevel()));
        CommandSourceStack source = switch (sender.getKindCase()) {
            case PLAYER -> VanillaCommandWrapper.getListener(Convert.player(sender.getPlayer()));
            case CONSOLE -> VanillaCommandWrapper.getListener(Bukkit.getConsoleSender());
            case BLOCK -> block(location, permissions, sender.getName(), answer);
            case OTHER -> new FeedbackForwardingSender(
                text -> answer.addMessages(Convert.json(text)), HeadlessPaperServer.get().server).asVanilla();
            default -> new CommandSourceStack(CommandSource.NULL, Vec3.ZERO, Vec2.ZERO, level(location), permissions,
                net.minecraft.network.chat.Component.literal(sender.getName()), HeadlessPaperServer.get());
        };
        source = source.withLocation(location).withPermission(permissions);
        return sender.hasExecutor()
            ? source.withEntity(((CraftPlayer) Convert.player(sender.getExecutor())).getHandle())
            : source;
    }

    /** The sender for the event of a command block. */
    public static CommandSender blockSender(Location block) {
        return block(block, LevelBasedPermissionSet.forLevel(PermissionLevel.GAMEMASTERS), "@", CommandResult.newBuilder())
            .getBukkitSender();
    }

    private static ServerLevel level(Location location) {
        return ((CraftWorld) location.getWorld()).getHandle();
    }

    private static CommandSourceStack block(
        Location location,
        LevelBasedPermissionSet permissions,
        String name,
        CommandResult.Builder answer
    ) {
        CommandBlockEntity block = new CommandBlockEntity(
            BlockPos.containing(location.x(), location.y(), location.z()),
            Blocks.COMMAND_BLOCK.defaultBlockState()
        );
        block.setLevel(level(location));
        CommandSource output = new CommandSource() {
            @Override
            public void sendSystemMessage(net.minecraft.network.chat.Component message) {
                answer.addMessages(Convert.json(PaperAdventure.asAdventure(message)));
            }

            @Override
            public boolean acceptsSuccess() {
                return true;
            }

            @Override
            public boolean acceptsFailure() {
                return true;
            }

            @Override
            public boolean shouldInformAdmins() {
                return false;
            }

            @Override
            public CommandSender getBukkitSender(CommandSourceStack stack) {
                return new CraftBlockCommandSender(stack, block);
            }
        };
        return new CommandSourceStack(output, Vec3.ZERO, Vec2.ZERO, level(location), permissions,
            net.minecraft.network.chat.Component.literal(name), HeadlessPaperServer.get());
    }

    /** The name of the command. The arguments may hold a password, so they stay out of the log. */
    static String commandLabel(String line) {
        return "/" + line.strip().split("(?U)\\s+", 2)[0];
    }

    /** The exception without its messages: Paper puts the whole command line into them. */
    static Throwable redacted(Throwable thrown) {
        if (thrown == null) return null;
        Throwable copy = new Throwable(thrown.getClass().getName(), redacted(thrown.getCause()));
        copy.setStackTrace(thrown.getStackTrace());
        return copy;
    }
}
