package phynix.probe;

import java.util.Map;
import java.util.logging.Level;
import org.apache.logging.log4j.LogManager;
import org.bukkit.Bukkit;
import org.slf4j.LoggerFactory;

/** Every way in which plugins write into the log. */
final class LogProbe {
    private final Probe probe;

    LogProbe(Probe probe) {
        this.probe = probe;
    }

    void register(Map<String, Action> actions) {
        // Each line ends with the given word, so a test finds its own.
        actions.put("log", call -> {
            String mark = call.word(0);
            probe.getLogger().log(Level.INFO, "jul {0} {1}", new Object[] {"with arguments", mark});
            probe.getLogger().log(Level.INFO, "braces {} {0} " + mark);
            probe.getLogger().warning("jul warning " + mark);
            probe.getLogger().severe("jul severe " + mark);
            probe.getLogger().fine("jul fine " + mark);
            probe.getSLF4JLogger().info("slf4j {} {}", "plugin", mark);
            LoggerFactory.getLogger("Other").warn("slf4j other {}", mark);
            LogManager.getLogger("some.package.Class").error("log4j {}", mark);
            Bukkit.getLogger().info("bukkit " + mark);
            Bukkit.getConsoleSender().sendMessage("§cconsole §lsender " + mark);
            System.out.println("out " + mark);
            System.err.println("err " + mark);
            return "logged";
        });
        actions.put("log-stack", call -> {
            Throwable cause = new IllegalStateException("the cause\n[INFO] forged");
            probe.getLogger().log(Level.SEVERE, "stack " + call.word(0), new RuntimeException("outer", cause));
            return "logged";
        });
        actions.put("log-at-stop", call -> {
            probe.disableLines = call.number(0);
            return "will log";
        });
    }
}
