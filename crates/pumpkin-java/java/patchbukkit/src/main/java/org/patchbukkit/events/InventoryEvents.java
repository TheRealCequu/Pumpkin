package org.patchbukkit.events;

import java.util.HashMap;
import java.util.Map;
import net.kyori.adventure.text.Component;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.item.ItemStack;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.event.Event.Result;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryCreativeEvent;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType.SlotType;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.inventory.Screens;
import patchbukkit.events.Event;
import patchbukkit.inventory.Slot;

/** Events of inventories. src/events/inventory.rs is the other half. */
final class InventoryEvents {

    private static final int OUTSIDE = -999;

    private InventoryEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case INVENTORY_OPEN -> open(event.getInventoryOpen());
            case INVENTORY_CLOSE -> close(event.getInventoryClose());
            case INVENTORY_CLICK -> click(event.getInventoryClick(), event.getCancelled());
            case INVENTORY_DRAG -> drag(event.getInventoryDrag());
            case INVENTORY_CREATIVE -> creative(event.getInventoryCreative(), event.getCancelled());
            default -> null;
        };
    }

    private static ServerPlayer player(patchbukkit.common.UUID id) {
        return ((CraftPlayer) Convert.player(id)).getHandle();
    }

    private static Fired open(patchbukkit.events.InventoryOpenEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.opening(player, data.getWindow(), Convert.text(data.getTitle()));
        InventoryOpenEvent event = new InventoryOpenEvent(menu.getBukkitView());
        return new Fired(event, answer -> {
            if (event.isCancelled()) {
                Screens.refused(player, menu);
                return;
            }
            Component title = event.titleOverride();
            if (title != null) answer.getInventoryOpenBuilder().setTitle(Convert.json(title));
            Screens.opened(player, menu);
        });
    }

    private static Fired close(patchbukkit.events.InventoryCloseEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.current(player, data.getWindow());
        InventoryCloseEvent event = new InventoryCloseEvent(
            menu.getBukkitView(), InventoryCloseEvent.Reason.valueOf(data.getReason()));
        return new Fired(event, answer -> Screens.closed(player, menu));
    }

    private static Fired click(patchbukkit.events.InventoryClickEvent data, boolean cancelled) {
        ServerPlayer player = player(data.getPlayerUuid());
        boolean allowed = Screens.click(player, data.getWindow(), data.getSlot(), data.getButton(), data.getMode());
        return new Fired(null, answer -> answer.setCancelled(cancelled || !allowed));
    }

    private static Fired drag(patchbukkit.events.InventoryDragEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.current(player, data.getWindow());
        Map<Integer, org.bukkit.inventory.ItemStack> slots = new HashMap<>();
        for (Slot slot : data.getSlotsList()) {
            slots.put(slot.getSlot(), CraftItemStack.asBukkitMirror(Convert.item(slot.getItem())));
        }
        InventoryDragEvent event = new InventoryDragEvent(
            menu.getBukkitView(),
            CraftItemStack.asBukkitMirror(Convert.item(data.getCursor())),
            CraftItemStack.asBukkitMirror(Convert.item(data.getOldCursor())),
            data.getSingleItems(),
            slots
        );
        return new Fired(event, answer -> answer.getInventoryDragBuilder()
            .setCursor(Convert.item(CraftItemStack.asNMSCopy(event.getCursor()))));
    }

    /** As in ServerGamePacketListenerImpl.handleSetCreativeModeSlot. */
    private static Fired creative(patchbukkit.events.InventoryCreativeEvent data, boolean cancelled) {
        ServerPlayer player = player(data.getPlayerUuid());
        int slot = data.getSlot();
        ItemStack item = Convert.item(data.getItem());
        boolean drop = slot < 0;
        boolean validSlot = slot >= 1 && slot <= 45;
        if (!drop && (!validSlot || ItemStack.matches(player.inventoryMenu.getSlot(slot).getItem(), item))) {
            return new Fired(null, answer -> {});
        }
        SlotType type;
        if (drop) {
            type = SlotType.OUTSIDE;
        } else if (slot >= 36) {
            type = SlotType.QUICKBAR;
        } else {
            type = slot >= 5 && slot < 9 ? SlotType.ARMOR : SlotType.CONTAINER;
        }
        InventoryCreativeEvent event = new InventoryCreativeEvent(
            player.inventoryMenu.getBukkitView(), type, drop ? OUTSIDE : slot, CraftItemStack.asBukkitCopy(item));
        event.setCancelled(cancelled);
        Bukkit.getPluginManager().callEvent(event);
        return new Fired(null, answer -> {
            answer.setCancelled(event.getResult() == Result.DENY);
            answer.getInventoryCreativeBuilder().setItem(Convert.item(CraftItemStack.asNMSCopy(event.getCursor())));
        });
    }
}
