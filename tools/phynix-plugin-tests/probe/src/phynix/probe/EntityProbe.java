package phynix.probe;

import java.util.Map;
import java.util.TreeMap;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.persistence.PersistentDataType;

/** Entities that are not players. */
record EntityProbe(Probe probe) {
    void register(Map<String, Action> actions) {
        actions.put("spawn", call -> {
            EntityType type = Registry.ENTITY_TYPE.get(NamespacedKey.minecraft(call.word(4)));
            Entity entity = call.world(0).spawnEntity(call.location(0), type);
            entity.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, 7);
            entity.setPersistent(true);
            return Map.of("type", entity, "valid", entity.isValid(), "at", entity.getLocation());
        });
        // Those that carry the mark of "spawn", so the persistent data is tested with them.
        actions.put("entities", call -> {
            Map<String, Integer> found = new TreeMap<>();
            for (Entity entity : call.world(0).getEntities()) {
                if (entity.getPersistentDataContainer().has(Journal.MARK)) {
                    found.merge(entity.getType().getKey().toString(), 1, Integer::sum);
                }
            }
            return found;
        });
    }
}
