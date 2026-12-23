package org.patchbukkit.bootstrap;

import net.bytebuddy.asm.Advice;
import net.bytebuddy.matcher.ElementMatchers;
import net.minecraft.world.entity.player.Inventory;
import org.bukkit.craftbukkit.inventory.CraftInventoryPlayer;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.inventory.ItemStack;
import org.patchbukkit.inventory.Mirrors;

/** Inventories. Where the items come from is in {@link Mirrors}. */
public final class InventoryBridge {

    private InventoryBridge() {}

    public static void patch() {
        BridgePatcher.register(Inventory.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(HeldSlotAdvice.class).on(ElementMatchers.namedOneOf(
                "getSelectedSlot",
                "setSelectedSlot",
                "getSelectedItem",
                "setSelectedItem",
                "addAndPickItem",
                "pickSlot",
                "getSuitableHotbarSlot",
                "getSlotWithRemainingSpace",
                "removeFromSelected"
            ))));
        BridgePatcher.register(CraftInventoryPlayer.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(SetItemAdvice.class).on(
                ElementMatchers.named("setItem").and(ElementMatchers.takesArguments(int.class, ItemStack.class))
            )));
    }

    public static final class HeldSlotAdvice {
        @Advice.OnMethodEnter
        public static void onEnter(@Advice.This Inventory inventory) {
            Mirrors.refresh(inventory);
        }
    }

    /** Paper sends the slot to the client at once. Here the server does that when it has taken the item. */
    public static final class SetItemAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(
            @Advice.This CraftInventoryPlayer inventory,
            @Advice.Argument(0) int index,
            @Advice.Argument(1) ItemStack item
        ) {
            if (index < 0 || index > Inventory.SLOT_OFFHAND) return false;
            inventory.getInventory().setItem(index, CraftItemStack.asNMSCopy(item));
            return true;
        }
    }
}
