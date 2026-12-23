package org.patchbukkit.bootstrap;

import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.matcher.ElementMatchers;
import org.bukkit.event.Event;
import org.bukkit.event.Listener;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.RegisteredListener;
import patchbukkit.events.EventsCalls;
import patchbukkit.events.RegisterEventRequest;

/**
 * Tells the server which events the plugins listen to. The server fires nothing that nobody wants.
 * What happens when it fires one is in {@link org.patchbukkit.events.Dispatch}.
 */
public final class EventBridge {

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
        EventsCalls.registerEvent(RegisterEventRequest.newBuilder()
            .setEventType(event.getName())
            .setPluginName(plugin.getName())
            .build());
    }
}
