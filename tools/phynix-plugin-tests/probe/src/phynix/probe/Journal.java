package phynix.probe;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonNull;
import com.google.gson.JsonObject;
import com.google.gson.JsonPrimitive;
import java.io.IOException;
import java.io.Writer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.Collection;
import java.util.Map;
import java.util.Optional;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.Chunk;
import org.bukkit.Keyed;
import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.util.Vector;

/** probe.jsonl in the server's folder: one JSON object per line, the same text on every server. */
final class Journal {
    /** Number in the custom data of an item, by which the tests count it. */
    static final NamespacedKey MARK = new NamespacedKey("probe", "mark");

    private static final int LONGEST_LIST = 60;
    private final Writer writer;

    Journal() throws IOException {
        writer = Files.newBufferedWriter(Path.of("probe.jsonl"), StandardOpenOption.CREATE, StandardOpenOption.APPEND);
    }

    synchronized void write(JsonObject line) {
        line.addProperty("thread", Thread.currentThread().getName());
        line.addProperty("primary", Bukkit.isPrimaryThread());
        try {
            writer.write(line + "\n");
            writer.flush();
        } catch (IOException error) {
            throw new java.io.UncheckedIOException(error);
        }
    }

    static String text(Component component) {
        return PlainTextComponentSerializer.plainText().serialize(component);
    }

    /** What the tests compare: names and numbers, no ids that differ from run to run. */
    static JsonElement json(Object value) {
        return switch (value) {
            case null -> JsonNull.INSTANCE;
            case JsonElement json -> json;
            case Boolean bool -> new JsonPrimitive(bool);
            case Double number -> new JsonPrimitive(Math.round(number * 1000) / 1000.0);
            case Float number -> new JsonPrimitive(Math.round(number * 1000) / 1000.0);
            case Number number -> new JsonPrimitive(number);
            case String text -> new JsonPrimitive(text);
            case Component component -> new JsonPrimitive(text(component));
            case Player player -> new JsonPrimitive(player.getName());
            case Entity entity -> new JsonPrimitive(entity.getType().getKey().toString());
            case World world -> new JsonPrimitive(world.getName());
            case Chunk chunk -> new JsonPrimitive(chunk.getWorld().getName() + " " + chunk.getX() + " " + chunk.getZ());
            case Block block -> new JsonPrimitive(place(block.getLocation()) + " " + block.getBlockData().getAsString());
            case BlockState state -> new JsonPrimitive(place(state.getLocation()) + " " + state.getBlockData().getAsString());
            case Location location -> new JsonPrimitive(place(location));
            case Vector vector -> new JsonPrimitive(vector.toString());
            case ItemStack stack -> item(stack);
            case Inventory inventory -> new JsonPrimitive(inventory.getType() + " " + inventory.getSize());
            case Enum<?> constant -> new JsonPrimitive(constant.name());
            case Keyed keyed -> new JsonPrimitive(keyed.getKey().toString());
            case Optional<?> optional -> json(optional.orElse(null));
            case Map<?, ?> map -> {
                JsonObject object = new JsonObject();
                map.forEach((key, entry) -> object.add(String.valueOf(key), json(entry)));
                yield object;
            }
            case Collection<?> collection -> {
                JsonArray array = new JsonArray();
                collection.stream().limit(LONGEST_LIST).forEach(entry -> array.add(json(entry)));
                yield array;
            }
            case Object[] array -> json(java.util.Arrays.asList(array));
            default -> new JsonPrimitive(value.getClass().getSimpleName());
        };
    }

    static int mark(ItemStack stack) {
        if (stack == null || !stack.hasItemMeta()) {
            return 0;
        }
        return stack.getItemMeta().getPersistentDataContainer().getOrDefault(MARK, PersistentDataType.INTEGER, 0);
    }

    private static JsonElement item(ItemStack stack) {
        if (stack.isEmpty()) {
            return JsonNull.INSTANCE;
        }
        int mark = mark(stack);
        return new JsonPrimitive(stack.getAmount() + " " + stack.getType().getKey() + (mark == 0 ? "" : " mark " + mark));
    }

    private static String place(Location location) {
        String world = location.getWorld() == null ? "-" : location.getWorld().getName();
        return world + " " + location.getBlockX() + " " + location.getBlockY() + " " + location.getBlockZ();
    }
}
