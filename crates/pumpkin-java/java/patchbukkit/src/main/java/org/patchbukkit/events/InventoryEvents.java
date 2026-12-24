package org.patchbukkit.events;

import com.destroystokyo.paper.event.inventory.PrepareResultEvent;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.logging.Logger;
import net.kyori.adventure.text.Component;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.WorldlyContainerHolder;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.inventory.AbstractCraftingMenu;
import net.minecraft.world.inventory.AnvilMenu;
import net.minecraft.world.inventory.GrindstoneMenu;
import net.minecraft.world.inventory.LecternMenu;
import net.minecraft.world.inventory.MerchantMenu;
import net.minecraft.world.inventory.SmithingMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.crafting.CraftingInput;
import net.minecraft.world.item.crafting.CraftingRecipe;
import net.minecraft.world.item.crafting.RecipeHolder;
import net.minecraft.world.item.crafting.RecipeType;
import net.minecraft.world.item.crafting.RepairItemRecipe;
import net.minecraft.world.level.block.entity.CrafterBlockEntity;
import org.bukkit.Bukkit;
import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.block.Block;
import org.bukkit.block.BrewingStand;
import org.bukkit.craftbukkit.block.CraftBlock;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.inventory.CraftInventory;
import org.bukkit.craftbukkit.inventory.CraftInventoryCrafting;
import org.bukkit.craftbukkit.inventory.CraftInventoryLectern;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.craftbukkit.util.CraftNamespacedKey;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.enchantments.EnchantmentOffer;
import org.bukkit.entity.AbstractArrow;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.Event.Result;
import org.bukkit.event.block.CrafterCraftEvent;
import org.bukkit.event.enchantment.EnchantItemEvent;
import org.bukkit.event.enchantment.PrepareItemEnchantEvent;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.inventory.BrewEvent;
import org.bukkit.event.inventory.BrewingStandFuelEvent;
import org.bukkit.event.inventory.FurnaceBurnEvent;
import org.bukkit.event.inventory.FurnaceExtractEvent;
import org.bukkit.event.inventory.FurnaceSmeltEvent;
import org.bukkit.event.inventory.FurnaceStartSmeltEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryCreativeEvent;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.inventory.InventoryType.SlotType;
import org.bukkit.event.inventory.PrepareAnvilEvent;
import org.bukkit.event.inventory.PrepareGrindstoneEvent;
import org.bukkit.event.inventory.PrepareItemCraftEvent;
import org.bukkit.event.inventory.PrepareSmithingEvent;
import org.bukkit.event.inventory.TradeSelectEvent;
import org.bukkit.event.player.PlayerAttemptPickupItemEvent;
import org.bukkit.event.player.PlayerDropItemEvent;
import org.bukkit.event.player.PlayerPickupArrowEvent;
import org.bukkit.event.player.PlayerPickupItemEvent;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.event.player.PlayerTakeLecternBookEvent;
import org.bukkit.inventory.CookingRecipe;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.Recipe;
import org.bukkit.inventory.view.AnvilView;
import org.bukkit.inventory.view.EnchantmentView;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.inventory.Screens;
import patchbukkit.entity.EntityState;
import patchbukkit.events.Container;
import patchbukkit.events.EnchantmentLevel;
import patchbukkit.events.Event;
import patchbukkit.events.MenuResultEvent;
import patchbukkit.inventory.BlockPlace;
import patchbukkit.inventory.Slot;

/** Events of inventories. src/events/inventory.rs is the other half. */
final class InventoryEvents {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");

    private static final int OUTSIDE = -999;

    private InventoryEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case INVENTORY_OPEN -> open(event.getInventoryOpen());
            case INVENTORY_CLOSE -> close(event.getInventoryClose());
            case INVENTORY_CLICK -> click(event.getInventoryClick(), event.getCancelled());
            case INVENTORY_DRAG -> drag(event.getInventoryDrag());
            case INVENTORY_CREATIVE -> creative(event.getInventoryCreative(), event.getCancelled());
            case PLAYER_DROP_ITEM -> {
                var data = event.getPlayerDropItem();
                yield new Fired(new PlayerDropItemEvent(Convert.player(data.getPlayerUuid()), item(data.getItem())));
            }
            case PLAYER_ATTEMPT_PICKUP_ITEM -> {
                var data = event.getPlayerAttemptPickupItem();
                yield new Fired(new PlayerAttemptPickupItemEvent(
                    Convert.player(data.getPlayerUuid()), item(data.getItem()), data.getRemaining()));
            }
            case ENTITY_PICKUP_ITEM -> pickup(event.getEntityPickupItem(), event.getCancelled());
            case PLAYER_PICKUP_ARROW -> pickupArrow(event.getPlayerPickupArrow());
            case PLAYER_SWAP_HAND_ITEMS -> swapHands(event.getPlayerSwapHandItems());
            case MENU_RESULT -> menuResult(event.getMenuResult());
            case TRADE_SELECT -> selectTrade(event.getTradeSelect());
            case PLAYER_TAKE_LECTERN_BOOK -> takeBook(event.getPlayerTakeLecternBook());
            case PLAYER_RECIPE_BOOK_CLICK -> recipeBook(event.getPlayerRecipeBookClick(), event.getCancelled());
            case CRAFTER_CRAFT -> crafter(event.getCrafterCraft());
            case PREPARE_ITEM_ENCHANT -> prepareEnchant(event.getPrepareItemEnchant());
            case ENCHANT_ITEM -> enchant(event.getEnchantItem());
            case FURNACE_BURN -> burn(event.getFurnaceBurn());
            case FURNACE_START_SMELT -> startSmelt(event.getFurnaceStartSmelt());
            case FURNACE_SMELT -> smelt(event.getFurnaceSmelt());
            case FURNACE_EXTRACT -> extract(event.getFurnaceExtract());
            case BREW -> brew(event.getBrew());
            case BREWING_STAND_FUEL -> brewingFuel(event.getBrewingStandFuel());
            case INVENTORY_MOVE_ITEM -> moveItem(event.getInventoryMoveItem());
            case INVENTORY_PICKUP_ITEM -> new Fired(new InventoryPickupItemEvent(
                container(event.getInventoryPickupItem().getContainer()),
                (Item) ShadowEntities.of(event.getInventoryPickupItem().getItem()).getBukkitEntity()));
            default -> null;
        };
    }

    private static Item item(EntityState state) {
        return (Item) ShadowEntities.of(state).getBukkitEntity();
    }

    /** As in ItemEntity.playerTouch: a player has an event of its own before that of all entities. */
    @SuppressWarnings("deprecation")
    private static Fired pickup(patchbukkit.events.EntityPickupItemEvent data, boolean cancelled) {
        LivingEntity entity = (LivingEntity) ShadowEntities.of(data.getEntity()).getBukkitEntity();
        Item item = item(data.getItem());
        boolean forbidden = cancelled || entity instanceof Player && !entity.getCanPickupItems();
        if (entity instanceof Player player) {
            PlayerPickupItemEvent own = new PlayerPickupItemEvent(player, item, data.getRemaining());
            own.setCancelled(forbidden);
            Bukkit.getPluginManager().callEvent(own);
            if (own.isCancelled()) return new Fired(null, answer -> answer.setCancelled(true));
        }
        EntityPickupItemEvent event = new EntityPickupItemEvent(entity, item, data.getRemaining());
        event.setCancelled(forbidden);
        return new Fired(event);
    }

    private static Fired pickupArrow(patchbukkit.events.PlayerPickupArrowEvent data) {
        Entity arrow = ShadowEntities.of(data.getArrow());
        // Only for the event, no world ever has it.
        ItemEntity item = new ItemEntity(
            arrow.level(), arrow.getX(), arrow.getY(), arrow.getZ(), Convert.item(data.getItem()));
        PlayerPickupArrowEvent event = new PlayerPickupArrowEvent(
            Convert.player(data.getPlayerUuid()), (Item) item.getBukkitEntity(), (AbstractArrow) arrow.getBukkitEntity());
        return new Fired(event, answer -> answer.getPlayerPickupArrowBuilder().setItem(Convert.item(item.getItem())));
    }

    private static Fired swapHands(patchbukkit.events.PlayerSwapHandItemsEvent data) {
        PlayerSwapHandItemsEvent event = new PlayerSwapHandItemsEvent(
            Convert.player(data.getPlayerUuid()),
            CraftItemStack.asBukkitCopy(Convert.item(data.getMainHand())),
            CraftItemStack.asBukkitCopy(Convert.item(data.getOffHand())));
        return new Fired(event, answer -> answer.getPlayerSwapHandItemsBuilder()
            .setMainHand(Convert.item(CraftItemStack.asNMSCopy(event.getMainHandItem())))
            .setOffHand(Convert.item(CraftItemStack.asNMSCopy(event.getOffHandItem()))));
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

    private static org.bukkit.inventory.ItemStack mirror(patchbukkit.itemstack.ItemStack item) {
        return CraftItemStack.asBukkitMirror(Convert.item(item));
    }

    private static patchbukkit.itemstack.ItemStack item(org.bukkit.inventory.ItemStack item) {
        return Convert.item(CraftItemStack.asNMSCopy(item));
    }

    private static Block block(BlockPlace place) {
        return Convert.world(place.getWorld()).getBlockAt(place.getX(), place.getY(), place.getZ());
    }

    /** As in CraftEventFactory.callPreCraftEvent and callPrepareResultEvent. */
    private static Fired menuResult(MenuResultEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.current(player, data.getWindow());
        if (menu instanceof AbstractCraftingMenu crafting) {
            CraftingRecipe recipe = Screens.findRecipe(player.level(), crafting.craftSlots);
            PrepareItemCraftEvent event = new PrepareItemCraftEvent(
                new CraftInventoryCrafting(crafting.craftSlots, crafting.resultSlots),
                menu.getBukkitView(),
                recipe instanceof RepairItemRecipe);
            return new Fired(event, answer -> answer.getMenuResultBuilder().setResult(item(event.getInventory().getResult())));
        }
        org.bukkit.inventory.ItemStack result = CraftItemStack.asBukkitCopy(Convert.item(data.getResult()));
        if (result.isEmpty()) result = null;
        PrepareResultEvent event = switch (menu) {
            case AnvilMenu anvil -> {
                anvil.itemName = data.hasItemName() ? data.getItemName() : null;
                anvil.cost.set(data.getRepairCost());
                yield new PrepareAnvilEvent((AnvilView) menu.getBukkitView(), result);
            }
            case GrindstoneMenu grindstone -> new PrepareGrindstoneEvent(menu.getBukkitView(), result);
            case SmithingMenu smithing -> new PrepareSmithingEvent(menu.getBukkitView(), result);
            default -> new PrepareResultEvent(menu.getBukkitView(), result);
        };
        return new Fired(event, answer -> {
            MenuResultEvent.Builder changed = answer.getMenuResultBuilder().setResult(item(event.getResult()));
            if (menu instanceof AnvilMenu anvil) changed.setRepairCost(anvil.cost.get());
        });
    }

    private static Fired selectTrade(patchbukkit.events.TradeSelectEvent data) {
        MerchantMenu menu = (MerchantMenu) Screens.current(player(data.getPlayerUuid()), data.getWindow());
        return new Fired(new TradeSelectEvent(menu.getBukkitView(), data.getIndex()));
    }

    /** As in LecternMenu.clickMenuButton. */
    private static Fired takeBook(patchbukkit.events.PlayerTakeLecternBookEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        LecternMenu menu = (LecternMenu) Screens.current(player, data.getWindow());
        CraftInventoryLectern inventory = (CraftInventoryLectern) menu.getBukkitView().getTopInventory();
        return new Fired(new PlayerTakeLecternBookEvent(player.getBukkitEntity(), inventory, inventory.getHolder()));
    }

    /** As in ServerGamePacketListenerImpl.handlePlaceRecipe. */
    private static Fired recipeBook(patchbukkit.events.PlayerRecipeBookClickEvent data, boolean cancelled) {
        ServerPlayer player = player(data.getPlayerUuid());
        NamespacedKey key = data.hasRecipe() ? NamespacedKey.fromString(data.getRecipe()) : null;
        if (key == null) {
            List<ItemStack> grid = data.getGridList().stream().map(Convert::item).toList();
            int width = grid.size() == 4 ? 2 : 3;
            key = recipe(player.level(), CraftingInput.of(width, grid.size() / width, grid))
                .map(recipe -> CraftNamespacedKey.fromMinecraft(recipe.id().identifier()))
                .orElseThrow(() -> new IllegalStateException("Java does not know this recipe"));
        }
        var first = new com.destroystokyo.paper.event.player.PlayerRecipeBookClickEvent(
            player.getBukkitEntity(), key, data.getMakeAll());
        first.setCancelled(cancelled);
        Bukkit.getPluginManager().callEvent(first);
        if (first.isCancelled()) return new Fired(null, answer -> answer.setCancelled(true));
        Recipe recipe = Bukkit.getRecipe(first.getRecipe());
        if (recipe == null) return new Fired(null, answer -> answer.setCancelled(true));
        var event = new org.bukkit.event.player.PlayerRecipeBookClickEvent(
            player.getBukkitEntity(), recipe, first.isMakeAll());
        NamespacedKey asked = key;
        return new Fired(event, answer -> {
            answer.getPlayerRecipeBookClickBuilder().setMakeAll(event.isShiftClick());
            if (((Keyed) event.getRecipe()).getKey().equals(asked)) return;
            // What the player clicked would be wrong too.
            answer.setCancelled(true);
            LOGGER.warning("A plugin chose another recipe for the recipe book. Phynix can't place that yet");
        });
    }

    /** As in CrafterBlock.dispenseFrom. */
    private static Fired crafter(patchbukkit.events.CrafterCraftEvent data) {
        CraftBlock block = (CraftBlock) block(data.getBlock());
        ServerLevel level = block.getCraftWorld().getHandle();
        CrafterBlockEntity crafter = (CrafterBlockEntity) level.getBlockEntity(block.getPosition());
        var recipe = recipe(level, crafter.asCraftInput())
            .orElseThrow(() -> new IllegalStateException("Java does not know what this crafter makes"));
        CrafterCraftEvent event = new CrafterCraftEvent(
            block, (org.bukkit.inventory.CraftingRecipe) recipe.toBukkitRecipe(), mirror(data.getResult()));
        return new Fired(event, answer -> answer.getCrafterCraftBuilder().setResult(item(event.getResult())));
    }

    private static Optional<RecipeHolder<CraftingRecipe>> recipe(ServerLevel level, CraftingInput grid) {
        return level.getServer().getRecipeManager().getRecipeFor(RecipeType.CRAFTING, grid, level);
    }

    private static Enchantment enchantment(EnchantmentLevel level) {
        return Registry.ENCHANTMENT.getOrThrow(NamespacedKey.fromString(level.getEnchantment()));
    }

    private static EnchantmentLevel level(Enchantment enchantment, int level) {
        return EnchantmentLevel.newBuilder().setEnchantment(enchantment.getKey().toString()).setLevel(level).build();
    }

    /** As in EnchantmentMenu.slotsChanged. */
    private static Fired prepareEnchant(patchbukkit.events.PrepareItemEnchantEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.current(player, data.getWindow());
        EnchantmentOffer[] offers = new EnchantmentOffer[data.getOffersCount()];
        for (int i = 0; i < offers.length; i++) {
            var offer = data.getOffers(i);
            if (!offer.hasEnchantment()) continue;
            EnchantmentLevel shown = offer.getEnchantment();
            offers[i] = new EnchantmentOffer(enchantment(shown), shown.getLevel(), offer.getCost());
        }
        PrepareItemEnchantEvent event = new PrepareItemEnchantEvent(
            player.getBukkitEntity(),
            (EnchantmentView) menu.getBukkitView(),
            block(data.getWindow().getPlace()),
            mirror(data.getItem()),
            offers,
            data.getBookshelfCount());
        return new Fired(event, answer -> {
            var changed = answer.getPrepareItemEnchantBuilder();
            for (int i = 0; i < offers.length; i++) {
                EnchantmentOffer offer = event.getOffers()[i];
                if (offer != null) {
                    changed.setOffers(i, patchbukkit.events.EnchantmentOffer.newBuilder()
                        .setCost(offer.getCost())
                        .setEnchantment(level(offer.getEnchantment(), offer.getEnchantmentLevel())));
                } else if (changed.getOffers(i).hasEnchantment()) {
                    changed.setOffers(i, patchbukkit.events.EnchantmentOffer.getDefaultInstance());
                }
            }
        });
    }

    /** As in EnchantmentMenu.clickMenuButton. */
    private static Fired enchant(patchbukkit.events.EnchantItemEvent data) {
        ServerPlayer player = player(data.getPlayerUuid());
        AbstractContainerMenu menu = Screens.current(player, data.getWindow());
        Map<Enchantment, Integer> enchantments = new HashMap<>();
        for (EnchantmentLevel added : data.getEnchantmentsList()) enchantments.put(enchantment(added), added.getLevel());
        EnchantItemEvent event = new EnchantItemEvent(
            player.getBukkitEntity(),
            menu.getBukkitView(),
            block(data.getWindow().getPlace()),
            mirror(data.getItem()),
            data.getExpLevelCost(),
            enchantments,
            enchantment(data.getHint()),
            data.getHint().getLevel(),
            data.getOption());
        return new Fired(event, answer -> {
            var changed = answer.getEnchantItemBuilder()
                .setItem(item(event.getItem()))
                .setExpLevelCost(event.getExpLevelCost())
                .clearEnchantments();
            event.getEnchantsToAdd().forEach((added, level) -> changed.addEnchantments(level(added, level)));
        });
    }

    private static Fired burn(patchbukkit.events.FurnaceBurnEvent data) {
        FurnaceBurnEvent event = new FurnaceBurnEvent(block(data.getBlock()), mirror(data.getFuel()), data.getBurnTime());
        return new Fired(event, answer -> answer.getFurnaceBurnBuilder()
            .setBurnTime(Math.max(0, event.getBurnTime()))
            .setIsBurning(event.isBurning())
            .setConsumesFuel(event.willConsumeFuel()));
    }

    private static CookingRecipe<?> cooking(String id) {
        return (CookingRecipe<?>) Bukkit.getRecipe(NamespacedKey.fromString(id));
    }

    private static Fired startSmelt(patchbukkit.events.FurnaceStartSmeltEvent data) {
        FurnaceStartSmeltEvent event = new FurnaceStartSmeltEvent(
            block(data.getBlock()), mirror(data.getSource()), cooking(data.getRecipe()), data.getCookingTime());
        return new Fired(event, answer -> answer.getFurnaceStartSmeltBuilder().setCookingTime(Math.max(0, event.getTotalCookTime())));
    }

    private static Fired smelt(patchbukkit.events.FurnaceSmeltEvent data) {
        FurnaceSmeltEvent event = new FurnaceSmeltEvent(
            block(data.getBlock()), mirror(data.getSource()), mirror(data.getResult()), cooking(data.getRecipe()));
        return new Fired(event, answer -> answer.getFurnaceSmeltBuilder().setResult(item(event.getResult())));
    }

    private static Fired extract(patchbukkit.events.FurnaceExtractEvent data) {
        ItemStack item = Convert.item(data.getItem());
        FurnaceExtractEvent event = new FurnaceExtractEvent(
            Convert.player(data.getPlayerUuid()), block(data.getBlock()), CraftItemStack.asBukkitCopy(item), item.getCount(), data.getExperience());
        return new Fired(event, answer -> answer.getFurnaceExtractBuilder().setExperience(event.getExpToDrop()));
    }

    private static Fired brew(patchbukkit.events.BrewEvent data) {
        List<org.bukkit.inventory.ItemStack> results = new ArrayList<>();
        for (var result : data.getResultsList()) results.add(mirror(result));
        Block block = block(data.getBlock());
        BrewEvent event = new BrewEvent(
            block, ((BrewingStand) block.getState(false)).getInventory(), results, data.getFuelLevel());
        return new Fired(event, answer -> {
            var changed = answer.getBrewBuilder().clearResults();
            for (var result : results) changed.addResults(item(result));
        });
    }

    private static Fired brewingFuel(patchbukkit.events.BrewingStandFuelEvent data) {
        BrewingStandFuelEvent event = new BrewingStandFuelEvent(
            block(data.getBlock()), mirror(data.getFuel()), data.getFuelPower());
        return new Fired(event, answer -> answer.getBrewingStandFuelBuilder()
            .setFuelPower(Math.max(0, event.getFuelPower()))
            .setConsumesFuel(event.isConsuming()));
    }

    /** As in HopperBlockEntity.getInventory. */
    private static Inventory container(Container container) {
        if (container.hasEntity()) {
            return ((InventoryHolder) ShadowEntities.of(container.getEntity()).getBukkitEntity()).getInventory();
        }
        Block block = block(container.getBlock());
        if (block.getState(false) instanceof InventoryHolder holder) return holder.getInventory();
        // A composter is no block entity.
        CraftBlock place = (CraftBlock) block;
        if (place.getBlockState().getBlock() instanceof WorldlyContainerHolder holder) {
            return new CraftInventory(holder.getContainer(place.getBlockState(), place.getLevel(), place.getPosition()));
        }
        throw new IllegalStateException(block + " has no inventory");
    }

    private static Fired moveItem(patchbukkit.events.InventoryMoveItemEvent data) {
        InventoryMoveItemEvent event = new InventoryMoveItemEvent(
            container(data.getSource()), mirror(data.getItem()), container(data.getDestination()), data.getIsPushed());
        return new Fired(event, answer -> answer.getInventoryMoveItemBuilder().setItem(item(event.getItem())));
    }
}
