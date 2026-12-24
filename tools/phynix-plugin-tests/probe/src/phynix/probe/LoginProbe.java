package phynix.probe;

import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.entity.Player;
import org.bukkit.event.Cancellable;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.entity.FoodLevelChangeEvent;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerDropItemEvent;
import org.bukkit.event.player.PlayerInteractEntityEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerItemConsumeEvent;
import org.bukkit.event.player.PlayerItemHeldEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.Plugin;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;

/** What login, combat log and vanish plugins do, all in one place. */
final class LoginProbe {
    private final Plugin plugin;
    private final Map<String, Listener> running = new ConcurrentHashMap<>();

    private volatile String movedOut;

    LoginProbe(Plugin plugin) {
        this.plugin = plugin;
    }

    void register(Map<String, Action> actions) {
        actions.put("login-guard", call -> start("login", new LoginGuard(call.location(0))));
        actions.put("combat-log", call -> start("combat", new CombatLog(call.word(0))));
        actions.put("vanish", call -> start("vanish", new Vanish(call.word(0))));
        actions.put("border", call -> start("border", new Border(call.number(0), call.word(1))));
        // Whoever leaves goes to another world and then to a place, slowly.
        actions.put("move-out", call -> start("move-out", new Listener() {
            private final Location first = new Location(call.world(0), 0, 100, 0);
            private final Location last = call.location(1);

            @EventHandler
            public void quit(PlayerQuitEvent event) throws InterruptedException {
                Player player = event.getPlayer();
                Thread.sleep(700);
                movedOut = player.teleport(first) + " " + player.teleport(last);
            }
        }));
        actions.put("moved-out", call -> movedOut);
        actions.put("remove-seat", call -> start("seat", new Listener() {
            @EventHandler
            public void quit(PlayerQuitEvent event) {
                event.getPlayer().getVehicle().remove();
            }
        }));
        actions.put("guard-off", call -> {
            HandlerList.unregisterAll(running.remove(call.word(0)));
            return "off";
        });
    }

    private String start(String name, Listener listener) {
        Bukkit.getPluginManager().registerEvents(listener, plugin);
        running.put(name, listener);
        return "on";
    }

    private record Limbo(Location place, GameMode mode, float walkSpeed, float flySpeed, boolean flight, ItemStack[] items) { }

    /** Whoever joins can do nothing until "/login secret". */
    private final class LoginGuard implements Listener {
        private final Map<UUID, Limbo> waiting = new ConcurrentHashMap<>();
        private final Location spawn;

        LoginGuard(Location spawn) {
            this.spawn = spawn;
        }

        private boolean waits(Object who) {
            return who instanceof Player player && waiting.containsKey(player.getUniqueId());
        }

        private void deny(Object who, Cancellable event) {
            if (waits(who)) {
                event.setCancelled(true);
            }
        }

        @EventHandler(priority = EventPriority.LOWEST)
        public void join(PlayerJoinEvent event) {
            Player player = event.getPlayer();
            waiting.put(player.getUniqueId(), new Limbo(player.getLocation(), player.getGameMode(), player.getWalkSpeed(),
                player.getFlySpeed(), player.getAllowFlight(), player.getInventory().getContents()));
            player.getInventory().clear();
            player.setGameMode(GameMode.SURVIVAL);
            player.setAllowFlight(false);
            player.setWalkSpeed(0);
            player.setFlySpeed(0);
            player.addPotionEffect(new PotionEffect(PotionEffectType.BLINDNESS, 20 * 60, 1));
            player.teleport(spawn);
            player.sendMessage("Please log in with /login");
        }

        private void release(Player player) {
            Limbo limbo = waiting.remove(player.getUniqueId());
            if (limbo == null) {
                return;
            }
            player.removePotionEffect(PotionEffectType.BLINDNESS);
            player.setWalkSpeed(limbo.walkSpeed());
            player.setFlySpeed(limbo.flySpeed());
            player.setGameMode(limbo.mode());
            player.setAllowFlight(limbo.flight());
            player.getInventory().setContents(limbo.items());
            player.teleport(limbo.place());
        }

        @EventHandler(priority = EventPriority.LOWEST)
        public void command(PlayerCommandPreprocessEvent event) {
            Player player = event.getPlayer();
            if (!waits(player)) {
                return;
            }
            event.setCancelled(true);
            String[] words = event.getMessage().split(" ");
            if (!words[0].equals("/login")) {
                player.sendMessage("Log in first");
                return;
            }
            boolean right = words.length > 1 && words[1].equals("secret");
            Bukkit.getScheduler().runTaskAsynchronously(plugin, () -> Bukkit.getScheduler().runTask(plugin, () -> {
                if (right) {
                    release(player);
                }
                player.sendMessage(right ? "Logged in" : "Wrong password");
            }));
        }

        @EventHandler
        public void quit(PlayerQuitEvent event) {
            release(event.getPlayer());
        }

        @EventHandler
        public void move(PlayerMoveEvent event) {
            Location from = event.getFrom();
            Location to = event.getTo();
            if (waits(event.getPlayer()) && (from.getX() != to.getX() || from.getZ() != to.getZ())) {
                event.setTo(from);
            }
        }

        @EventHandler
        public void chat(AsyncPlayerChatEvent event) {
            deny(event.getPlayer(), event);
            event.getRecipients().removeIf(this::waits);
        }

        @EventHandler
        public void interact(PlayerInteractEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void interact(PlayerInteractEntityEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void dig(BlockBreakEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void place(BlockPlaceEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void drop(PlayerDropItemEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void hold(PlayerItemHeldEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void eat(PlayerItemConsumeEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void swap(PlayerSwapHandItemsEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void pick(EntityPickupItemEvent event) {
            deny(event.getEntity(), event);
        }

        @EventHandler
        public void open(InventoryOpenEvent event) {
            deny(event.getPlayer(), event);
        }

        @EventHandler
        public void click(InventoryClickEvent event) {
            deny(event.getWhoClicked(), event);
        }

        @EventHandler
        public void hunger(FoodLevelChangeEvent event) {
            deny(event.getEntity(), event);
        }

        @EventHandler
        public void hurt(EntityDamageEvent event) {
            deny(event.getEntity(), event);
            if (event instanceof EntityDamageByEntityEvent hit) {
                deny(hit.getDamager(), event);
            }
        }
    }

    /** Nobody goes east of a line. */
    private static final class Border implements Listener {
        private final int line;
        private final String how;

        Border(int line, String how) {
            this.line = line;
            this.how = how;
        }

        @EventHandler
        public void move(PlayerMoveEvent event) {
            if (event.getTo().getX() < line) {
                return;
            }
            switch (how) {
                case "cancel" -> event.setCancelled(true);
                case "back" -> event.setTo(event.getFrom());
                case "from" -> event.getPlayer().teleport(event.getFrom());
                case "kill" -> event.getPlayer().setHealth(0);
                default -> event.getPlayer().teleport(event.getFrom().clone().add(-3, 0, 0));
            }
        }
    }

    /** Whoever was hit and leaves dies, and may not use commands before. */
    private static final class CombatLog implements Listener {
        private final Set<UUID> fighting = ConcurrentHashMap.newKeySet();
        private final String how;

        CombatLog(String how) {
            this.how = how;
        }

        @EventHandler(ignoreCancelled = true)
        public void hit(EntityDamageByEntityEvent event) {
            if (event.getEntity() instanceof Player victim && event.getDamager() instanceof Player attacker) {
                fighting.add(victim.getUniqueId());
                fighting.add(attacker.getUniqueId());
            }
        }

        @EventHandler
        public void command(PlayerCommandPreprocessEvent event) {
            if (fighting.contains(event.getPlayer().getUniqueId())) {
                event.setCancelled(true);
                event.getPlayer().sendMessage("Not in a fight");
            }
        }

        @EventHandler
        public void quit(PlayerQuitEvent event) {
            if (fighting.remove(event.getPlayer().getUniqueId())) {
                switch (how) {
                    case "hit" -> event.getPlayer().damage(1000);
                    case "command" -> Bukkit.dispatchCommand(
                        Bukkit.getConsoleSender(), "minecraft:kill " + event.getPlayer().getName());
                    default -> event.getPlayer().setHealth(0);
                }
                event.quitMessage(Component.text(event.getPlayer().getName() + " ran away"));
            }
        }
    }

    /** One player nobody else may notice. */
    private final class Vanish implements Listener {
        private final String name;

        Vanish(String name) {
            this.name = name;
        }

        @EventHandler
        public void join(PlayerJoinEvent event) {
            Player player = event.getPlayer();
            if (player.getName().equals(name)) {
                event.joinMessage(null);
                for (Player other : Bukkit.getOnlinePlayers()) {
                    if (other != player) {
                        other.hidePlayer(plugin, player);
                    }
                }
                return;
            }
            Player hidden = Bukkit.getPlayerExact(name);
            if (hidden != null) {
                player.hidePlayer(plugin, hidden);
            }
        }

        @EventHandler
        public void quit(PlayerQuitEvent event) {
            if (event.getPlayer().getName().equals(name)) {
                event.quitMessage(null);
            }
        }

        @EventHandler
        public void pick(EntityPickupItemEvent event) {
            if (event.getEntity().getName().equals(name)) {
                event.setCancelled(true);
            }
        }
    }
}
