package phynix.probe;

import com.destroystokyo.paper.event.server.AsyncTabCompleteEvent;
import com.mojang.brigadier.arguments.IntegerArgumentType;
import io.papermc.paper.command.brigadier.Commands;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.command.BlockCommandSender;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.command.ConsoleCommandSender;
import org.bukkit.command.defaults.BukkitCommand;
import org.bukkit.entity.Player;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerCommandSendEvent;
import org.bukkit.event.server.ServerCommandEvent;

/** Commands: running them, their answers, and registering new ones. */
final class CommandProbe {
    /** The word of each /probe-who, with its sender. */
    private final Map<String, String> senders = new ConcurrentHashMap<>();

    CommandProbe(Probe probe) {
        probe.getCommand("probe-who").setExecutor((sender, command, label, words) -> {
            String kind = sender instanceof Player ? "player"
                : sender instanceof BlockCommandSender ? "block"
                : sender instanceof ConsoleCommandSender ? "console" : "other";
            senders.put(words[0], kind + (sender.hasPermission("probe.use") ? " with rights" : ""));
            return true;
        });
        probe.getLifecycleManager().registerEventHandler(LifecycleEvents.COMMANDS, event -> event.registrar().register(
            Commands.literal("probe-double").then(Commands.argument("number", IntegerArgumentType.integer(0, 100))
                .executes(context -> {
                    int number = IntegerArgumentType.getInteger(context, "number");
                    context.getSource().getSender().sendMessage(Component.text("Twice is " + 2 * number));
                    return 2 * number;
                })).build()));
    }

    void register(Map<String, Action> actions) {
        // The answer is what the command says to its sender.
        actions.put("command", call -> {
            List<String> said = new ArrayList<>();
            CommandSender sender = Bukkit.createCommandSender(message -> said.add(Journal.text(message)));
            boolean found = Bukkit.dispatchCommand(sender, call.rest(0));
            return Map.of("found", found, "said", said);
        });
        actions.put("senders", call -> senders);
        actions.put("console", call -> Bukkit.dispatchCommand(Bukkit.getConsoleSender(), call.rest(0)));
        actions.put("command-as", call -> call.player(0).performCommand(call.rest(1)));
        // NAME and further words are aliases.
        actions.put("register-command", call -> Bukkit.getCommandMap().register("probe", new BukkitCommand(
            call.word(0), "", "", Arrays.asList(call.words()).subList(1, call.words().length)
        ) {
            @Override
            public boolean execute(CommandSender sender, String label, String[] words) {
                sender.sendMessage(Component.text("Hello " + sender.getName() + " from " + label + Arrays.toString(words)));
                return true;
            }

            @Override
            public List<String> tabComplete(CommandSender sender, String alias, String[] words) {
                return List.of("first", "second");
            }
        }));
        actions.put("unregister-command", call -> {
            var known = Bukkit.getCommandMap().getKnownCommands();
            Command command = known.get(call.word(0));
            known.values().removeIf(other -> other == command);
            return command.unregister(Bukkit.getCommandMap());
        });
        // In an event: the first word becomes the others.
        actions.put("change-command", call -> {
            String line = call.event() instanceof PlayerCommandPreprocessEvent event
                ? event.getMessage() : ((ServerCommandEvent) call.event()).getCommand();
            if (!line.endsWith(call.word(0))) {
                return "another";
            }
            if (call.event() instanceof PlayerCommandPreprocessEvent event) {
                event.setMessage(call.rest(1));
            } else {
                ((ServerCommandEvent) call.event()).setCommand(call.rest(1));
            }
            return line;
        });
        actions.put("hide-command", call -> {
            var commands = ((PlayerCommandSendEvent) call.event()).getCommands();
            boolean known = commands.contains(call.word(0));
            commands.removeAll(Arrays.asList(call.words()));
            return known;
        });
        actions.put("complete-with", call -> {
            var event = (AsyncTabCompleteEvent) call.event();
            if (event.getBuffer().contains(call.word(0))) {
                event.completions(List.of(AsyncTabCompleteEvent.Completion.completion(call.word(1), Component.text("tip"))));
                event.setHandled(true);
            }
            return event.getBuffer();
        });
    }
}
