package org.patchbukkit.inventory;

import java.util.Collection;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.BiFunction;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.item.ItemStack;

/**
 * What a player or a mob wears. A slot that the mirror does not have stays in the map itself, such
 * as the saddle of a player.
 *
 * <p>Minecraft copies one map into another without asking its methods, so the map has the stacks of
 * the mirror as well.
 */
final class MirrorEquipment extends EnumMap<EquipmentSlot, ItemStack> {

    private static final EquipmentSlot[] SLOTS = EquipmentSlot.values();
    static final int SIZE = SLOTS.length;
    private static final int NOT_MIRRORED = -1;

    private final transient Mirror mirror;
    private final boolean ofPlayer;

    private MirrorEquipment(Mirror mirror, boolean ofPlayer) {
        super(EquipmentSlot.class);
        this.mirror = mirror;
        this.ofPlayer = ofPlayer;
    }

    static MirrorEquipment ofPlayer(Mirror mirror) {
        return new MirrorEquipment(mirror, true);
    }

    static MirrorEquipment ofEntity(Mirror mirror) {
        return new MirrorEquipment(mirror, false);
    }

    /** The mirror of a mob has the slots in the order of the enum. */
    private int index(EquipmentSlot slot) {
        if (!ofPlayer) return slot.ordinal();
        return switch (slot) {
            case FEET, LEGS, CHEST, HEAD -> slot.getIndex(Inventory.INVENTORY_SIZE);
            case OFFHAND -> Inventory.SLOT_OFFHAND;
            case MAINHAND, BODY, SADDLE -> NOT_MIRRORED;
        };
    }

    private void refresh() {
        for (EquipmentSlot slot : SLOTS) {
            int index = index(slot);
            if (index != NOT_MIRRORED) super.put(slot, mirror.get(index));
        }
    }

    @Override
    public ItemStack get(Object key) {
        int index = key instanceof EquipmentSlot slot ? index(slot) : NOT_MIRRORED;
        return index == NOT_MIRRORED ? super.get(key) : mirror.get(index);
    }

    @Override
    public ItemStack getOrDefault(Object key, ItemStack fallback) {
        ItemStack stack = get(key);
        return stack == null ? fallback : stack;
    }

    @Override
    public ItemStack put(EquipmentSlot slot, ItemStack stack) {
        int index = index(slot);
        ItemStack old = super.put(slot, stack);
        return index == NOT_MIRRORED ? old : mirror.set(index, stack);
    }

    @Override
    public ItemStack remove(Object key) {
        return key instanceof EquipmentSlot slot ? put(slot, ItemStack.EMPTY) : null;
    }

    @Override
    public void putAll(Map<? extends EquipmentSlot, ? extends ItemStack> other) {
        other.forEach(this::put);
    }

    @Override
    public void clear() {
        for (EquipmentSlot slot : SLOTS) put(slot, ItemStack.EMPTY);
    }

    @Override
    public void replaceAll(BiFunction<? super EquipmentSlot, ? super ItemStack, ? extends ItemStack> change) {
        for (EquipmentSlot slot : List.copyOf(keySet())) put(slot, change.apply(slot, get(slot)));
    }

    @Override
    public boolean containsKey(Object key) {
        refresh();
        return super.containsKey(key);
    }

    @Override
    public Set<EquipmentSlot> keySet() {
        refresh();
        return super.keySet();
    }

    @Override
    public Collection<ItemStack> values() {
        refresh();
        return super.values();
    }

    @Override
    public Set<Entry<EquipmentSlot, ItemStack>> entrySet() {
        refresh();
        return super.entrySet();
    }
}
