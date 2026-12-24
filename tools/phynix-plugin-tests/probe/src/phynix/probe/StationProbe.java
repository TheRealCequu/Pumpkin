package phynix.probe;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.block.Block;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Entity;
import org.bukkit.event.Cancellable;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.CrafterCraftEvent;
import org.bukkit.event.enchantment.EnchantItemEvent;
import org.bukkit.event.enchantment.PrepareItemEnchantEvent;
import org.bukkit.event.inventory.BrewEvent;
import org.bukkit.event.inventory.BrewingStandFuelEvent;
import org.bukkit.event.inventory.FurnaceBurnEvent;
import org.bukkit.event.inventory.FurnaceExtractEvent;
import org.bukkit.event.inventory.FurnaceSmeltEvent;
import org.bukkit.event.inventory.FurnaceStartSmeltEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.inventory.PrepareAnvilEvent;
import org.bukkit.event.inventory.PrepareGrindstoneEvent;
import org.bukkit.event.inventory.PrepareInventoryResultEvent;
import org.bukkit.event.inventory.PrepareItemCraftEvent;
import org.bukkit.event.inventory.PrepareSmithingEvent;
import org.bukkit.event.inventory.TradeSelectEvent;
import org.bukkit.event.player.PlayerTakeLecternBookEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Recipe;

/** Crafting tables, anvils, furnaces and the like, and what a plugin does with their results. */
final class StationProbe implements Listener {
    /** What happened at each player or block since somebody asked. */
    private final Map<String, List<String>> logs = new ConcurrentHashMap<>();
    /** "PLACE craft", "PLACE burn" and so on to what the plugin does then. */
    private final Map<String, Action.Call> rules = new ConcurrentHashMap<>();

    StationProbe(Probe probe) {
        Bukkit.getPluginManager().registerEvents(this, probe);
    }

    void register(Map<String, Action> actions) {
        // station-on PLAYER|X:Y:Z KIND WHAT...   Without WHAT nothing happens any more.
        actions.put("station-on", call -> {
            String key = call.word(0) + " " + call.word(1);
            if (call.has(2)) {
                rules.put(key, new Action.Call(null, call.rest(2).split(" ")));
            } else {
                rules.remove(key);
            }
            return true;
        });
        // station-put PLAYER SLOT ITEM COUNT [SLOT ITEM COUNT...], into the open menu
        actions.put("station-put", call -> {
            for (int word = 1; call.has(word); word += 3) {
                call.player(0).getOpenInventory().getTopInventory().setItem(call.number(word),
                    new ItemStack(Material.matchMaterial(call.word(word + 1)), call.number(word + 2)));
            }
            return true;
        });
        // station-enchantments PLAYER SLOT, of the open menu
        actions.put("station-enchantments", call -> {
            Map<String, Integer> enchantments = new TreeMap<>();
            call.player(0).getOpenInventory().getItem(call.number(1)).getEnchantments()
                .forEach((enchantment, level) -> enchantments.put(enchantment.getKey().getKey(), level));
            return enchantments;
        });
        // The lines since the last time.
        actions.put("station-log", call -> {
            List<String> log = logs.remove(call.word(0));
            return log == null ? List.of() : new ArrayList<>(log);
        });
    }

    @EventHandler
    public void onCraft(PrepareItemCraftEvent event) {
        Recipe recipe = event.getRecipe();
        Action.Call rule = rule(event.getView().getPlayer().getName(), "craft", (recipe == null ? "no recipe" : text(recipe.getResult()))
            + ", result " + text(event.getInventory().getResult()) + (event.isRepair() ? ", repair" : ""));
        if (rule != null && recipe != null) event.getInventory().setResult(stack(rule));
    }

    @EventHandler
    public void onAnvil(PrepareAnvilEvent event) {
        Action.Call rule = rule(event.getView().getPlayer().getName(), "anvil", text(event.getResult())
            + " called " + event.getView().getRenameText() + " for " + event.getView().getRepairCost());
        if (rule == null || event.getResult() == null) return;
        if (rule.word(0).equals("cost")) {
            event.getView().setRepairCost(rule.number(1));
        } else {
            event.setResult(stack(rule));
        }
    }

    @EventHandler
    public void onGrindstone(PrepareGrindstoneEvent event) {
        Action.Call rule = rule(event.getView().getPlayer().getName(), "grindstone", text(event.getResult()));
        if (rule != null && event.getResult() != null) event.setResult(stack(rule));
    }

    @EventHandler
    public void onSmithing(PrepareSmithingEvent event) {
        Action.Call rule = rule(event.getView().getPlayer().getName(), "smithing", text(event.getResult()));
        if (rule != null) event.setResult(stack(rule));
    }

    /** The other menus have an event of their own below this one. */
    @EventHandler
    public void onResult(PrepareInventoryResultEvent event) {
        String kind = switch (event.getInventory().getType()) {
            case STONECUTTER -> "stonecutter";
            case LOOM -> "loom";
            case CARTOGRAPHY -> "cartography";
            default -> null;
        };
        if (kind == null) return;
        Action.Call rule = rule(event.getView().getPlayer().getName(), kind, text(event.getResult()));
        if (rule == null || event.getResult() == null) return;
        event.setResult(rule.word(0).equals("double") ? event.getResult().asQuantity(event.getResult().getAmount() * 2) : stack(rule));
    }

    @EventHandler
    public void onTrade(TradeSelectEvent event) {
        Action.Call rule = rule(event.getWhoClicked().getName(), "trade", event.getIndex() + " of "
            + event.getMerchant().getRecipeCount() + ", " + event.getInventory().getType());
        if (rule != null) cancelled(event, rule);
    }

    @EventHandler
    public void onBook(PlayerTakeLecternBookEvent event) {
        Action.Call rule = rule(event.getPlayer().getName(), "book", text(event.getBook()) + " at " + place(event.getLectern().getBlock()));
        if (rule != null) cancelled(event, rule);
    }

    @EventHandler
    public void onRecipe(com.destroystokyo.paper.event.player.PlayerRecipeBookClickEvent event) {
        Action.Call rule = rule(event.getPlayer().getName(), "recipe", event.getRecipe() + (event.isMakeAll() ? ", all" : ""));
        if (rule == null || cancelled(event, rule)) return;
        event.setMakeAll(rule.word(0).equals("all"));
    }

    @EventHandler
    public void onRecipe(org.bukkit.event.player.PlayerRecipeBookClickEvent event) {
        rule(event.getPlayer().getName(), "old-recipe", text(event.getRecipe().getResult()) + (event.isShiftClick() ? ", all" : ""));
    }

    @EventHandler
    public void onCrafter(CrafterCraftEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "crafter", text(event.getResult()) + " with " + event.getRecipe().getKey());
        if (rule != null && !cancelled(event, rule)) event.setResult(stack(rule));
    }

    @EventHandler
    public void onOffers(PrepareItemEnchantEvent event) {
        long offers = Arrays.stream(event.getOffers()).filter(offer -> offer != null).count();
        Action.Call rule = rule(event.getEnchanter().getName(), "offers", offers + " for " + text(event.getItem())
            + ", " + event.getEnchantmentBonus() + " shelves, " + event.getEnchantBlock().getType().getKey().getKey());
        if (rule == null || cancelled(event, rule) || offers == 0) return;
        event.getOffers()[0].setCost(rule.number(1));
        event.getOffers()[0].setEnchantment(Enchantment.LOOTING);
        event.getOffers()[0].setEnchantmentLevel(3);
        event.getOffers()[2] = null;
    }

    @EventHandler
    public void onEnchant(EnchantItemEvent event) {
        Action.Call rule = rule(event.getEnchanter().getName(), "enchant", text(event.getItem()) + ", button " + event.whichButton()
            + ", needs " + event.getExpLevelCost() + ", shows " + event.getEnchantmentHint().getKey().getKey() + " " + event.getLevelHint()
            + ", has it " + event.getEnchantsToAdd().containsKey(event.getEnchantmentHint()));
        if (rule == null || cancelled(event, rule)) return;
        if (rule.word(0).equals("cost")) {
            event.setExpLevelCost(rule.number(1));
            return;
        }
        event.getEnchantsToAdd().clear();
        event.getEnchantsToAdd().put(Enchantment.LOOTING, 7);
    }

    @EventHandler
    public void onBurn(FurnaceBurnEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "burn", text(event.getFuel()) + " for " + event.getBurnTime());
        if (rule == null || cancelled(event, rule)) return;
        event.setBurnTime(rule.number(1));
        event.setConsumeFuel(false);
    }

    @EventHandler
    public void onStart(FurnaceStartSmeltEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "start", text(event.getSource()) + " with "
            + event.getRecipe().getKey() + " in " + event.getTotalCookTime());
        if (rule != null) event.setTotalCookTime(rule.number(0));
    }

    @EventHandler
    public void onSmelt(FurnaceSmeltEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "smelt", text(event.getSource()) + " to " + text(event.getResult())
            + " with " + event.getRecipe().getKey());
        if (rule != null && !cancelled(event, rule)) event.setResult(stack(rule));
    }

    @EventHandler
    public void onExtract(FurnaceExtractEvent event) {
        Action.Call rule = rule(event.getPlayer().getName(), "extract", event.getItemAmount() + " "
            + event.getItemType().getKey().getKey() + " at " + place(event.getBlock()));
        if (rule != null) event.setExpToDrop(rule.number(0));
    }

    @EventHandler
    public void onFuel(BrewingStandFuelEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "fuel", text(event.getFuel()) + " for " + event.getFuelPower());
        if (rule == null || cancelled(event, rule)) return;
        event.setFuelPower(rule.number(1));
        event.setConsuming(false);
    }

    @EventHandler
    public void onBrew(BrewEvent event) {
        Action.Call rule = rule(place(event.getBlock()), "brew", event.getResults().stream().map(StationProbe::text).toList()
            + " of " + text(event.getContents().getIngredient()) + ", fuel " + event.getFuelLevel());
        if (rule != null && !cancelled(event, rule)) event.getResults().set(0, stack(rule));
    }

    @EventHandler
    public void onMove(InventoryMoveItemEvent event) {
        Action.Call rule = rule(place(event.getSource()), "move", text(event.getItem()) + " from "
            + event.getSource().getType() + " " + event.getSource().getSize() + " to " + event.getDestination().getType()
            + " " + event.getDestination().getSize() + ", by " + event.getInitiator().getType());
        if (rule != null && !cancelled(event, rule)) event.setItem(rule.word(0).equals("nothing") ? new ItemStack(Material.AIR) : stack(rule));
    }

    @EventHandler
    public void onSuck(InventoryPickupItemEvent event) {
        Action.Call rule = rule(place(event.getInventory()), "suck", text(event.getItem().getItemStack()) + " into "
            + event.getInventory().getType());
        if (rule != null && !cancelled(event, rule)) event.getItem().setItemStack(stack(rule));
    }

    /** The block of an inventory, or "cart". */
    private static String place(Inventory inventory) {
        return inventory.getHolder(false) instanceof Entity ? "cart" : place(inventory.getLocation().getBlock());
    }

    /** Writes the line down and says what the plugin does now. */
    private Action.Call rule(String place, String kind, String line) {
        logs.computeIfAbsent(place, key -> Collections.synchronizedList(new ArrayList<>())).add(kind + " " + line);
        return rules.get(place + " " + kind);
    }

    private static boolean cancelled(Cancellable event, Action.Call rule) {
        event.setCancelled(rule.word(0).equals("cancel"));
        return event.isCancelled();
    }

    private static String place(Block block) {
        return block.getX() + ":" + block.getY() + ":" + block.getZ();
    }

    private static ItemStack stack(Action.Call rule) {
        return rule.word(0).equals("nothing") ? null : new ItemStack(Material.matchMaterial(rule.word(0)), rule.number(1));
    }

    private static String text(ItemStack stack) {
        return stack == null || stack.isEmpty() ? "nothing" : stack.getAmount() + " " + stack.getType().getKey().getKey();
    }
}
