package org.patchbukkit.inventory;

import java.util.List;
import java.util.Objects;
import net.minecraft.core.NonNullList;
import net.minecraft.world.item.ItemStack;

/** Slots of a mirror, as Minecraft's containers keep them. */
final class MirrorList extends NonNullList<ItemStack> {

    /** A slot of a container that its menu does not show. It stays empty. */
    static final int NOWHERE = -1;

    private final Mirror mirror;
    private final int size;
    private final int[] slots;

    MirrorList(Mirror mirror, int size) {
        super(List.of(), ItemStack.EMPTY);
        this.mirror = mirror;
        this.size = size;
        slots = null;
    }

    /** @param slots where the mirror has each slot */
    MirrorList(Mirror mirror, int[] slots) {
        super(List.of(), ItemStack.EMPTY);
        this.mirror = mirror;
        size = slots.length;
        this.slots = slots;
    }

    private int slot(int index) {
        Objects.checkIndex(index, size);
        return slots == null ? index : slots[index];
    }

    Mirror mirror() {
        return mirror;
    }

    @Override
    public ItemStack get(int index) {
        int slot = slot(index);
        return slot == NOWHERE || Mirrors.areHidden() ? ItemStack.EMPTY : mirror.get(slot);
    }

    @Override
    public ItemStack set(int index, ItemStack stack) {
        int slot = slot(index);
        return slot == NOWHERE ? ItemStack.EMPTY : mirror.set(slot, Objects.requireNonNull(stack));
    }

    @Override
    public void add(int index, ItemStack stack) {
        throw new UnsupportedOperationException();
    }

    @Override
    public ItemStack remove(int index) {
        throw new UnsupportedOperationException();
    }

    @Override
    public int size() {
        return size;
    }
}
