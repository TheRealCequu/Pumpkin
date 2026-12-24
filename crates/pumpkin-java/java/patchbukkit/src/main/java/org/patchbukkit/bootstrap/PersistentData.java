package org.patchbukkit.bootstrap;

import java.lang.reflect.Field;
import java.util.List;
import java.util.Map;
import java.util.Set;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.Tag;
import org.bukkit.NamespacedKey;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.persistence.CraftPersistentDataContainer;
import org.bukkit.persistence.PersistentDataType;

/** What plugins store on an entity. The server saves it. */
final class PersistentData extends CraftPersistentDataContainer {

    private static final Field CONTAINER;

    static {
        try {
            CONTAINER = CraftEntity.class.getDeclaredField("persistentDataContainer");
            CONTAINER.setAccessible(true);
        } catch (NoSuchFieldException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private final CraftEntity owner;
    /** What the server has. */
    private Map<String, Tag> known = Map.of();

    private PersistentData(CraftEntity owner, CraftPersistentDataContainer old) {
        super(old.getRaw(), old.getDataTagTypeRegistry());
        this.owner = owner;
    }

    /** For every new object, because a plugin may keep the container from then on. */
    static void install(CraftEntity entity) {
        CraftPersistentDataContainer old = entity.getPersistentDataContainer();
        if (old instanceof PersistentData) return;
        try {
            CONTAINER.set(entity, new PersistentData(entity, old));
        } catch (IllegalAccessException e) {
            throw new IllegalStateException(e);
        }
    }

    static PersistentData of(CraftEntity entity) {
        return (PersistentData) entity.getPersistentDataContainer();
    }

    /** Before the values from the server are put in. The others stay, somebody may be reading them. */
    void keepOnly(Set<String> keys) {
        getRaw().keySet().retainAll(keys);
    }

    void isKnown() {
        known = getTagsCloned();
    }

    /** Tells the server what has changed. */
    void push() {
        CompoundTag changed = new CompoundTag();
        getRaw().forEach((key, value) -> {
            if (!value.equals(known.get(key))) changed.put(key, value);
        });
        List<String> removed = known.keySet().stream().filter(key -> !getRaw().containsKey(key)).toList();
        if (changed.isEmpty() && removed.isEmpty()) return;
        if (ShadowEntities.pushPersistentData(owner, changed, removed)) isKnown();
    }

    @Override
    public <T, Z> void set(NamespacedKey key, PersistentDataType<T, Z> type, Z value) {
        ShadowEntities.edit(owner, () -> super.set(key, type, value), this::push);
    }

    @Override
    public void remove(NamespacedKey key) {
        ShadowEntities.edit(owner, () -> super.remove(key), this::push);
    }

    /** Instead of copyTo of the container the tags come from, which would go past this one. */
    void take(Map<String, Tag> tags, boolean replace) {
        ShadowEntities.edit(owner, () -> {
            if (replace) {
                getRaw().putAll(tags);
            } else {
                tags.forEach(getRaw()::putIfAbsent);
            }
        }, this::push);
    }

    @Override
    public void put(String key, Tag base) {
        ShadowEntities.edit(owner, () -> super.put(key, base), this::push);
    }

    @Override
    public void putAll(Map<String, Tag> map) {
        ShadowEntities.edit(owner, () -> super.putAll(map), this::push);
    }

    @Override
    public void putAll(CompoundTag compound) {
        ShadowEntities.edit(owner, () -> super.putAll(compound), this::push);
    }

    @Override
    public void clear() {
        ShadowEntities.edit(owner, () -> super.clear(), this::push);
    }
}
