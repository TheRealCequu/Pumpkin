package org.patchbukkit.inventory;

import java.util.List;
import java.util.Objects;
import net.minecraft.core.NonNullList;
import net.minecraft.world.item.ItemStack;

/** The first slots of a mirror, as Minecraft's containers keep them. */
final class MirrorList extends NonNullList<ItemStack> {

    private final Mirror mirror;
    private final int size;

    MirrorList(Mirror mirror, int size) {
        super(List.of(), ItemStack.EMPTY);
        this.mirror = mirror;
        this.size = size;
    }

    Mirror mirror() {
        return mirror;
    }

    @Override
    public ItemStack get(int index) {
        return mirror.get(Objects.checkIndex(index, size));
    }

    @Override
    public ItemStack set(int index, ItemStack stack) {
        return mirror.set(Objects.checkIndex(index, size), Objects.requireNonNull(stack));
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
