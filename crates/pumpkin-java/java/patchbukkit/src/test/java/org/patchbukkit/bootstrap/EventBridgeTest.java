package org.patchbukkit.bootstrap;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.List;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockExpEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.junit.jupiter.api.Test;

class EventBridgeTest {

    @Test
    void aListenerHearsTheSubclassesThatShareItsList() {
        List<Class<?>> events = List.of(BlockBreakEvent.class, PlayerMoveEvent.class, PlayerTeleportEvent.class);
        assertEquals(List.of(BlockBreakEvent.class), EventBridge.heardBy(BlockExpEvent.class, events));
        // A teleport has a list of its own.
        assertEquals(List.of(PlayerMoveEvent.class), EventBridge.heardBy(PlayerMoveEvent.class, events));
    }
}
