package org.patchbukkit.events;

import com.google.protobuf.InvalidProtocolBufferException;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.logging.Level;
import java.util.logging.Logger;
import org.bukkit.Bukkit;
import org.bukkit.event.Cancellable;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.world.ShadowBlockEntities;
import patchbukkit.events.Event;

/**
 * Brings the events of the server to the plugins. src/events/mod.rs calls it.
 *
 * <p>To connect an event, add a case to the class of its area. Give Bukkit's event exactly what the
 * server sent: if something is missing, throw, and the event is not fired.
 */
public final class Dispatch {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static final Set<Event.DataCase> BROKEN = ConcurrentHashMap.newKeySet();

    private Dispatch() {}

    /** @return the event as the plugins left it, or {@code null} if it could not be fired */
    public static byte[] fire(byte[] message) throws InvalidProtocolBufferException {
        // An event can come up while another plugin is at work.
        Mirrors.begin();
        try {
            return callPlugins(message);
        } finally {
            Mirrors.end();
        }
    }

    private static byte[] callPlugins(byte[] message) throws InvalidProtocolBufferException {
        Event event = Event.parseFrom(message);
        final Fired fired;
        try {
            fired = build(event);
        } catch (RuntimeException e) {
            broken(event, "could not be built", e);
            return null;
        }
        if (fired == Fired.NOT_FOR_PLUGINS) return null;
        if (event.getCancelled() && fired.event() instanceof Cancellable cancellable) {
            cancellable.setCancelled(true);
        }

        if (fired.event() != null) {
            ShadowBlockEntities.job(() -> Bukkit.getPluginManager().callEvent(fired.event()));
            ShadowEntities.returnLent();
        }

        return answer(event, fired).toByteArray();
    }

    static Event answer(Event event, Fired fired) {
        Event.Builder answer = event.toBuilder();
        if (fired.event() instanceof Cancellable cancellable) {
            answer.setCancelled(cancellable.isCancelled());
        }
        try {
            fired.answer().accept(answer);
        } catch (RuntimeException e) {
            // Whoever cancelled it, a protection plugin for example, must still get their way.
            broken(event, "has an answer that can't be sent", e);
        }
        return answer.build();
    }

    private static void broken(Event event, String what, RuntimeException e) {
        if (BROKEN.add(event.getDataCase())) {
            LOGGER.log(Level.WARNING, "The event " + event.getDataCase() + " " + what + ". This is logged once.", e);
        }
    }

    private static Fired build(Event event) {
        Fired fired = BlockEvents.build(event);
        if (fired == null) fired = EntityEvents.build(event);
        if (fired == null) fired = ProjectileEvents.build(event);
        if (fired == null) fired = InteractionEvents.build(event);
        if (fired == null) fired = InventoryEvents.build(event);
        if (fired == null) fired = PlayerEvents.build(event);
        if (fired == null) fired = ProtectionEvents.build(event);
        if (fired == null) fired = ServerEvents.build(event);
        if (fired == null) fired = WorldEvents.build(event);
        if (fired == null) throw new IllegalArgumentException("nothing builds it");
        return fired;
    }
}
