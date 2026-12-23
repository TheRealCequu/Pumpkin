package phynix.probe;

import java.util.Map;
import java.util.TreeMap;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.block.Container;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;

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
