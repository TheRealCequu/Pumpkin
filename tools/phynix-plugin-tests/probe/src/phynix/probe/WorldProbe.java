package phynix.probe;

import java.util.Map;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.WorldCreator;
import org.bukkit.block.Block;

/** Worlds, chunks and blocks. */
record WorldProbe(Probe probe) {
    void register(Map<String, Action> actions) {
        actions.put("worlds", call -> Bukkit.getWorlds());
        actions.put("create-world", call -> {
            World world = new WorldCreator(call.word(0)).createWorld();
            return world == null ? null : Map.of("name", world.getName(), "listed", Bukkit.getWorld(world.getName()) == world);
        });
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
        actions.put("highest", call -> call.world(0).getHighestBlockYAt(call.number(1), call.number(2)));
        actions.put("chunk-loaded", call -> call.world(0).isChunkLoaded(call.number(1), call.number(2)));
        actions.put("explode", call -> call.world(0).createExplosion(call.location(0), call.number(4)));
    }
}
