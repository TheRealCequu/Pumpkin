package org.patchbukkit.log;

import java.io.PrintStream;
import java.util.logging.Handler;
import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.LogManager;
import org.apache.logging.log4j.Logger;
import org.apache.logging.log4j.core.LoggerContext;
import org.apache.logging.log4j.core.config.LoggerConfig;
import org.apache.logging.log4j.io.IoBuilder;
import org.bukkit.craftbukkit.util.ForwardLogHandler;
import patchbukkit.common.EmptyRequest;
import patchbukkit.config.ConfigCalls;

/** Sends everything Java writes to the log of the server, also what goes to System.out or java.util.logging. */
public final class LogBridge {

    static final PrintStream CONSOLE = System.err;
    private static boolean initialized;

    private LogBridge() {}

    public static synchronized void init() {
        if (initialized) return;
        initialized = true;
        init(Level.toLevel(ConfigCalls.getPatchBukkitConfig(EmptyRequest.getDefaultInstance()).getLogLevel(), Level.INFO));
    }

    static void init(Level level) {
        LoggerContext context = (LoggerContext) LogManager.getContext(false);
        NativeBridgeLog4jAppender appender = new NativeBridgeLog4jAppender();
        appender.start();
        context.getConfiguration().addAppender(appender);
        LoggerConfig root = context.getConfiguration().getRootLogger();
        root.addAppender(appender, null, null);
        root.setLevel(level);
        context.updateLoggers();

        java.util.logging.Logger jul = java.util.logging.Logger.getLogger("");
        for (Handler handler : jul.getHandlers()) jul.removeHandler(handler);
        jul.addHandler(new ForwardLogHandler());
        if (level.isLessSpecificThan(Level.DEBUG)) jul.setLevel(java.util.logging.Level.ALL);

        Logger logger = LogManager.getRootLogger();
        System.setOut(IoBuilder.forLogger(logger).setLevel(Level.INFO).buildPrintStream());
        System.setErr(IoBuilder.forLogger(logger).setLevel(Level.WARN).buildPrintStream());
        Thread.setDefaultUncaughtExceptionHandler((thread, thrown) ->
            logger.error("Uncaught exception in thread {}", thread.getName(), thrown));
    }
}
