package org.patchbukkit.events;

import org.bukkit.event.block.BlockBreakEvent;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.Event;

/** Events of blocks. src/events/block.rs is the other half. */
final class BlockEvents {

    private BlockEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case BLOCK_BREAK -> blockBreak(event.getBlockBreak());
            default -> null;
        };
    }

    private static Fired blockBreak(patchbukkit.events.BlockBreakEvent data) {
        BlockBreakEvent event = new BlockBreakEvent(
            Convert.world(data.getWorldUuid()).getBlockAt(data.getX(), data.getY(), data.getZ()),
            Convert.player(data.getPlayerUuid())
        );
        event.setExpToDrop(data.getExp());
        event.setDropItems(data.getDrop());
        return new Fired(event, answer -> answer.setBlockBreak(data.toBuilder()
            .setExp(event.getExpToDrop())
            .setDrop(event.isDropItems())));
    }
}
