package org.patchbukkit.bootstrap;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.logging.Logger;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.matcher.ElementMatchers;
import org.bukkit.event.Event;
import org.bukkit.event.Listener;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.RegisteredListener;
import patchbukkit.common.EmptyRequest;
import patchbukkit.events.EventsCalls;
import patchbukkit.events.RegisterEventRequest;

/**
 * Tells the server which events the plugins listen to. The server fires nothing that nobody wants.
 * What happens when it fires one is in {@link org.patchbukkit.events.Dispatch}.
 */
public final class EventBridge {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static final Set<Class<?>> KNOWN = ConcurrentHashMap.newKeySet();

    private EventBridge() {}

    public static void patch() {
        // Everything that registers a listener ends up in one of the two.
        BridgePatcher.registerByName(
            "io.papermc.paper.plugin.manager.PaperEventManager",
            "EventBridge",
            builder -> builder
                .visit(Advice.to(RegisterEventAdvice.class).on(
                    ElementMatchers.named("registerEvent").and(ElementMatchers.takesArguments(6))
                ))
                .visit(Advice.to(CreateListenersAdvice.class).on(
                    ElementMatchers.named("createRegisteredListeners").and(ElementMatchers.takesArguments(Listener.class, Plugin.class))
                ))
        );
    }

    public static final class RegisterEventAdvice {
        @Advice.OnMethodExit
        public static void onExit(@Advice.Argument(0) Class<?> event, @Advice.Argument(4) Plugin plugin) {
            EventBridge.onListener(event, plugin);
        }
    }

    public static final class CreateListenersAdvice {
        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Argument(1) Plugin plugin,
            @Advice.Return Map<Class<? extends Event>, Set<RegisteredListener>> listeners
        ) {
            for (Class<? extends Event> event : listeners.keySet()) {
                EventBridge.onListener(event, plugin);
            }
        }
    }

    public static void onListener(Class<?> event, Plugin plugin) {
        // Events that a plugin brings itself have the class loader of that plugin.
        if (event.getClassLoader() != Event.class.getClassLoader() || !KNOWN.add(event)) return;
        List<Class<?>> heard = heardBy(event, Connected.EVENTS);
        for (Class<?> connected : heard.isEmpty() ? List.of(event) : heard) {
            EventsCalls.registerEvent(RegisterEventRequest.newBuilder()
                .setEventType(connected.getName())
                .setPluginName(plugin.getName())
                .build());
        }
    }

    /** The events that reach a listener of {@code event}: also subclasses, if they share its list of listeners. */
    static List<Class<?>> heardBy(Class<?> event, List<Class<?>> events) {
        return events.stream()
            .filter(other -> event.isAssignableFrom(other) && listOwner(event) == listOwner(other))
            .toList();
    }

    private static Class<?> listOwner(Class<?> event) {
        try {
            return event.getMethod("getHandlerList").getDeclaringClass();
        } catch (NoSuchMethodException e) {
            throw new IllegalArgumentException(event.getName() + " has no listeners", e);
        }
    }

    private static final class Connected {
        static final List<Class<?>> EVENTS = load();

        private static List<Class<?>> load() {
            List<Class<?>> events = new ArrayList<>();
            for (String name : EventsCalls.getConnectedEvents(EmptyRequest.getDefaultInstance()).getEventTypesList()) {
                try {
                    events.add(Class.forName(name, false, Event.class.getClassLoader()));
                } catch (ClassNotFoundException e) {
                    LOGGER.severe("The server connects " + name + ", but Paper has no such event");
                }
            }
            return events;
        }
    }
}
