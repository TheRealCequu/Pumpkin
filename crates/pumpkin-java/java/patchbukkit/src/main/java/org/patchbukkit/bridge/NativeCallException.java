package org.patchbukkit.bridge;

/** The server could not do what a plugin asked for. */
public final class NativeCallException extends RuntimeException {

    public NativeCallException(String call, String reason) {
        super(call + ": " + reason);
    }
}
