package org.patchbukkit.bridge;

import ca.spottedleaf.moonrise.common.util.TickThread;
import java.io.PrintWriter;
import java.io.StringWriter;

/** The thread that runs Bukkit code, Paper's main thread. The server gives it its work. */
public final class NativeLoop {

    private static volatile Thread thread;

    private NativeLoop() {}

    public static void start() {
        Thread loop = new TickThread(NativeLoop::run, "Server thread");
        thread = loop;
        loop.start();
    }

    /** Works for src/host/server_thread.rs until the server stops. */
    private static native void run();

    public static Thread thread() {
        return thread;
    }

    /** Where the thread is right now and in which plugin. For the log of a job that hangs. */
    public static String describe() {
        StringBuilder text = new StringBuilder();
        StackTraceElement[] stack = thread.getStackTrace();
        String plugin = PluginFinder.find(stack);
        text.append(plugin == null ? "No plugin is on its stack." : "The plugin is " + plugin + ".");
        for (StackTraceElement element : stack) {
            text.append("\n    at ").append(element);
        }
        return text.toString();
    }

    /** An exception for the log of the server, with its causes. */
    public static String stackTrace(Throwable thrown) {
        StringWriter text = new StringWriter();
        thrown.printStackTrace(new PrintWriter(text));
        return text.toString().stripTrailing();
    }
}
