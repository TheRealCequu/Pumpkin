package phynix.probe;

import com.mojang.brigadier.arguments.IntegerArgumentType;
import io.papermc.paper.command.brigadier.Commands;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.command.CommandSender;
import org.bukkit.command.defaults.BukkitCommand;

/** Commands: running them, their answers, and registering new ones. */
final class CommandProbe {
    CommandProbe(Probe probe) {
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
        actions.put("console", call -> Bukkit.dispatchCommand(Bukkit.getConsoleSender(), call.rest(0)));
        actions.put("command-as", call -> call.player(0).performCommand(call.rest(1)));
        actions.put("register-command", call -> Bukkit.getCommandMap().register("probe", new BukkitCommand(call.word(0)) {
            @Override
            public boolean execute(CommandSender sender, String label, String[] words) {
                sender.sendMessage(Component.text("Hello " + sender.getName()));
                return true;
            }

            @Override
            public List<String> tabComplete(CommandSender sender, String alias, String[] words) {
                return List.of("first", "second");
            }
        }));
    }
}
