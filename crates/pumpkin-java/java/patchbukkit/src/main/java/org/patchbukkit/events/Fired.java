package org.patchbukkit.events;

import java.util.function.Consumer;
import patchbukkit.events.Event;

/**
 * An event for the plugins.
 *
 * @param event {@code null} if the plugins have it already
 * @param answer puts what the plugins changed into the answer. {@link Dispatch} does it for the
 *     cancelled state of a {@link org.bukkit.event.Cancellable}.
 */
record Fired(org.bukkit.event.Event event, Consumer<Event.Builder> answer) {

    /** Bukkit has no event for this one. */
    static final Fired NOT_FOR_PLUGINS = new Fired(null);

    /** An event that plugins can cancel at most. */
    Fired(org.bukkit.event.Event event) {
        this(event, answer -> {});
    }
}
