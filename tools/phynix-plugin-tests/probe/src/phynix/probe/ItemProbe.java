package phynix.probe;

import java.util.Map;
import java.util.TreeMap;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.block.Container;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.inventory.EntityEquipment;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.plugin.java.JavaPlugin;

/** Items with a mark, containers and a window that belongs to the plugin. */
final class ItemProbe implements Listener {
    /** A window without a block. Its items go back to the player when it closes. */
    private static final class Window implements InventoryHolder {
        private Inventory inventory;

        @Override
        public Inventory getInventory() {
            return inventory;
        }
    }

    ItemProbe(Probe probe) {
        Bukkit.getPluginManager().registerEvents(this, probe);
    }

    void register(Map<String, Action> actions) {
        actions.put("give", call -> amount(call.player(0).getInventory().addItem(
            item(call.word(1), call.number(2), call.number(3))).values()));
        // Returns how many the container has taken.
        actions.put("put", call -> {
            Container chest = (Container) call.block(0).getState();
            int count = call.number(6);
            return count - amount(chest.getInventory().addItem(item(call.word(4), call.number(5), count)).values());
        });
        actions.put("count", call -> count(((Container) call.block(0).getState(false)).getInventory()));
        actions.put("inventory", call -> count(call.player(0).getInventory()));
        actions.put("items", call -> call.player(0).getInventory().getContents());
        // The next ones take an inventory: player:NAME, ender:NAME or block:WORLD:X:Y:Z.
        actions.put("slot-set", call -> {
            ItemStack stack = call.number(3) == 0 ? null : new ItemStack(Material.matchMaterial(call.word(2)), call.number(3));
            inventory(call.word(0)).setItem(call.number(1), stack);
            return true;
        });
        actions.put("slots", call -> slots(inventory(call.word(0))));
        // Changes the item itself, now or some ticks later.
        actions.put("slot-amount", call -> {
            ItemStack stack = inventory(call.word(0)).getItem(call.number(1));
            Runnable change = () -> stack.setAmount(call.number(2));
            if (call.has(3)) {
                Bukkit.getScheduler().runTaskLater(JavaPlugin.getPlugin(Probe.class), change, call.number(3));
            } else {
                change.run();
            }
            return stack.getAmount();
        });
        actions.put("slot-add", call -> amount(inventory(call.word(0))
            .addItem(new ItemStack(Material.matchMaterial(call.word(1)), call.number(2))).values()));
        actions.put("slot-remove", call -> amount(inventory(call.word(0))
            .removeItem(new ItemStack(Material.matchMaterial(call.word(1)), call.number(2))).values()));
        // From one inventory into another one, both in the same event.
        actions.put("slot-move", call -> {
            Inventory from = inventory(call.word(0));
            Inventory to = inventory(call.word(2));
            to.setItem(call.number(3), from.getItem(call.number(1)));
            from.setItem(call.number(1), null);
            return slots(to);
        });
        actions.put("held", call -> {
            if (call.has(1)) {
                call.player(0).getInventory().setHeldItemSlot(call.number(1));
            }
            return call.player(0).getInventory().getHeldItemSlot() + " " + call.player(0).getInventory().getItemInMainHand().getType();
        });
        actions.put("wear", call -> {
            EntityEquipment equipment = nearest(call).getEquipment();
            equipment.setItem(EquipmentSlot.valueOf(call.word(4)), new ItemStack(Material.matchMaterial(call.word(5))));
            return true;
        });
        actions.put("worn", call -> nearest(call).getEquipment().getItem(EquipmentSlot.valueOf(call.word(4))).getType());
        actions.put("window", call -> {
            Window window = new Window();
            window.inventory = Bukkit.createInventory(window, 27, Component.text(call.word(1)));
            if (call.has(2)) {
                window.inventory.addItem(item(call.word(2), call.number(3), call.number(4)));
            }
            return call.player(0).openInventory(window.inventory) != null;
        });
        actions.put("open-block", call -> call.player(0)
            .openInventory(((Container) call.block(1).getState()).getInventory()) != null);
        actions.put("close", call -> {
            call.player(0).closeInventory();
            return call.player(0).getOpenInventory().getTopInventory();
        });
    }

    @EventHandler
    public void onClose(InventoryCloseEvent event) {
        if (event.getInventory().getHolder(false) instanceof Window) {
            HumanEntity player = event.getPlayer();
            for (ItemStack stack : event.getInventory().getContents()) {
                if (stack != null) {
                    player.getInventory().addItem(stack).values()
                        .forEach(rest -> player.getWorld().dropItem(player.getLocation(), rest));
                }
            }
            event.getInventory().clear();
        }
    }

    private static Inventory inventory(String name) {
        return inventory(name, Map.of());
    }

    static Inventory inventory(String name, Map<String, Inventory> menus) {
        String[] parts = name.split(":");
        return switch (parts[0]) {
            case "menu" -> menus.get(parts[1]);
            case "player" -> Bukkit.getPlayerExact(parts[1]).getInventory();
            case "ender" -> Bukkit.getPlayerExact(parts[1]).getEnderChest();
            case "entity" -> ((InventoryHolder) Bukkit.getEntity(UUID.fromString(parts[1]))).getInventory();
            case "block" -> ((Container) Bukkit.getWorld(parts[1])
                .getBlockAt(Integer.parseInt(parts[2]), Integer.parseInt(parts[3]), Integer.parseInt(parts[4]))
                .getState()).getInventory();
            default -> throw new IllegalArgumentException(name);
        };
    }

    /** What is in the slots that are not empty. */
    static Map<Integer, String> slots(Inventory inventory) {
        Map<Integer, String> slots = new TreeMap<>();
        for (int slot = 0; slot < inventory.getSize(); slot++) {
            ItemStack stack = inventory.getItem(slot);
            if (stack != null) {
                slots.put(slot, stack.getAmount() + " " + stack.getType().getKey().getKey());
            }
        }
        return slots;
    }

    private static LivingEntity nearest(Action.Call call) {
        return call.location(0).getNearbyLivingEntities(3, entity -> !(entity instanceof Player)).iterator().next();
    }

    private static ItemStack item(String name, int mark, int count) {
        ItemStack stack = new ItemStack(Material.matchMaterial(name), count);
        stack.editMeta(meta -> meta.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, mark));
        return stack;
    }

    private static int amount(Iterable<ItemStack> stacks) {
        int sum = 0;
        for (ItemStack stack : stacks) {
            sum += stack.getAmount();
        }
        return sum;
    }

    private static Map<Integer, Integer> count(Inventory inventory) {
        Map<Integer, Integer> marks = new TreeMap<>();
        for (ItemStack stack : inventory.getContents()) {
            if (Journal.mark(stack) != 0) {
                marks.merge(Journal.mark(stack), stack.getAmount(), Integer::sum);
            }
        }
        return marks;
    }
}
