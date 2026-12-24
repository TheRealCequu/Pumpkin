package phynix.probe;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.title.Title;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.OfflinePlayer;
import org.bukkit.Statistic;
import org.bukkit.entity.Player;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.attribute.Attribute;
import org.bukkit.event.Event;
import org.bukkit.event.entity.FoodLevelChangeEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerAdvancementDoneEvent;
import org.bukkit.event.player.PlayerBedEnterEvent;
import org.bukkit.event.player.PlayerItemConsumeEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerResourcePackStatusEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.messaging.Messenger;
import org.bukkit.scoreboard.Criteria;
import org.bukkit.scoreboard.DisplaySlot;
import org.bukkit.scoreboard.Objective;
import org.bukkit.scoreboard.Scoreboard;

/** Players, their state and what plugins do to them. */
final class PlayerProbe {
    private final Probe probe;
    private final Map<String, PermissionAttachment> granted = new HashMap<>();

    PlayerProbe(Probe probe) {
        this.probe = probe;
    }

    void register(Map<String, Action> actions) {
        actions.put("players", call -> Bukkit.getOnlinePlayers());
        actions.put("player", call -> {
            Player player = call.player(0);
            Map<String, Object> state = new LinkedHashMap<>();
            state.put("name", player.getName());
            state.put("at", player.getLocation());
            state.put("health", player.getHealth());
            state.put("food", player.getFoodLevel());
            state.put("level", player.getLevel());
            state.put("gameMode", player.getGameMode());
            state.put("op", player.isOp());
            state.put("online", player.isOnline());
            state.put("displayName", player.displayName());
            state.put("locale", player.locale().toString());
            state.put("viewDistance", player.getClientViewDistance());
            return state;
        });
        // The names of those that a selector of the console finds.
        actions.put("select", call -> Bukkit.selectEntities(Bukkit.getConsoleSender(), call.word(0)).stream()
            .map(found -> found.getName()).sorted().toList());
        // How exhausted the player is, now and after some time in which only the main thread is busy.
        actions.put("exhaustionWhileBusy", call -> {
            float before = call.player(0).getExhaustion();
            Thread.sleep(Long.parseLong(call.word(1)));
            return List.of(before, call.player(0).getExhaustion());
        });
        actions.put("permission", call -> call.player(0).hasPermission(call.word(1)));
        // PLAYER and permissions, which come on top of those of other plugins.
        actions.put("grant", call -> {
            var attachment = granted.computeIfAbsent(call.player(0).getName(), name -> call.player(0).addAttachment(probe));
            for (int index = 1; call.has(index); index++) {
                attachment.setPermission(call.word(index), true);
            }
            call.player(0).updateCommands();
            return "granted";
        });
        actions.put("deny", call -> {
            granted.computeIfAbsent(call.player(0).getName(), name -> call.player(0).addAttachment(probe))
                .setPermission(call.word(1), false);
            return "denied";
        });
        actions.put("ungrant", call -> {
            granted.remove(call.player(0).getName()).remove();
            call.player(0).updateCommands();
            return "gone";
        });
        actions.put("op", call -> {
            call.player(0).setOp(Boolean.parseBoolean(call.word(1)));
            return call.player(0).isOp();
        });
        actions.put("teleport", call -> call.player(0).teleport(call.location(1)));
        actions.put("game-mode", call -> {
            call.player(0).setGameMode(GameMode.valueOf(call.word(1)));
            return call.player(0).getGameMode();
        });
        actions.put("tell", call -> {
            call.player(0).sendMessage(Component.text(call.rest(1)));
            return "told";
        });
        actions.put("show", call -> {
            Player player = call.player(0);
            player.sendMessage(Component.text("a message"));
            player.sendActionBar(Component.text("an action bar"));
            player.showTitle(Title.title(Component.text("a title"), Component.text("a subtitle")));
            player.sendPlayerListHeaderAndFooter(Component.text("a header"), Component.text("a footer"));
            return "shown";
        });
        actions.put("say", call -> {
            call.player(0).chat(call.rest(1));
            return "said";
        });
        // Somebody who is not here, found by the name and then by the UUID alone.
        actions.put("gone-player", call -> {
            OfflinePlayer named = Bukkit.getOfflinePlayer(call.word(0));
            OfflinePlayer player = Bukkit.getOfflinePlayer(named.getUniqueId());
            Map<String, Object> state = new LinkedHashMap<>();
            state.put("online", player.isOnline());
            state.put("name", player.getName());
            state.put("playedBefore", named.hasPlayedBefore());
            state.put("listed", Arrays.asList(Bukkit.getOfflinePlayers()).contains(player));
            if (!player.hasPlayedBefore()) return state;
            Location place = player.getLocation();
            state.put("place", List.of(place.getWorld().getName(), place.getBlockX(), place.getBlockY(), place.getBlockZ()));
            state.put("mark", player.getPersistentDataContainer().get(Journal.MARK, PersistentDataType.INTEGER));
            long now = System.currentTimeMillis();
            state.put("times", player.getFirstPlayed() <= player.getLastSeen()
                && now - player.getFirstPlayed() < 600_000 && now - player.getLastSeen() < 600_000);
            return state;
        });
        // What the player of an event is at this moment.
        actions.put("presence", call -> {
            Player player = Recorder.player(call.event());
            Map<String, Object> state = new LinkedHashMap<>();
            state.put("event", call.event().getClass().getSimpleName());
            state.put("name", player.getName());
            state.put("online", player.isOnline());
            state.put("found", Bukkit.getPlayer(player.getUniqueId()) == player);
            state.put("listed", Bukkit.getOnlinePlayers().contains(player));
            state.put("playedBefore", player.hasPlayedBefore());
            return state;
        });
        actions.put("refuse", call -> {
            ((PlayerLoginEvent) call.event()).disallow(PlayerLoginEvent.Result.KICK_OTHER, Component.text(call.rest(0)));
            return "refused";
        });
        actions.put("join-message", call -> {
            ((PlayerJoinEvent) call.event()).joinMessage(call.has(0) ? Component.text(call.rest(0)) : null);
            return "set";
        });
        actions.put("quit-message", call -> {
            ((PlayerQuitEvent) call.event()).quitMessage(call.has(0) ? Component.text(call.rest(0)) : null);
            return "set";
        });
        actions.put("chat-format", call -> {
            AsyncPlayerChatEvent event = (AsyncPlayerChatEvent) call.event();
            event.setFormat("[probe] %1$s: %2$s");
            event.setMessage(event.getMessage().toUpperCase(java.util.Locale.ROOT));
            return event.getFormat();
        });
        actions.put("chat-without", call -> {
            Player player = call.player(0);
            return ((AsyncPlayerChatEvent) call.event()).getRecipients().remove(player);
        });
        actions.put("teleport-to", call -> {
            ((PlayerTeleportEvent) call.event()).setTo(call.location(0));
            return "changed";
        });
        actions.put("hide", call -> {
            call.player(0).hidePlayer(Bukkit.getPluginManager().getPlugin("Probe"), call.player(1));
            return call.player(0).canSee(call.player(1));
        });
        actions.put("show-again", call -> {
            call.player(0).showPlayer(Bukkit.getPluginManager().getPlugin("Probe"), call.player(1));
            return call.player(0).canSee(call.player(1));
        });
        actions.put("list-name", call -> {
            call.player(0).playerListName(Component.text(call.rest(1)));
            return call.player(0).playerListName();
        });
        actions.put("store", call -> {
            var data = call.player(0).getPersistentDataContainer();
            data.set(new NamespacedKey(Bukkit.getPluginManager().getPlugin("Probe"), "word"), PersistentDataType.STRING, call.word(1));
            return "stored";
        });
        actions.put("stored", call -> call.player(0).getPersistentDataContainer()
            .get(new NamespacedKey(Bukkit.getPluginManager().getPlugin("Probe"), "word"), PersistentDataType.STRING));
        actions.put("played", call -> {
            Player player = call.player(0);
            return Map.of("first", player.getFirstPlayed(), "last", player.getLastPlayed());
        });
        actions.put("respawn-at", call -> {
            call.player(0).setRespawnLocation(call.location(1), true);
            return call.player(0).getRespawnLocation();
        });
        actions.put("set", call -> {
            Player player = call.player(0);
            switch (call.word(1)) {
                case "food" -> player.setFoodLevel(Integer.parseInt(call.word(2)));
                case "level" -> player.setLevel(Integer.parseInt(call.word(2)));
                case "exp" -> player.setExp(Float.parseFloat(call.word(2)));
                case "flight" -> player.setAllowFlight(Boolean.parseBoolean(call.word(2)));
                case "flying" -> player.setFlying(Boolean.parseBoolean(call.word(2)));
                default -> throw new IllegalArgumentException(call.word(1));
            }
            return List.of(player.getFoodLevel(), player.getLevel(), player.getExp(), player.getAllowFlight(), player.isFlying());
        });
        actions.put("deny-block", call -> {
            ((PlayerInteractEvent) call.event()).setUseInteractedBlock(Event.Result.DENY);
            return "denied";
        });
        actions.put("deny-item", call -> {
            ((PlayerInteractEvent) call.event()).setUseItemInHand(Event.Result.DENY);
            return "denied";
        });
        actions.put("clicked", call -> {
            PlayerInteractEvent event = (PlayerInteractEvent) call.event();
            return event.getAction() + " " + event.getHand() + " " + event.getBlockFace()
                + " " + (event.getClickedBlock() == null ? null : event.getClickedBlock().getType())
                + " " + (event.getItem() == null ? null : event.getItem().getType());
        });
        actions.put("move-to", call -> {
            ((PlayerMoveEvent) call.event()).setTo(call.location(0));
            return "changed";
        });
        actions.put("leave-behind", call -> {
            ((PlayerItemConsumeEvent) call.event()).setReplacement(new ItemStack(Material.matchMaterial(call.word(0)), call.number(1)));
            return "set";
        });
        actions.put("food-to", call -> {
            ((FoodLevelChangeEvent) call.event()).setFoodLevel(call.number(0));
            return "set";
        });
        actions.put("die-with", call -> {
            PlayerDeathEvent event = (PlayerDeathEvent) call.event();
            var drops = event.getDrops().stream().map(item -> item.getAmount() + " " + item.getType()).toList();
            event.setKeepInventory(true);
            event.getDrops().clear();
            event.setShouldDropExperience(false);
            event.setNewLevel(call.number(0));
            event.deathMessage(Component.text("what a pity"));
            return Map.of("drops", drops, "cause", event.getDamageSource().getDamageType().getKey().asString(), "exp", event.getDroppedExp());
        });
        // Players who never get hungry.
        actions.put("feed", call -> {
            var event = (org.bukkit.event.entity.FoodLevelChangeEvent) call.event();
            Player player = (Player) event.getEntity();
            event.setCancelled(true);
            player.setFoodLevel(20);
            player.setSaturation(20);
            return event.getFoodLevel();
        });
        actions.put("too-many", call -> {
            PlayerDeathEvent event = (PlayerDeathEvent) call.event();
            event.getDrops().add(new ItemStack(Material.GOLD_NUGGET, 150));
            event.deathMessage(Component.text("so much gold"));
            return event.getDrops().size();
        });
        actions.put("echo-channel", call -> {
            Plugin plugin = Bukkit.getPluginManager().getPlugin("Probe");
            Messenger messenger = Bukkit.getMessenger();
            messenger.registerOutgoingPluginChannel(plugin, call.word(0));
            messenger.registerIncomingPluginChannel(plugin, call.word(0), (channel, player, data) ->
                player.sendPluginMessage(plugin, channel, ("echo " + new String(data, StandardCharsets.UTF_8)).getBytes(StandardCharsets.UTF_8)));
            return "listening to it";
        });
        actions.put("channels", call -> new java.util.TreeSet<>(call.player(0).getListeningPluginChannels()));
        actions.put("pack", call -> {
            call.player(0).addResourcePack(UUID.fromString(call.word(1)), "http://localhost/pack.zip", new byte[20], null, false);
            return "sent";
        });
        actions.put("pack-status", call -> ((PlayerResourcePackStatusEvent) call.event()).getStatus().name());
        actions.put("condition", call -> {
            Player player = call.player(0);
            player.getAttribute(Attribute.MAX_HEALTH).setBaseValue(call.number(1));
            player.setHealth(call.number(2));
            if (call.words().length > 3) {
                PotionEffectType type = PotionEffectType.getByName(call.word(3));
                player.addPotionEffect(new PotionEffect(type, call.number(4), call.number(5)));
                player.setAbsorptionAmount(0);
                player.setFallDistance(Float.parseFloat(call.word(6)));
            } else {
                for (PotionEffect effect : player.getActivePotionEffects()) player.removePotionEffect(effect.getType());
                player.setFallDistance(0);
            }
            return List.of(player.getAttribute(Attribute.MAX_HEALTH).getValue(), player.getHealth(),
                player.getActivePotionEffects().stream()
                    .map(effect -> effect.getType().getKey().getKey() + " " + effect.getAmplifier() + " " + effect.getDuration()).toList(),
                player.getFallDistance());
        });
        actions.put("advancement", call -> {
            PlayerAdvancementDoneEvent event = (PlayerAdvancementDoneEvent) call.event();
            event.message(Component.text(call.word(0)));
            return event.getAdvancement().getKey().asString();
        });
        // Whoever gets this advancement goes to a place.
        actions.put("advanced-to", call -> {
            PlayerAdvancementDoneEvent event = (PlayerAdvancementDoneEvent) call.event();
            String key = event.getAdvancement().getKey().getKey();
            return key.equals(call.word(0)) ? key + " " + event.getPlayer().teleport(call.location(1)) : key;
        });
        actions.put("bed", call -> {
            PlayerBedEnterEvent event = (PlayerBedEnterEvent) call.event();
            event.setCancelled(true);
            return event.getBedEnterResult() + " " + event.getBed().getType();
        });
        actions.put("hand-raised", call -> List.of(call.player(0).isHandRaised(), call.player(0).isBlocking()));
        actions.put("asleep", call -> call.player(0).isSleeping());
        actions.put("board", call -> {
            Scoreboard board = Bukkit.getScoreboardManager().getNewScoreboard();
            Objective objective = board.registerNewObjective(call.word(1), Criteria.DUMMY, Component.text("Board"));
            objective.setDisplaySlot(DisplaySlot.SIDEBAR);
            objective.getScore("line").setScore(3);
            call.player(0).setScoreboard(board);
            return "shown";
        });
        actions.put("statistic", call -> {
            Player player = call.player(0);
            player.incrementStatistic(Statistic.JUMP, call.number(1));
            player.setStatistic(Statistic.MINE_BLOCK, Material.STONE, call.number(1) + 1);
            return List.of(player.getStatistic(Statistic.JUMP), player.getStatistic(Statistic.MINE_BLOCK, Material.STONE),
                player.getStatistic(Statistic.LEAVE_GAME));
        });
        actions.put("kick", call -> {
            call.player(0).kick(Component.text(call.rest(1)));
            return "kicked";
        });
        actions.put("other-mode", call -> {
            Player player = call.player(0);
            player.setGameMode(player.getGameMode() == GameMode.CREATIVE ? GameMode.SURVIVAL : GameMode.CREATIVE);
            return player.getGameMode();
        });
        actions.put("nap", call -> {
            Thread.sleep(call.number(0));
            return "awake";
        });
        actions.put("save", call -> {
            call.player(0).saveData();
            return "saved";
        });
        actions.put("total-experience", call -> {
            call.player(0).setTotalExperience(call.number(1));
            return call.player(0).getTotalExperience();
        });
        actions.put("respawn", call -> {
            call.player(0).spigot().respawn();
            return "asked";
        });
        // Like packet plugins: a handler in the connection that asks the player something for every packet, while
        // other threads send and the main thread changes the player.
        actions.put("offline-id", call -> Bukkit.getOfflinePlayer(call.word(0)).getUniqueId().toString());
        // It stays there, as those of scoreboards and holograms do. Packet libraries also put a channel of their own there.
        actions.put("hook-packets", call -> {
            channel(call.player(0)).pipeline().addBefore(
                "packet_handler", "probe-hook", new io.netty.channel.ChannelDuplexHandler());
            Object connection = connection(call.player(0));
            connection.getClass().getField("channel").set(connection, new io.netty.channel.embedded.EmbeddedChannel());
            return "hooked";
        });
        actions.put("refuse-login", call -> {
            ((org.bukkit.event.player.AsyncPlayerPreLoginEvent) call.event()).disallow(
                org.bukkit.event.player.AsyncPlayerPreLoginEvent.Result.KICK_BANNED, Component.text("not you"));
            return "refused";
        });
        actions.put("packet-plugin", call -> {
            Player player = call.player(0);
            var channel = channel(player);
            channel.pipeline().addBefore("packet_handler", "probe", new io.netty.channel.ChannelDuplexHandler() {
                @Override
                public void write(io.netty.channel.ChannelHandlerContext context, Object packet, io.netty.channel.ChannelPromise promise) throws Exception {
                    Thread.sleep(1);
                    player.getLevel();
                    super.write(context, packet, promise);
                }
            });
            var senders = new java.util.ArrayList<Thread>();
            for (int index = 0; index < 4; index++) {
                Thread sender = new Thread(() -> {
                    for (int message = 0; message < 50; message++) {
                        player.sendMessage("packet");
                    }
                });
                sender.start();
                senders.add(sender);
            }
            for (int level = 0; senders.stream().anyMatch(Thread::isAlive); level++) {
                player.setLevel(level % 20);
                // This one sends the client a packet itself.
                player.setWalkSpeed(level % 2 == 0 ? 0.1f : 0.2f);
            }
            channel.pipeline().remove("probe");
            return "through";
        });
    }

    private static io.netty.channel.Channel channel(Player player) throws ReflectiveOperationException {
        return (io.netty.channel.Channel) field(connection(player), "channel");
    }

    private static Object connection(Player player) throws ReflectiveOperationException {
        Object handle = player.getClass().getMethod("getHandle").invoke(player);
        return field(field(handle, "connection"), "connection");
    }

    private static Object field(Object object, String name) throws ReflectiveOperationException {
        for (Class<?> type = object.getClass(); type != null; type = type.getSuperclass()) {
            for (var field : type.getDeclaredFields()) {
                if (field.getName().equals(name)) {
                    field.setAccessible(true);
                    return field.get(object);
                }
            }
        }
        throw new NoSuchFieldException(name);
    }
}
