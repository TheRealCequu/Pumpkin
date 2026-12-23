package phynix.probe;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.entity.Player;
import org.bukkit.event.Event;

/** Something a test can ask for. The answer goes into probe.jsonl. */
interface Action {
    Object run(Call call) throws Exception;

    /** The words after the name of the action, and the event it runs in, if any. */
    record Call(Event event, String[] words) {
        String word(int index) {
            if (index >= words.length) {
                throw new IllegalArgumentException("Argument " + index + " is missing");
            }
            return words[index];
        }

        int number(int index) {
            return Integer.parseInt(word(index));
        }

        boolean has(int index) {
            return index < words.length;
        }

        String rest(int index) {
            return String.join(" ", java.util.Arrays.asList(words).subList(index, words.length));
        }

        World world(int index) {
            World world = Bukkit.getWorld(word(index));
            if (world == null) {
                throw new IllegalArgumentException("There is no world " + word(index));
            }
            return world;
        }

        /** World, x, y and z from this word on. */
        Block block(int index) {
            return world(index).getBlockAt(number(index + 1), number(index + 2), number(index + 3));
        }

        Location location(int index) {
            return block(index).getLocation().add(0.5, 0, 0.5);
        }

        /** The player of this name, {@code self} is the one of the event. */
        Player player(int index) {
            Player player = word(index).equals("self") ? Recorder.player(event) : Bukkit.getPlayerExact(word(index));
            if (player == null) {
                throw new IllegalArgumentException("There is no player " + word(index));
            }
            return player;
        }
    }
}
