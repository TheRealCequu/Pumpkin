package phynix.probe;

import com.google.gson.JsonObject;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentSkipListMap;
import java.util.concurrent.atomic.LongAdder;
import java.util.function.Consumer;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.EventPriority;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.entity.EntityEvent;
import org.bukkit.event.inventory.InventoryInteractEvent;
import org.bukkit.event.player.PlayerEvent;
import org.bukkit.plugin.Plugin;

/** Counts events and writes the first of each kind with everything they say. */
final class Recorder implements Listener {
    private static final String[] PACKAGES = {
        "org.bukkit.event.player.", "org.bukkit.event.block.", "org.bukkit.event.entity.", "org.bukkit.event.inventory.",
        "org.bukkit.event.world.", "org.bukkit.event.server.", "org.bukkit.event.enchantment.", "org.bukkit.event.raid.",
        "org.bukkit.event.vehicle.", "org.bukkit.event.hanging.", "org.bukkit.event.weather.",
        "io.papermc.paper.event.player.", "io.papermc.paper.event.block.", "io.papermc.paper.event.entity.",
        "io.papermc.paper.event.world.", "com.destroystokyo.paper.event.player.", "com.destroystokyo.paper.event.entity.",
        "com.destroystokyo.paper.event.block.", "com.destroystokyo.paper.event.server.",
        "io.papermc.paper.event.connection.configuration.", "phynix.probe.",
    };

    private final Plugin plugin;
    private final Journal journal;
    private final Map<String, LongAdder> counts = new ConcurrentSkipListMap<>();
    private final Map<Class<?>, Map<String, Method>> getters = new ConcurrentHashMap<>();

    Recorder(Plugin plugin, Journal journal) {
        this.plugin = plugin;
        this.journal = journal;
    }

    private static Class<? extends Event> find(String name) throws ClassNotFoundException {
        for (String prefix : PACKAGES) {
            try {
                return Class.forName(prefix + name).asSubclass(Event.class);
            } catch (ClassNotFoundException next) {
                // The event is in another package.
            }
        }
        throw new ClassNotFoundException("No event " + name);
    }

    /** Writes at most {@code lines} events of this kind, and counts all. */
    void record(String name, long lines) throws ClassNotFoundException {
        LongAdder count = new LongAdder();
        if (counts.putIfAbsent(name, count) == null) {
            listen(plugin, name, this, EventPriority.MONITOR, event -> {
                count.increment();
                if (count.sum() <= lines) {
                    write(name, count.sum(), event);
                }
            });
        }
    }

    /** Some events share the listeners of their parent: whoever wants player deaths is called for every death. */
    static void listen(Plugin plugin, String name, Listener listener, EventPriority priority, Consumer<Event> action)
        throws ClassNotFoundException {
        Class<? extends Event> type = find(name);
        plugin.getServer().getPluginManager().registerEvent(type, listener, priority, (ignored, event) -> {
            if (type.isInstance(event)) {
                action.accept(event);
            }
        }, plugin);
    }

    Map<String, Long> counts() {
        Map<String, Long> sums = new TreeMap<>();
        counts.forEach((name, count) -> sums.put(name, count.sum()));
        return sums;
    }

    /** The player that an event is about. */
    static Player player(Event event) {
        return switch (event) {
            case PlayerEvent it -> it.getPlayer();
            case BlockBreakEvent it -> it.getPlayer();
            case BlockPlaceEvent it -> it.getPlayer();
            case InventoryInteractEvent it -> (Player) it.getWhoClicked();
            case EntityEvent it when it.getEntity() instanceof Player player -> player;
            case null -> null;
            default -> {
                for (String getter : new String[] {"getPlayer", "getEnchanter"}) {
                    try {
                        yield event.getClass().getMethod(getter).invoke(event) instanceof HumanEntity human
                            ? (Player) human : null;
                    } catch (ReflectiveOperationException next) {
                        // This event has no such getter.
                    }
                }
                yield null;
            }
        };
    }

    private void write(String name, long number, Event event) {
        JsonObject values = new JsonObject();
        getters.computeIfAbsent(event.getClass(), Recorder::getters).forEach((getter, method) -> {
            try {
                values.add(getter, Journal.json(method.invoke(event)));
            } catch (InvocationTargetException error) {
                values.addProperty(getter, "threw " + error.getCause());
            } catch (IllegalAccessException error) {
                // Not a public class.
            }
        });
        JsonObject line = new JsonObject();
        line.addProperty("event", name);
        line.addProperty("number", number);
        line.addProperty("async", event.isAsynchronous());
        line.addProperty("cancelled", event instanceof Cancellable cancellable && cancellable.isCancelled());
        line.add("values", values);
        journal.write(line);
    }

    private static Map<String, Method> getters(Class<?> event) {
        Map<String, Method> methods = new TreeMap<>();
        for (Method method : event.getMethods()) {
            String name = method.getName();
            if (method.getParameterCount() == 0 && !Modifier.isStatic(method.getModifiers())
                && name.matches("(get|is|has|should|will)[A-Z].*") && method.getDeclaringClass() != Event.class
                && !name.matches("getClass|getHandlers|hashCode|getEventName|isCancelled")) {
                methods.put(name, method);
            }
        }
        return methods;
    }
}
