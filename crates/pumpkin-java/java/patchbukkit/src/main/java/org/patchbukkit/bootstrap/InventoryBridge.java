package org.patchbukkit.bootstrap;

import java.util.List;
import java.util.OptionalInt;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.bytebuddy.matcher.ElementMatchers;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.MenuProvider;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.inventory.CartographyTableMenu;
import net.minecraft.world.inventory.CraftingMenu;
import net.minecraft.world.inventory.EnchantmentMenu;
import net.minecraft.world.inventory.GrindstoneMenu;
import net.minecraft.world.inventory.InventoryMenu;
import net.minecraft.world.inventory.ItemCombinerMenu;
import net.minecraft.world.inventory.LoomMenu;
import net.minecraft.world.inventory.MerchantContainer;
import net.minecraft.world.inventory.MerchantMenu;
import net.minecraft.world.inventory.SmithingMenu;
import net.minecraft.world.inventory.StonecutterMenu;
import org.bukkit.craftbukkit.entity.CraftHumanEntity;
import org.bukkit.craftbukkit.entity.CraftLivingEntity;
import org.bukkit.craftbukkit.inventory.CraftInventoryPlayer;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.inventory.Screens;
import patchbukkit.events.EventsCalls;
import patchbukkit.events.RegisterEventRequest;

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
        BridgePatcher.register(CraftLivingEntity.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(ForbidPickupAdvice.class).on(ElementMatchers.named("setCanPickupItems"))));
        patchScreens();
    }

    /** Only the event of a pickup asks whether a player may pick up, so the server has to send it now. */
    public static final class ForbidPickupAdvice {
        @Advice.OnMethodExit
        public static void onExit(@Advice.This CraftLivingEntity entity, @Advice.Argument(0) boolean allowed) {
            if (!allowed && entity instanceof CraftHumanEntity) InventoryBridge.wantPickups();
        }
    }

    public static void wantPickups() {
        EventsCalls.registerEvent(RegisterEventRequest.newBuilder()
            .setEventType(EntityPickupItemEvent.class.getName())
            .build());
    }

    private static void patchScreens() {
        BridgePatcher.register(ServerPlayer.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(OpenMenuAdvice.class).on(ElementMatchers.named("openMenu")))
            .visit(Advice.to(OpenMountAdvice.class).on(ElementMatchers.namedOneOf("openHorseInventory", "openNautilusInventory")))
            .visit(Advice.to(CloseAdvice.class).on(
                ElementMatchers.named("closeContainer").and(ElementMatchers.takesArguments(InventoryCloseEvent.Reason.class))
            )));
        BridgePatcher.register(CraftHumanEntity.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(OpenCustomAdvice.class).on(ElementMatchers.named("openCustomInventory")))
            .visit(Advice.to(OpenViewAdvice.class).on(
                ElementMatchers.named("openInventory").and(ElementMatchers.takesArguments(InventoryView.class))
            )));
        BridgePatcher.register(AbstractContainerMenu.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(GetCursorAdvice.class).on(ElementMatchers.named("getCarried")))
            .visit(Advice.to(SetCursorAdvice.class).on(ElementMatchers.named("setCarried")))
            .visit(Advice.to(ClickAdvice.class).on(ElementMatchers.named("clicked")))
            .visit(Advice.to(SkipAdvice.class).on(ElementMatchers.named("slotsChanged"))));
        BridgePatcher.register(MerchantContainer.class, "InventoryBridge", builder -> builder
            .visit(Advice.to(SkipAdvice.class).on(ElementMatchers.named("updateSellItem"))));
        for (Class<?> menu : RESULTS) {
            BridgePatcher.register(menu, "InventoryBridge", builder -> builder
                .visit(Advice.to(SkipAdvice.class).on(ElementMatchers.named("slotsChanged"))));
        }
    }

    /** The menus that work out a result when a slot changes. The server does that. */
    private static final List<Class<?>> RESULTS = List.of(
        CartographyTableMenu.class,
        CraftingMenu.class,
        EnchantmentMenu.class,
        GrindstoneMenu.class,
        InventoryMenu.class,
        ItemCombinerMenu.class,
        LoomMenu.class,
        MerchantMenu.class,
        SmithingMenu.class,
        StonecutterMenu.class
    );

    public static final class SkipAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            return true;
        }
    }

    public static final class OpenMenuAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static OptionalInt onEnter(@Advice.This ServerPlayer player, @Advice.Argument(0) MenuProvider provider) {
            return Screens.open(player, provider);
        }

        @Advice.OnMethodExit
        public static void onExit(@Advice.Enter OptionalInt window, @Advice.Return(readOnly = false) OptionalInt returned) {
            returned = window;
        }
    }

    public static final class OpenMountAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(
            @Advice.This ServerPlayer player,
            @Advice.Argument(value = 0, typing = Assigner.Typing.DYNAMIC) Object mount
        ) {
            Screens.openMount(player, (Entity) mount);
            return true;
        }
    }

    public static final class OpenCustomAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(
            @Advice.Argument(0) org.bukkit.inventory.Inventory inventory,
            @Advice.Argument(1) ServerPlayer player
        ) {
            Screens.open(player, inventory);
            return true;
        }
    }

    public static final class OpenViewAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.This CraftHumanEntity human, @Advice.Argument(0) InventoryView view) {
            Screens.open((ServerPlayer) human.getHandle(), view);
            return true;
        }
    }

    public static final class CloseAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(@Advice.This ServerPlayer player, @Advice.Argument(0) InventoryCloseEvent.Reason reason) {
            Screens.close(player, reason);
            return true;
        }
    }

    public static final class GetCursorAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static net.minecraft.world.item.ItemStack onEnter(@Advice.This AbstractContainerMenu menu) {
            return Screens.cursor(menu);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter net.minecraft.world.item.ItemStack cursor,
            @Advice.Return(readOnly = false) net.minecraft.world.item.ItemStack returned
        ) {
            if (cursor != null) returned = cursor;
        }
    }

    public static final class SetCursorAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter(
            @Advice.This AbstractContainerMenu menu,
            @Advice.Argument(0) net.minecraft.world.item.ItemStack cursor
        ) {
            return Screens.setCursor(menu, cursor);
        }
    }

    public static final class ClickAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            Screens.clicked();
            return true;
        }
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
