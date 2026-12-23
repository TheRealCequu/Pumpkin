package org.patchbukkit.world;

import io.papermc.paper.antixray.ChunkPacketInfo;
import java.util.Arrays;
import java.util.function.Consumer;
import java.util.function.IntFunction;
import java.util.function.Predicate;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.world.level.chunk.PalettedContainer;
import net.minecraft.world.level.chunk.PalettedContainerRO;
import net.minecraft.world.level.chunk.Strategy;

/**
 * The blocks or biomes of one section. Single ones come from the server and go there. Before
 * something looks at all of them, they are copied into the data of the class above.
 */
abstract class ShadowContainer<T> extends PalettedContainer<T> {

    private final IntFunction<T> values;
    private final T initial;

    /** What the data holds, by the numbers of the server. Null as long as nobody has asked. */
    private char[] held;
    private int version;

    ShadowContainer(T initial, Strategy<T> strategy, IntFunction<T> values) {
        super(initial, strategy, 0, null);
        this.initial = initial;
        this.values = values;
    }

    /** All numbers, or a single one if they are the same. */
    abstract char[] readAll();

    abstract T read(int x, int y, int z);

    abstract void write(int x, int y, int z, T value);

    /** @return a number that is another one after the data has changed */
    synchronized int refresh() {
        char[] now = readAll();
        if (Arrays.equals(now, held)) return version;
        PalettedContainer<T> fresh = new PalettedContainer<>(now.length == 1 ? values.apply(now[0]) : initial, strategy, 0, null);
        char last = 0;
        T value = values.apply(last);
        for (int index = 0; index < now.length && now.length > 1; index++) {
            if (now[index] != last) {
                last = now[index];
                value = values.apply(last);
            }
            fresh.set(index, value);
        }
        data = fresh.data;
        held = now;
        return ++version;
    }

    private static int x(int index) {
        return index & 15;
    }

    private static int y(int index) {
        return index >> 8;
    }

    private static int z(int index) {
        return index >> 4 & 15;
    }

    @Override
    public T get(int x, int y, int z) {
        return read(x, y, z);
    }

    @Override
    public T get(int index) {
        return read(x(index), y(index), z(index));
    }

    @Override
    public T getAndSet(int x, int y, int z, T value) {
        T previous = read(x, y, z);
        write(x, y, z, value);
        return previous;
    }

    @Override
    public T getAndSetUnchecked(int x, int y, int z, T value) {
        return getAndSet(x, y, z, value);
    }

    @Override
    public void set(int x, int y, int z, T value) {
        write(x, y, z, value);
    }

    @Override
    public void setUnchecked(int x, int y, int z, T value) {
        write(x, y, z, value);
    }

    @Override
    public void set(int index, T value) {
        write(x(index), y(index), z(index), value);
    }

    @Override
    public void fillUnchecked(int fromX, int fromY, int fromZ, int toX, int toY, int toZ, T value) {
        for (int y = fromY; y <= toY; y++) {
            for (int z = fromZ; z <= toZ; z++) {
                for (int x = fromX; x <= toX; x++) {
                    write(x, y, z, value);
                }
            }
        }
    }

    @Override
    public void read(FriendlyByteBuf buffer) {
        PalettedContainer<T> sent = new PalettedContainer<>(initial, strategy, 0, null);
        sent.read(buffer);
        for (int index = 0; index < strategy.entryCount(); index++) {
            set(index, sent.get(index));
        }
    }

    @Override
    public void getAll(Consumer<T> consumer) {
        refresh();
        super.getAll(consumer);
    }

    @Override
    public void write(FriendlyByteBuf buffer, ChunkPacketInfo<T> info, int section) {
        refresh();
        super.write(buffer, info, section);
    }

    @Override
    public PalettedContainerRO.PackedData<T> pack(Strategy<T> strategy) {
        refresh();
        return super.pack(strategy);
    }

    @Override
    public int getSerializedSize() {
        refresh();
        return super.getSerializedSize();
    }

    @Override
    public int bitsPerEntry() {
        refresh();
        return super.bitsPerEntry();
    }

    @Override
    public boolean maybeHas(Predicate<T> predicate) {
        refresh();
        return super.maybeHas(predicate);
    }

    @Override
    public void forEachInPalette(Consumer<T> consumer) {
        refresh();
        super.forEachInPalette(consumer);
    }

    @Override
    public void count(CountConsumer<T> output) {
        refresh();
        super.count(output);
    }

    /** A container of its own that does not follow the server. */
    @Override
    public PalettedContainer<T> copy() {
        refresh();
        return super.copy();
    }
}
