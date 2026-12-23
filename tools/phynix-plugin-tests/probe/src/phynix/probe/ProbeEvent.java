package phynix.probe;

import org.bukkit.event.Event;
import org.bukkit.event.HandlerList;

/** An event that only the probe fires. */
public final class ProbeEvent extends Event {
    private static final HandlerList HANDLERS = new HandlerList();
    private final int depth;

    ProbeEvent(int depth) {
        this.depth = depth;
    }

    public int getDepth() {
        return depth;
    }

    @Override
    public HandlerList getHandlers() {
        return HANDLERS;
    }

    public static HandlerList getHandlerList() {
        return HANDLERS;
    }
}
