package org.patchbukkit.bridge;

import com.google.protobuf.CodedOutputStream;
import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.MessageLite;
import com.google.protobuf.Parser;
import java.io.IOException;
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.ValueLayout;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicLong;
import org.patchbukkit.inventory.Mirrors;

/** A function of the server that takes and returns a message. Its other half is src/host/ffi.rs. */
public final class NativeCall {

    private static final FunctionDescriptor SIGNATURE = FunctionDescriptor.of(
        ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS);

    private static final int SCRATCH_SIZE = 16 * 1024;

    /** The server has read the request before the call can lead to another one on this thread. */
    private static final ThreadLocal<Scratch> SCRATCH = ThreadLocal.withInitial(Scratch::new);

    private static final class Scratch {
        final MemorySegment request = Arena.ofAuto().allocate(SCRATCH_SIZE);
        final MemorySegment length = Arena.ofAuto().allocate(ValueLayout.JAVA_LONG);
    }

    private static final AtomicLong VERSION = new AtomicLong();

    private final String name;
    private final MethodHandle handle;
    private final boolean isExchange;
    private final boolean reads;

    private NativeCall(String name, long address) {
        this.name = name;
        isExchange = name.equals("InventoryCalls.Exchange");
        String call = name.substring(name.lastIndexOf('.') + 1);
        // No entity shows the items that an exchange changes, they are only in the mirrors.
        reads = isExchange || call.startsWith("Get") || call.startsWith("Find");
        this.handle = Linker.nativeLinker().downcallHandle(MemorySegment.ofAddress(address), SIGNATURE);
    }

    /** @param given the names that belong to the addresses */
    public static NativeCall[] bind(String service, String given, long[] addresses, String... names) {
        if (!given.equals(String.join(",", names))) {
            throw new IllegalArgumentException("The jar of the bridge and the server have different calls in " + service);
        }
        NativeCall[] calls = new NativeCall[names.length];
        for (int i = 0; i < names.length; i++) {
            calls[i] = new NativeCall(service + "." + names[i], addresses[i]);
        }
        return calls;
    }

    public static NativeCall get(NativeCall[] calls, int index) {
        if (calls.length == 0) throw new NativeCallException("NativeCall", "no server is running");
        return calls[index];
    }

    /**
     * Another number whenever the server may have changed since the last time. What was read under the
     * same number need not be read again. This is only so on the main thread.
     */
    public static long version() {
        // The ticks that were still running have ended when the others stand still.
        return VERSION.get() + NativeFastPathFfi.stops();
    }

    /** The server has done something on its own. */
    public static void changed() {
        VERSION.incrementAndGet();
    }

    /** @throws NativeCallException if the server refuses */
    public <T> T invoke(MessageLite request, Parser<T> parser) {
        if (isExchange) return send(request, parser);
        Mirrors.flush();
        try {
            return send(request, parser);
        } finally {
            Mirrors.expire();
        }
    }

    private <T> T send(MessageLite request, Parser<T> parser) {
        Scratch scratch = SCRATCH.get();
        int size = request.getSerializedSize();
        byte[] answer;
        if (size <= SCRATCH_SIZE) {
            answer = invoke(request, size, scratch.request, scratch.length);
        } else {
            try (Arena arena = Arena.ofConfined()) {
                answer = invoke(request, size, arena.allocate(size), scratch.length);
            }
        }
        try {
            return parser.parseFrom(answer);
        } catch (InvalidProtocolBufferException e) {
            throw new IllegalStateException(name + " gave an answer that is no message", e);
        }
    }

    private byte[] invoke(MessageLite request, int size, MemorySegment memory, MemorySegment length) {
        MemorySegment answer;
        try {
            CodedOutputStream out = CodedOutputStream.newInstance(memory.asSlice(0, size).asByteBuffer());
            request.writeTo(out);
            out.flush();
            answer = (MemorySegment) handle.invokeExact(memory, (long) size, length);
        } catch (IOException e) {
            throw new IllegalStateException(name + ": the request did not fit", e);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable e) {
            throw new IllegalStateException(name, e);
        }
        if (!reads) changed();
        long written = length.get(ValueLayout.JAVA_LONG, 0);
        // -1 - n stands for an error with a text of n bytes.
        byte[] bytes = answer.reinterpret(written < 0 ? -1 - written : written).toArray(ValueLayout.JAVA_BYTE);
        if (written < 0) throw new NativeCallException(name, new String(bytes, StandardCharsets.UTF_8));
        return bytes;
    }
}
