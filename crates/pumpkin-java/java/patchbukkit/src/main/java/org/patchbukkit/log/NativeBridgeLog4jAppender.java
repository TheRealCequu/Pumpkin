package org.patchbukkit.log;

import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.core.LogEvent;
import org.apache.logging.log4j.core.appender.AbstractAppender;
import org.apache.logging.log4j.core.config.Property;
import org.apache.logging.log4j.core.layout.PatternLayout;
import org.patchbukkit.bridge.NativeCallException;
import patchbukkit.log.LogCalls;
import patchbukkit.log.LogLevel;
import patchbukkit.log.SendLogRequest;

/** Sends log events to the server. */
final class NativeBridgeLog4jAppender extends AbstractAppender {

    private final PatternLayout layout;

    NativeBridgeLog4jAppender() {
        // The message and the stack as in Java's log4j2.xml.
        this(PatternLayout.newBuilder().withPattern("%msg%n%xEx{full}").build());
    }

    private NativeBridgeLog4jAppender(PatternLayout layout) {
        super("NativeBridge", null, layout, false, Property.EMPTY_ARRAY);
        this.layout = layout;
    }

    @Override
    public void append(LogEvent event) {
        String text = layout.toSerializable(event).stripTrailing();
        // The server says itself what it is.
        if (event.getLoggerName().equals("Minecraft") && text.startsWith("This server is running ")) return;
        try {
            LogCalls.sendLog(SendLogRequest.newBuilder()
                .setLevel(level(event.getLevel()))
                .setLoggerName(event.getLoggerName())
                .setMessage(text)
                .build());
        } catch (NativeCallException e) {
            LogBridge.CONSOLE.println("[" + event.getLevel() + "] [" + event.getLoggerName() + "] " + text);
        }
    }

    private static LogLevel level(Level level) {
        if (level.isMoreSpecificThan(Level.ERROR)) return LogLevel.SEVERE;
        if (level.isMoreSpecificThan(Level.WARN)) return LogLevel.WARNING;
        if (level.isMoreSpecificThan(Level.INFO)) return LogLevel.INFO;
        if (level.isMoreSpecificThan(Level.DEBUG)) return LogLevel.FINE;
        return LogLevel.FINEST;
    }
}
