package org.patchbukkit.log;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.LogManager;
import org.apache.logging.log4j.core.LogEvent;
import org.apache.logging.log4j.core.Logger;
import org.apache.logging.log4j.core.filter.AbstractFilter;
import org.junit.jupiter.api.Test;
import org.slf4j.LoggerFactory;

class Log4jPipelineTest {

    @Test
    void everyWayToLogEndsUpInLog4j() {
        LogBridge.init(Level.INFO);
        List<String> lines = new CopyOnWriteArrayList<>();
        AbstractFilter listener = new AbstractFilter() {
            @Override
            public Result filter(LogEvent event) {
                lines.add(event.getLoggerName() + ": " + event.getMessage().getFormattedMessage());
                return Result.NEUTRAL;
            }
        };
        listener.start();
        ((Logger) LogManager.getRootLogger()).addFilter(listener);

        LogManager.getLogger("Log4j").info("one");
        java.util.logging.Logger.getLogger("Java").log(java.util.logging.Level.INFO, "two {0}", 2);
        LoggerFactory.getLogger("Slf4j").info("three");
        System.out.println("four");

        assertEquals(List.of("Log4j: one", "Java: two 2", "Slf4j: three", ": four"), lines);
    }
}
