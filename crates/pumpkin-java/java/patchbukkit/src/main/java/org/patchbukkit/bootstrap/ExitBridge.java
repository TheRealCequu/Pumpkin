package org.patchbukkit.bootstrap;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.util.Map;
import net.bytebuddy.agent.ByteBuddyAgent;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.dynamic.ClassFileLocator;
import net.bytebuddy.dynamic.loading.ClassInjector;
import net.bytebuddy.matcher.ElementMatchers;
import org.patchbukkit.bridge.NativeLoop;
import org.slf4j.LoggerFactory;
import org.spigotmc.RestartCommand;

/**
 * Turns the ways in which a plugin can end the process into a normal stop of the server. Otherwise
 * Java would end it at once, without saving the worlds.
 */
public final class ExitBridge {

    private ExitBridge() {}

    /** @param folder for a jar that Java reads until it ends */
    public static void patch(File folder) throws IOException {
        // Runtime only sees classes of Java itself. Nothing may touch the hook before.
        String hook = "org.patchbukkit.bootstrap.ExitHook";
        // It is missing with PHYNIX_JAVA_BRIDGE.
        Files.createDirectories(folder.toPath());
        byte[] code = ClassFileLocator.ForClassLoader.of(ExitBridge.class.getClassLoader()).locate(hook).resolve();
        ClassInjector.UsingInstrumentation
            .of(folder, ClassInjector.UsingInstrumentation.Target.BOOTSTRAP, ByteBuddyAgent.install())
            .injectRaw(Map.of(hook, code));
        ExitHook.stop = ExitBridge::stop;
        BridgePatcher.register(Runtime.class, "ExitBridge", builder -> builder
            .visit(Advice.to(ExitAdvice.class).on(
                ElementMatchers.named("exit").and(ElementMatchers.takesArguments(int.class))
            ))
        );
        BridgePatcher.register(RestartCommand.class, "ExitBridge", builder -> builder
            .visit(Advice.to(RestartAdvice.class).on(
                ElementMatchers.named("restart").and(ElementMatchers.takesArguments(String.class))
            ))
        );
    }

    /** Never returns, like the method it replaces. */
    private static void stop() {
        ServerBridge.pushShutdownToPumpkin();
        if (Thread.currentThread() == NativeLoop.thread()) {
            // The plugins are disabled on this thread.
            throw new ServerStops();
        }
        while (true) {
            try {
                Thread.sleep(Long.MAX_VALUE);
            } catch (InterruptedException e) {
                // Nobody waits for this thread.
            }
        }
    }

    public static void restart() {
        LoggerFactory.getLogger("Phynix").info("The server stops now. Whatever watches over it has to start it again.");
        ServerBridge.pushShutdownToPumpkin();
    }

    private static final class ServerStops extends Error {
        ServerStops() {
            super("A plugin called System.exit, the server stops");
        }
    }

    public static final class ExitAdvice {
        @Advice.OnMethodEnter
        public static void onEnter() {
            ExitHook.stop.run();
        }
    }

    public static final class RestartAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            restart();
            return true;
        }
    }
}
