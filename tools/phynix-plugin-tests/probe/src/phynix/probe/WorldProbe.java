package phynix.probe;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.CopyOnWriteArrayList;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.format.NamedTextColor;
import org.bukkit.Bukkit;
import org.bukkit.Chunk;
import org.bukkit.ChunkSnapshot;
import org.bukkit.GameRule;
import org.bukkit.HeightMap;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Particle;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.World;
import org.bukkit.WorldBorder;
import org.bukkit.WorldCreator;
import org.bukkit.block.Block;
import org.bukkit.block.Container;
import org.bukkit.block.Sign;
import org.bukkit.block.TileState;
import org.bukkit.block.sign.Side;
import org.bukkit.entity.Item;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockEvent;
import org.bukkit.event.block.BlockFertilizeEvent;
import org.bukkit.event.block.BlockFormEvent;
import org.bukkit.event.block.SignChangeEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.persistence.PersistentDataHolder;
import org.bukkit.persistence.PersistentDataType;

/** Worlds, chunks and blocks. */
record WorldProbe(Probe probe, List<String> arrived) {
    private static Map<String, String> data(PersistentDataHolder holder) {
        Map<String, String> data = new TreeMap<>();
        PersistentDataContainer container = holder.getPersistentDataContainer();
        container.getKeys().forEach(key -> data.put(key.toString(), container.get(key, PersistentDataType.STRING)));
        return data;
    }

    private static final List<GameRule<?>> RULES = List.of(
        GameRule.DO_DAYLIGHT_CYCLE, GameRule.KEEP_INVENTORY, GameRule.RANDOM_TICK_SPEED,
        GameRule.DO_WEATHER_CYCLE, GameRule.DO_IMMEDIATE_RESPAWN);

    WorldProbe(Probe probe) {
        this(probe, new CopyOnWriteArrayList<>());
    }

    private static Map<String, Object> values(Block block) {
        Map<String, Object> values = new TreeMap<>();
        values.put("data", block.getBlockData().getAsString());
        values.put("biome", block.getBiome().getKey().getKey());
        values.put("sky light", block.getLightFromSky());
        values.put("block light", block.getLightFromBlocks());
        for (HeightMap map : HeightMap.values()) {
            values.put(map.name(), block.getWorld().getHighestBlockYAt(block.getX(), block.getZ(), map));
        }
        return values;
    }

    /** Chunk and snapshot have to agree, so both are asked. A question alone does not load the chunk, {@code load} does. */
    private static Map<String, Object> values(World world, int x, int z, boolean load) {
        Map<String, Object> values = new TreeMap<>();
        values.put("generated", world.isChunkGenerated(x, z));
        values.put("loaded", world.isChunkLoaded(x, z));
        if (!load && !world.isChunkLoaded(x, z)) {
            return values;
        }
        Chunk chunk = world.getChunkAt(x, z);
        values.put("in the list", Arrays.asList(world.getLoadedChunks()).contains(chunk));
        values.put("tiles", Arrays.stream(chunk.getTileEntities())
            .map(tile -> tile.getType().getKey().getKey() + " " + (tile.getX() & 15) + " " + tile.getY() + " " + (tile.getZ() & 15))
            .sorted().toList());
        ChunkSnapshot snapshot = chunk.getChunkSnapshot(true, true, false, true);
        List<String> different = new ArrayList<>();
        Map<String, Integer> blocks = new TreeMap<>();
        for (int y = world.getMinHeight(); y < world.getMinHeight() + 48; y++) {
            for (int place = 0; place < 256; place++) {
                int blockX = place & 15;
                int blockZ = place >> 4;
                Block block = chunk.getBlock(blockX, y, blockZ);
                if (!block.getBlockData().equals(snapshot.getBlockData(blockX, y, blockZ))
                    || !block.getBiome().equals(snapshot.getBiome(blockX, y, blockZ))
                    || block.getLightFromSky() != snapshot.getBlockSkyLight(blockX, y, blockZ)
                    || block.getLightFromBlocks() != snapshot.getBlockEmittedLight(blockX, y, blockZ)) {
                    different.add(blockX + " " + y + " " + blockZ + " is " + values(block) + ", there "
                        + snapshot.getBlockData(blockX, y, blockZ).getAsString() + " " + snapshot.getBiome(blockX, y, blockZ).getKey()
                        + " " + snapshot.getBlockSkyLight(blockX, y, blockZ) + " " + snapshot.getBlockEmittedLight(blockX, y, blockZ));
                }
                if (!block.isEmpty()) {
                    blocks.merge(block.getType().getKey().getKey(), 1, Integer::sum);
                    if (!chunk.contains(block.getBlockData())) different.add("contains " + block.getType());
                }
            }
        }
        values.put("blocks", blocks);
        values.put("other than in the snapshot", different.stream().limit(5).toList());
        values.put("highest", snapshot.getHighestBlockYAt(0, 0));
        return values;
    }

    private static Map<String, String> contents(Block block) {
        return contents(((Container) block.getState()).getInventory());
    }

    private static Map<String, String> contents(Inventory inventory) {
        Map<String, String> items = new TreeMap<>();
        ItemStack[] contents = inventory.getContents();
        for (int slot = 0; slot < contents.length; slot++) {
            if (contents[slot] != null) {
                items.put(String.valueOf(slot), contents[slot].getAmount() + " " + contents[slot].getType().getKey().getKey());
            }
        }
        return items;
    }

    /** Time, weather, rules, border and spawn, as plugins read them. */
    private static Map<String, Object> settings(World world) {
        Map<String, Object> values = new TreeMap<>();
        values.put("time", world.getTime());
        values.put("full time", world.getFullTime());
        values.put("storm", world.hasStorm());
        values.put("thunder", world.isThundering());
        values.put("clear", world.isClearWeather());
        values.put("weather ends", world.getWeatherDuration());
        values.put("thunder ends", world.getThunderDuration());
        values.put("clear ends", world.getClearWeatherDuration());
        values.put("difficulty", world.getDifficulty().name());
        values.put("seed", world.getSeed());
        values.put("spawn", world.getSpawnLocation().toVector().toString() + " " + world.getSpawnLocation().getYaw());
        values.put("pvp", world.getPVP());
        values.put("auto save", world.isAutoSave());
        values.put("distances", List.of(world.getViewDistance(), world.getSimulationDistance()));
        values.put("forced", world.getForceLoadedChunks().stream().map(chunk -> chunk.getX() + " " + chunk.getZ()).sorted().toList());
        WorldBorder border = world.getWorldBorder();
        values.put("border", Arrays.asList(border.getCenter().getX(), border.getCenter().getZ(), border.getSize(),
            border.getDamageAmount(), border.getDamageBuffer(), border.getWarningDistance(), border.getWarningTimeTicks()));
        for (GameRule<?> rule : RULES) {
            values.put("rule " + rule.getKey().getKey(), world.getGameRuleValue(rule));
        }
        return values;
    }

    @SuppressWarnings("unchecked")
    private static <T> boolean rule(World world, GameRule<T> rule, String value) {
        return world.setGameRule(rule, (T) (rule.getType() == Boolean.class ? Boolean.valueOf(value) : Integer.valueOf(value)));
    }

    /** Calls a setter with values of the types it takes. */
    private static Object set(Object target, String name, List<String> words) throws ReflectiveOperationException {
        Method setter = Arrays.stream(target.getClass().getMethods())
            .filter(method -> method.getName().equals(name) && method.getParameterCount() == words.size()
                && Arrays.stream(method.getParameterTypes()).allMatch(type -> type.isPrimitive() || type.isEnum() || type == ItemStack.class))
            .findFirst().orElseThrow();
        Object[] values = new Object[words.size()];
        for (int index = 0; index < values.length; index++) {
            values[index] = value(setter.getParameterTypes()[index], words.get(index));
        }
        return setter.invoke(target, values);
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private static Object value(Class<?> type, String word) {
        if (type.isEnum()) return Enum.valueOf((Class<? extends Enum>) type, word);
        if (type == boolean.class) return Boolean.valueOf(word);
        if (type == int.class) return Integer.valueOf(word);
        if (type == long.class) return Long.valueOf(word);
        if (type == float.class) return Float.valueOf(word);
        if (type == double.class) return Double.valueOf(word);
        return new ItemStack(Material.matchMaterial(word));
    }

    void register(Map<String, Action> actions) {
        actions.put("worlds", call -> Bukkit.getWorlds());
        actions.put("create-world", call -> {
            WorldCreator creator = new WorldCreator(call.word(0));
            if (call.has(1)) creator.environment(World.Environment.valueOf(call.word(1)));
            World world = creator.createWorld();
            return world == null ? null : Map.of("name", world.getName(), "listed", Bukkit.getWorld(world.getName()) == world);
        });
        actions.put("world-folder", call -> call.world(0).getWorldFolder().getPath());
        actions.put("level-folders", call -> List.of(Bukkit.getServer().getLevelDirectory().toString(), Bukkit.getWorldContainer().getPath()));
        actions.put("unload-world", call -> Bukkit.unloadWorld(call.word(0), !call.has(1) || Boolean.parseBoolean(call.word(1))));
        actions.put("save-world", call -> {
            call.world(0).save();
            return "saved";
        });
        actions.put("block", call -> call.block(0).getBlockData().getAsString());
        actions.put("set-block", call -> {
            Block block = call.block(0);
            block.setBlockData(Bukkit.createBlockData(call.word(4)));
            return block.getBlockData().getAsString();
        });
        // Without physics the neighbours stay as they are.
        actions.put("set-block-only", call -> {
            call.block(0).setBlockData(Bukkit.createBlockData(call.word(4)), false);
            return call.block(0).getBlockData().getAsString();
        });
        actions.put("block-values", call -> values(call.block(0)));
        actions.put("set-biome", call -> {
            call.block(0).setBiome(Registry.BIOME.get(NamespacedKey.minecraft(call.word(4))));
            return call.block(0).getBiome().getKey().getKey();
        });
        actions.put("chunk-values", call -> values(call.world(0), call.number(1), call.number(2), call.has(3)));
        actions.put("load-chunk", call -> call.world(0).loadChunk(call.number(1), call.number(2), Boolean.parseBoolean(call.word(3))));
        // The chunk arrives later: "chunk-arrived" says what has come and on which thread.
        actions.put("load-chunk-async", call -> {
            arrived.clear();
            call.world(0).getChunkAtAsync(call.number(1), call.number(2), Boolean.parseBoolean(call.word(3)), chunk ->
                arrived.add((chunk == null ? "nothing" : chunk.getX() + " " + chunk.getZ()) + (Bukkit.isPrimaryThread() ? "" : " async")));
            return "asked";
        });
        actions.put("chunk-arrived", call -> List.copyOf(arrived));
        Inventory[] kept = new Inventory[1];
        actions.put("container-set", call -> {
            Container chest = (Container) call.block(0).getState(false);
            chest.getInventory().setItem(call.number(4), new ItemStack(Material.matchMaterial(call.word(5)), call.number(6)));
            return contents(call.block(0));
        });
        // Changes the living block entity and tells nobody.
        actions.put("container-touch", call -> {
            Container chest = (Container) call.block(0).getState(false);
            chest.getInventory().getItem(call.number(4)).setAmount(call.number(5));
            chest.getPersistentDataContainer().set(new NamespacedKey("shop", "touched"), PersistentDataType.STRING, "yes");
            return "touched";
        });
        actions.put("chunk-data-set", call -> {
            call.world(0).getChunkAt(call.number(1), call.number(2)).getPersistentDataContainer()
                .set(new NamespacedKey(call.word(3), call.word(4)), PersistentDataType.STRING, call.word(5));
            return true;
        });
        // Keeps the container of a chunk until the plugin is disabled, and writes only then.
        actions.put("chunk-data-at-the-end", call -> {
            var data = call.world(0).getChunkAt(call.number(1), call.number(2)).getPersistentDataContainer();
            probe.atTheEnd(() -> data.set(new NamespacedKey(call.word(3), call.word(4)), PersistentDataType.STRING, call.word(5)));
            return "waits";
        });
        actions.put("chunk-data", call -> data(call.world(0).getChunkAt(call.number(1), call.number(2))));
        actions.put("inhabited", call -> {
            call.world(0).getChunkAt(call.number(1), call.number(2)).setInhabitedTime(call.number(3));
            return call.world(0).getChunkAt(call.number(1), call.number(2)).getInhabitedTime();
        });
        actions.put("container", call -> contents(call.block(0)));
        // An inventory that a plugin keeps over many ticks.
        actions.put("container-keep", call -> {
            kept[0] = ((Container) call.block(0).getState(false)).getInventory();
            return contents(kept[0]);
        });
        actions.put("container-kept", call -> contents(kept[0]));
        actions.put("container-kept-amount", call -> {
            kept[0].getItem(call.number(0)).setAmount(call.number(1));
            return contents(kept[0]);
        });
        // Between the two steps the plugin sets another block, about which listeners are asked.
        actions.put("container-amount-between", call -> {
            ItemStack stack = ((Container) call.block(0).getState(false)).getInventory().getItem(call.number(8));
            call.block(4).setType(Material.OAK_FENCE);
            stack.setAmount(call.number(9));
            return "changed";
        });
        actions.put("world-data-set", call -> {
            call.world(0).getPersistentDataContainer()
                .set(new NamespacedKey(call.word(1), call.word(2)), PersistentDataType.STRING, call.word(3));
            return true;
        });
        actions.put("world-data", call -> data(call.world(0)));
        actions.put("sea-level", call -> call.world(0).getSeaLevel());
        actions.put("sign-set", call -> {
            Sign sign = (Sign) call.block(0).getState();
            sign.getSide(Side.valueOf(call.word(4))).line(0, Component.text(call.rest(5)));
            return sign.update();
        });
        actions.put("sign", call -> {
            Sign sign = (Sign) call.block(0).getState();
            return Map.of("front", sign.getSide(Side.FRONT).getLine(0), "back", sign.getSide(Side.BACK).getLine(0));
        });
        actions.put("tile-data-set", call -> {
            TileState tile = (TileState) call.block(0).getState();
            tile.getPersistentDataContainer().set(new NamespacedKey(call.word(4), call.word(5)), PersistentDataType.STRING, call.rest(6));
            return tile.update();
        });
        actions.put("tile-data", call -> data((TileState) call.block(0).getState()));
        // Changes the block with every call, so that a lost write is seen.
        actions.put("flip-block", call -> {
            Block block = call.block(0);
            Material next = block.getType() == Material.GOLD_BLOCK ? Material.IRON_BLOCK : Material.GOLD_BLOCK;
            block.setType(next);
            if (block.getType() != next) {
                throw new IllegalStateException("The block is still " + block.getType());
            }
            return 1;
        });
        changes(actions);
        // Counts how often a block changes meanwhile. With another block to set or a command to run first.
        actions.put("watch-block", call -> {
            if (call.has(5) && call.word(5).equals("run")) {
                Bukkit.dispatchCommand(Bukkit.getConsoleSender(), call.rest(6));
            } else if (call.has(5)) {
                call.block(5).setBlockData(Bukkit.createBlockData(call.word(9)));
            }
            int changes = 0;
            String before = call.block(0).getBlockData().getAsString();
            long end = System.nanoTime() + call.number(4) * 1_000_000L;
            while (System.nanoTime() < end) {
                Thread.sleep(1);
                String now = call.block(0).getBlockData().getAsString();
                if (!now.equals(before)) {
                    changes++;
                    before = now;
                }
            }
            return changes;
        });
        actions.put("highest", call -> call.world(0).getHighestBlockYAt(call.number(1), call.number(2)));
        actions.put("chunk-loaded", call -> call.world(0).isChunkLoaded(call.number(1), call.number(2)));
        actions.put("unload-chunk", call -> call.world(0).unloadChunk(call.number(1), call.number(2)));
        actions.put("refresh-chunk", call -> call.world(0).refreshChunk(call.number(1), call.number(2)));
        actions.put("light", call -> List.of(call.block(0).getLightLevel(), call.block(0).getLightFromSky()));
        actions.put("chunk-generated", call -> call.world(0).isChunkGenerated(call.number(1), call.number(2)));
        // "explode world 0 0 0 3 true true": with fire, and with broken blocks.
        actions.put("explode", call -> call.world(0).createExplosion(call.location(0), call.number(4),
            call.has(5) && Boolean.parseBoolean(call.word(5)), !call.has(6) || Boolean.parseBoolean(call.word(6))));
        actions.put("world-settings", call -> settings(call.world(0)));
        actions.put("world-set", call -> set(call.world(0), call.word(1), List.of(call.rest(2).split(" "))));
        actions.put("border-set", call -> {
            set(call.world(0).getWorldBorder(), call.word(1), List.of(call.rest(2).split(" ")));
            return settings(call.world(0)).get("border");
        });
        actions.put("rule", call -> rule(call.world(0), RULES.stream().filter(rule -> rule.getKey().getKey().equals(call.word(1))).findFirst().orElseThrow(), call.word(2)));
        actions.put("lightning", call -> call.world(0).strikeLightning(call.location(0)).getType().getKey().getKey());
        actions.put("show-effects", call -> {
            call.world(0).spawnParticle(Particle.FLAME, call.location(0), 3);
            call.world(0).playSound(call.location(0), Sound.BLOCK_BELL_USE, 1, 1);
            return "shown";
        });
        actions.put("hold-chunk", call -> call.world(0).addPluginChunkTicket(call.number(1), call.number(2), probe));
        actions.put("release-chunk", call -> call.world(0).removePluginChunkTicket(call.number(1), call.number(2), probe));
    }

    /** What a listener changes in an event about blocks. */
    private static void changes(Map<String, Action> actions) {
        // "event-set setYield 0" calls the setter with one value of the type it takes.
        actions.put("event-set", call -> {
            set(call.event(), call.word(0), List.of(call.word(1)));
            return "set";
        });
        // Names the items of a broken block, takes one kind away and doubles the others.
        actions.put("event-drops", call -> {
            List<Item> items = ((BlockDropItemEvent) call.event()).getItems();
            String names = items.stream().map(item -> item.getItemStack().getAmount() + " " + item.getItemStack().getType())
                .sorted().toList().toString();
            items.removeIf(item -> item.getItemStack().getType() == Material.matchMaterial(call.word(0)));
            for (Item item : items) item.setItemStack(item.getItemStack().asQuantity(2 * item.getItemStack().getAmount()));
            return names;
        });
        // A plugin that goes on with a dropped item when it lies there.
        List<Item> kept = new CopyOnWriteArrayList<>();
        NamespacedKey mark = new NamespacedKey("probe", "kept");
        actions.put("event-keep-drops", call -> {
            for (Item item : ((BlockDropItemEvent) call.event()).getItems()) {
                item.setPickupDelay(1000);
                item.getPersistentDataContainer().set(mark, PersistentDataType.STRING, "yes");
                if (call.has(0)) item.getItemStack().setAmount(call.number(0));
                kept.add(item);
            }
            return kept.size();
        });
        actions.put("take-kept-drops", call -> {
            List<String> found = kept.stream().map(item -> item.isValid() + " " + (item.getPickupDelay() > 500) + " "
                + item.getPersistentDataContainer().get(mark, PersistentDataType.STRING) + " " + item.getItemStack().getAmount() + " " + item.getItemStack().getType()).toList();
            kept.forEach(Item::remove);
            kept.clear();
            return found;
        });
        actions.put("event-line", call -> {
            ((SignChangeEvent) call.event()).line(call.number(0), Component.text(call.rest(1), NamedTextColor.RED));
            return "written";
        });
        actions.put("event-spare", call -> {
            Material spared = Material.matchMaterial(call.word(0));
            ((EntityExplodeEvent) call.event()).blockList().removeIf(block -> block.getType() == spared);
            return "spared";
        });
        actions.put("event-grow-less", call -> {
            ((BlockFertilizeEvent) call.event()).getBlocks().clear();
            return "cleared";
        });
        actions.put("event-form", call -> {
            ((BlockFormEvent) call.event()).getNewState().setType(Material.matchMaterial(call.word(0)));
            return "formed";
        });
        // The block that stands there while the listener is asked, and what the event says about it.
        actions.put("event-standing", call -> {
            Block block = ((BlockEvent) call.event()).getBlock();
            if (call.has(0)) {
                block.setType(Material.matchMaterial(call.word(0)));
            }
            return block.getWorld().getBlockAt(block.getLocation()).getBlockData().getAsString();
        });
    }
}
