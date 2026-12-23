package org.patchbukkit.bootstrap;

import java.io.IOException;
import java.lang.reflect.Field;
import java.util.Map;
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

    private PersistentData(CraftEntity owner, CraftPersistentDataContainer old) {
        super(old.getRaw(), old.getDataTagTypeRegistry());
        this.owner = owner;
    }

    static void install(CraftEntity entity) {
        CraftPersistentDataContainer old = entity.getPersistentDataContainer();
        if (old instanceof PersistentData) return;
        try {
            CONTAINER.set(entity, new PersistentData(entity, old));
        } catch (IllegalAccessException e) {
            throw new IllegalStateException(e);
        }
    }

    @Override
    public <T, Z> void set(NamespacedKey key, PersistentDataType<T, Z> type, Z value) {
        super.set(key, type, value);
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void remove(NamespacedKey key) {
        super.remove(key);
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void put(String key, Tag base) {
        super.put(key, base);
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void putAll(Map<String, Tag> map) {
        super.putAll(map);
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void putAll(CompoundTag compound) {
        super.putAll(compound);
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void clear() {
        super.clear();
        ShadowEntities.pushPersistentData(owner);
    }

    @Override
    public void readFromBytes(byte[] bytes, boolean clear) throws IOException {
        super.readFromBytes(bytes, clear);
        ShadowEntities.pushPersistentData(owner);
    }
}
