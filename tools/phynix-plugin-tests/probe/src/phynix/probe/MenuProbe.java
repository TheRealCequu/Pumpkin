package phynix.probe;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.entity.Entity;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.Item;
import org.bukkit.entity.Player;
import org.bukkit.event.Cancellable;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.event.inventory.InventoryInteractEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.player.PlayerAttemptPickupItemEvent;
import org.bukkit.event.player.PlayerDropItemEvent;
import org.bukkit.event.player.PlayerPickupArrowEvent;
import org.bukkit.event.player.PlayerPickupItemEvent;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.MenuType;

/** Menus of a plugin, and what it does while a player clicks in them. */
final class MenuProbe implements Listener {
    private final Map<String, Inventory> menus = new ConcurrentHashMap<>();
    /** What happened to each player since somebody asked. */
    private final Map<String, List<String>> logs = new ConcurrentHashMap<>();
    private final Map<String, List<String>> itemLogs = new ConcurrentHashMap<>();
    /** "PLAYER click", "PLAYER close" and so on to what the plugin does then. */
    private final Map<String, Action.Call> rules = new ConcurrentHashMap<>();

    MenuProbe(Probe probe) {
        Bukkit.getPluginManager().registerEvents(this, probe);
    }

    void register(Map<String, Action> actions) {
        // menu NAME SIZE|TYPE TITLE
        actions.put("menu", call -> {
            Component title = Component.text(call.rest(2));
            menus.put(call.word(0), Character.isDigit(call.word(1).charAt(0))
                ? Bukkit.createInventory(null, call.number(1), title)
                : Bukkit.createInventory(null, InventoryType.valueOf(call.word(1)), title));
            return true;
        });
        // Any inventory: menu:NAME, player:NAME, ender:NAME, block:WORLD:X:Y:Z
        actions.put("menu-open", call -> describe(call.player(0).openInventory(ItemProbe.inventory(call.word(1), menus))));
        actions.put("menu-slots", call -> ItemProbe.slots(menus.get(call.word(0))));
        actions.put("menu-set", call -> {
            menus.get(call.word(0)).setItem(call.number(1), stack(call.word(2), call.number(3)));
            return true;
        });
        actions.put("menu-viewers", call -> menus.get(call.word(0)).getViewers().stream().map(HumanEntity::getName).toList());
        actions.put("table", call -> {
            Player player = call.player(0);
            return describe(switch (call.word(1)) {
                case "workbench" -> player.openWorkbench(null, true);
                case "anvil" -> player.openAnvil(null, true);
                case "anvil-view" -> {
                    InventoryView view = MenuType.ANVIL.create(player, Component.text("Rename"));
                    player.openInventory(view);
                    yield player.getOpenInventory();
                }
                default -> throw new IllegalArgumentException(call.word(1));
            });
        });
        actions.put("view", call -> {
            InventoryView view = call.player(0).getOpenInventory();
            return describe(view) + ", cursor " + text(view.getCursor());
        });
        actions.put("view-slot", call -> {
            InventoryView view = call.player(0).getOpenInventory();
            if (call.has(2)) view.setItem(call.number(1), stack(call.word(2), call.number(3)));
            return text(view.getItem(call.number(1)));
        });
        actions.put("view-cursor", call -> {
            call.player(0).setItemOnCursor(stack(call.word(1), call.number(2)));
            return text(call.player(0).getItemOnCursor());
        });
        actions.put("menu-close", call -> {
            call.player(0).closeInventory();
            return describe(call.player(0).getOpenInventory());
        });
        // on PLAYER open|click|drag|close|drop|attempt|pickup|arrow|swap WHAT...   Without WHAT nothing happens any more.
        actions.put("on", call -> {
            String key = call.word(0) + " " + call.word(1);
            if (call.has(2)) {
                rules.put(key, new Action.Call(null, call.rest(2).split(" ")));
            } else {
                rules.remove(key);
            }
            return true;
        });
        actions.put("menu-log", call -> taken(logs, call.word(0)));
        actions.put("item-log", call -> taken(itemLogs, call.word(0)));
    }

    /** The lines since the last time. */
    private static List<String> taken(Map<String, List<String>> logs, String player) {
        List<String> log = logs.remove(player);
        return log == null ? List.of() : new ArrayList<>(log);
    }

    @EventHandler
    public void onOpen(InventoryOpenEvent event) {
        log(event.getPlayer(), "open " + describe(event.getView()));
        Action.Call rule = rules.get(event.getPlayer().getName() + " open");
        if (rule == null) return;
        switch (rule.word(0)) {
            case "cancel" -> event.setCancelled(true);
            case "title" -> event.titleOverride(Component.text(rule.rest(1)));
            default -> act(event.getPlayer(), rule);
        }
    }

    @EventHandler
    public void onClick(InventoryClickEvent event) {
        Inventory clicked = event.getClickedInventory();
        log(event.getWhoClicked(), event.getEventName().replace("Event", "") + " " + event.getClick() + " " + event.getAction()
            + " " + event.getSlotType() + " raw " + event.getRawSlot() + " slot " + event.getSlot()
            + " in " + (clicked == null ? "nothing" : clicked.getType())
            + ": " + text(event.getCurrentItem()) + ", cursor " + text(event.getCursor())
            + (event.getHotbarButton() < 0 ? "" : ", key " + event.getHotbarButton()));
        act(event, "click");
    }

    @EventHandler
    public void onDrag(InventoryDragEvent event) {
        Map<Integer, String> items = new TreeMap<>();
        event.getNewItems().forEach((slot, item) -> items.put(slot, text(item)));
        log(event.getWhoClicked(), "drag " + event.getType() + " " + text(event.getOldCursor())
            + " to " + items + ", cursor " + text(event.getCursor()));
        act(event, "drag");
    }

    @EventHandler
    public void onClose(InventoryCloseEvent event) {
        log(event.getPlayer(), "close " + describe(event.getView()) + " " + event.getReason());
        Action.Call rule = rules.get(event.getPlayer().getName() + " close");
        if (rule != null) act(event.getPlayer(), rule);
    }

    @EventHandler
    public void onDrop(PlayerDropItemEvent event) {
        logItem(event.getPlayer(), "drop " + text(event.getItemDrop().getItemStack())
            + ", hand " + text(event.getPlayer().getInventory().getItemInMainHand()));
        act(event.getPlayer(), "drop", event, event.getItemDrop());
    }

    @EventHandler
    public void onAttempt(PlayerAttemptPickupItemEvent event) {
        // It comes each tick.
        String line = "attempt " + text(event.getItem().getItemStack()) + " left " + event.getRemaining();
        List<String> log = itemLogs.get(event.getPlayer().getName());
        if (log == null || !log.contains(line)) logItem(event.getPlayer(), line);
        act(event.getPlayer(), "attempt", event, event.getItem());
    }

    @EventHandler
    @SuppressWarnings("deprecation")
    public void onPlayerPickup(PlayerPickupItemEvent event) {
        logItem(event.getPlayer(), "player-pickup left " + event.getRemaining());
    }

    @EventHandler
    public void onPickup(EntityPickupItemEvent event) {
        if (!(event.getEntity() instanceof Player player)) return;
        logItem(player, "pickup left " + event.getRemaining());
        act(player, "pickup", event, event.getItem());
    }

    @EventHandler
    public void onArrow(PlayerPickupArrowEvent event) {
        logItem(event.getPlayer(), "arrow " + event.getArrow().getType() + " " + text(event.getItem().getItemStack())
            + " left " + event.getRemaining());
        act(event.getPlayer(), "arrow", event, event.getItem());
    }

    @EventHandler
    public void onSwap(PlayerSwapHandItemsEvent event) {
        logItem(event.getPlayer(), "swap to main " + text(event.getMainHandItem()) + ", off " + text(event.getOffHandItem()));
        Action.Call rule = rules.get(event.getPlayer().getName() + " swap");
        if (rule == null) return;
        switch (rule.word(0)) {
            case "cancel" -> event.setCancelled(true);
            case "main" -> event.setMainHandItem(stack(rule.word(1), rule.number(2)));
            case "off" -> event.setOffHandItem(stack(rule.word(1), rule.number(2)));
            default -> act(event.getPlayer(), rule);
        }
    }

    private void act(Player player, String kind, Cancellable event, Item item) {
        Action.Call rule = rules.get(player.getName() + " " + kind);
        if (rule == null) return;
        switch (rule.word(0)) {
            case "cancel" -> event.setCancelled(true);
            case "item" -> item.setItemStack(stack(rule.word(1), rule.number(2)));
            case "remove" -> item.remove();
            // Takes the last place that the item could go back to.
            case "cancel-full" -> {
                event.setCancelled(true);
                player.getInventory().setItemInMainHand(stack("bedrock", 64));
            }
            default -> act(player, rule);
        }
    }

    private void act(InventoryInteractEvent event, String kind) {
        Action.Call rule = rules.get(event.getWhoClicked().getName() + " " + kind);
        if (rule == null) return;
        switch (rule.word(0)) {
            case "cancel" -> event.setCancelled(true);
            // Cancels a click only in the menu itself, as most plugins do.
            case "cancel-top" -> {
                InventoryClickEvent click = (InventoryClickEvent) event;
                if (click.getRawSlot() < event.getView().getTopInventory().getSize()) event.setCancelled(true);
            }
            case "current" -> ((InventoryClickEvent) event).setCurrentItem(stack(rule.word(1), rule.number(2)));
            case "cursor" -> {
                if (event instanceof InventoryDragEvent drag) {
                    drag.setCursor(stack(rule.word(1), rule.number(2)));
                } else {
                    event.getView().setCursor(stack(rule.word(1), rule.number(2)));
                }
            }
            default -> act(event.getWhoClicked(), rule);
        }
    }

    private void act(HumanEntity player, Action.Call rule) {
        switch (rule.word(0)) {
            case "close" -> player.closeInventory();
            case "open" -> player.openInventory(menus.get(rule.word(1)));
            case "kick" -> ((Player) player).kick(Component.text("out"));
            case "rename" -> ((Entity) player.getOpenInventory().getTopInventory().getHolder()).customName(Component.text(rule.word(1)));
            case "fill" -> menus.get(rule.word(1)).setItem(rule.number(2), stack(rule.word(3), rule.number(4)));
            default -> throw new IllegalArgumentException(rule.word(0));
        }
    }

    private void logItem(Player player, String line) {
        log(itemLogs, player, line);
    }

    private void log(HumanEntity player, String line) {
        log(logs, player, line);
    }

    private static void log(Map<String, List<String>> logs, HumanEntity player, String line) {
        logs.computeIfAbsent(player.getName(), key -> java.util.Collections.synchronizedList(new ArrayList<>())).add(line);
    }

    private static ItemStack stack(String item, int count) {
        return count == 0 ? null : new ItemStack(Material.matchMaterial(item), count);
    }

    private static String text(ItemStack stack) {
        return stack == null || stack.isEmpty() ? "nothing" : stack.getAmount() + " " + stack.getType().getKey().getKey();
    }

    private static String describe(InventoryView view) {
        return view == null ? "no view" : view.getType() + " " + view.getTopInventory().getSize() + " "
            + PlainTextComponentSerializer.plainText().serialize(view.title());
    }
}
