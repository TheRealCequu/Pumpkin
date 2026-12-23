package org.patchbukkit.events;

import static org.junit.jupiter.api.Assertions.assertTrue;

import org.bukkit.event.block.BlockBreakEvent;
import org.junit.jupiter.api.Test;
import patchbukkit.events.Event;

class DispatchTest {

    @Test
    void aCancelledEventStaysCancelledIfTheRestOfTheAnswerIsBroken() {
        BlockBreakEvent cancelled = new BlockBreakEvent(null, null);
        cancelled.setCancelled(true);
        Fired fired = new Fired(cancelled, answer -> {
            throw new IllegalStateException("an item that can't be converted");
        });
        assertTrue(Dispatch.answer(Event.getDefaultInstance(), fired).getCancelled());
    }
}
