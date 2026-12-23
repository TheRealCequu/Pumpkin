package org.patchbukkit.bootstrap;

import io.papermc.paper.command.brigadier.PaperCommands;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.matcher.ElementMatchers;
import org.bukkit.Bukkit;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.command.PluginIdentifiableCommand;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.event.server.ServerCommandEvent;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.inventory.Mirrors;
import patchbukkit.command.CommandCalls;
import patchbukkit.command.PluginCommand;
import patchbukkit.command.RegisterCommandsRequest;

/** Tells the server the commands of the plugins and runs them. src/commands/mod.rs is the other half. */
public final class CommandBridge {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static volatile boolean changed;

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
        );
    }

    public static final class ChangeAdvice {
        @Advice.OnMethodExit
        public static void onExit() {
            CommandBridge.onChange();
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
        for (Map.Entry<String, Command> entry : List.copyOf(Bukkit.getCommandMap().getKnownCommands().entrySet())) {
            Command command = entry.getValue();
            if (isOfPlugin(command)) {
                request.addCommands(PluginCommand.newBuilder()
                    .setName(entry.getKey())
                    .setDescription(command.getDescription()));
            }
        }
        CommandCalls.registerCommands(request.build());
    }

    /** Paper has versions of the server's commands. Those would not find any world or player here. */
    private static boolean isOfPlugin(Command command) {
        return command instanceof PluginIdentifiableCommand
            || command.getClass().getClassLoader() != Command.class.getClassLoader();
    }

    /**
     * Runs a command line without the slash.
     *
     * @param player {@code null} for the console
     * @return whether there is such a command
     */
    public static boolean dispatch(String player, String line) {
        Mirrors.begin();
        try {
            return run(player, line);
        } finally {
            Mirrors.end();
        }
    }

    private static boolean run(String player, String line) {
        CommandSender sender;
        if (player == null) {
            sender = Bukkit.getConsoleSender();
            ServerCommandEvent event = new ServerCommandEvent(sender, line);
            if (!event.callEvent()) return true;
            line = event.getCommand();
        } else {
            sender = Convert.player(BridgeUtils.convertUuid(UUID.fromString(player)));
        }
        try {
            return Bukkit.dispatchCommand(sender, line);
        } catch (RuntimeException e) {
            LOGGER.log(Level.SEVERE, "The command " + commandLabel(line) + " failed", redacted(e));
            return true;
        }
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
