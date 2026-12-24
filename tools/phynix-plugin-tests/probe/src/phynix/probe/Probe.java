package phynix.probe;

import com.google.gson.JsonObject;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;
import org.bukkit.Bukkit;
import org.bukkit.World;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.event.Event;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.plugin.java.JavaPlugin;

/** The commands of the probe: when and where an {@link Action} runs. */
public final class Probe extends JavaPlugin {
    /** Results of one repeated run that are written down, the others are only counted. */
    private static final long WRITTEN_RUNS = 40;

    private final Map<String, Action> actions = new TreeMap<>();
    private final Map<String, Run> runs = new ConcurrentHashMap<>();
    private Journal journal;
    private Recorder recorder;
    private final java.util.List<Runnable> atTheEnd = new java.util.ArrayList<>();
    /** How long onDisable sleeps, for the test of a plugin that hangs at the stop. */
    volatile long disableMillis;
    /** How many lines onDisable logs. */
    volatile int disableLines;

    @Override
    public void onEnable() {
        try {
            journal = new Journal();
        } catch (IOException error) {
            throw new IllegalStateException(error);
        }
        recorder = new Recorder(this, journal);
        // As packet libraries do it, before the server runs.
        if (Files.exists(getDataPath().resolve("channel-listener"))) {
            io.papermc.paper.network.ChannelInitializeListenerHolder.addListener(
                net.kyori.adventure.key.Key.key("probe", "channel"), channel -> { });
        }
        actions.put("record", call -> {
            long lines = call.number(0);
            for (int index = 1; call.has(index); index++) {
                recorder.record(call.word(index), lines);
            }
            return "recorded";
        });
        actions.put("plugins", call -> {
            Map<String, Boolean> enabled = new TreeMap<>();
            for (var plugin : Bukkit.getPluginManager().getPlugins()) {
                enabled.put(plugin.getName(), plugin.isEnabled());
            }
            return enabled;
        });
        actions.put("counts", call -> recorder.counts());
        actions.put("runs", call -> runs.get(call.word(0)).summary());
        actions.put("stop", call -> {
            runs.get(call.word(0)).stop();
            return runs.get(call.word(0)).summary();
        });
        actions.put("cancel", call -> {
            ((org.bukkit.event.Cancellable) call.event()).setCancelled(true);
            return "cancelled";
        });
        // Only the first time, for an action that causes the event it runs in.
        actions.put("once", new Action() {
            private final java.util.concurrent.atomic.AtomicBoolean done = new java.util.concurrent.atomic.AtomicBoolean();

            @Override
            public Object run(Call call) throws Exception {
                return done.getAndSet(true) ? "not again" : Probe.this.call(call.event(), call.words(), 0);
            }
        });
        new WorldProbe(this).register(actions);
        new EntityProbe(this).register(actions);
        new PlayerProbe(this).register(actions);
        new ItemProbe(this).register(actions);
        new LoginProbe(this).register(actions);
        new MenuProbe(this).register(actions);
        new StationProbe(this).register(actions);
        new CommandProbe(this).register(actions);
        new ServerProbe().register(actions);
        new ThreadProbe(this).register(actions);
        new LogProbe(this).register(actions);
        if (Bukkit.getPluginManager().getPlugin("PlaceholderAPI") != null) {
            writeState("placeholder", new NameExpansion().register());
        }
        try {
            hangAtStart();
        } catch (IOException | ClassNotFoundException error) {
            throw new IllegalStateException(error);
        }
        writeState("state", "enabled");
    }

    /** Once, if the file `hang-at-start` says where: in onEnable or in ServerLoadEvent. */
    private void hangAtStart() throws IOException, ClassNotFoundException {
        Path order = Path.of("hang-at-start");
        if (!Files.exists(order)) {
            return;
        }
        String where = Files.readString(order).strip();
        Files.delete(order);
        String[] hang = {"start", "now", "hang"};
        if (where.equals("enable")) {
            run("start", null, hang, 2);
        } else {
            Recorder.listen(this, "ServerLoadEvent", new Listener() { }, EventPriority.NORMAL, event -> run("start", event, hang, 2));
        }
    }

    /** Runs in onDisable. */
    void atTheEnd(Runnable work) {
        atTheEnd.add(work);
    }

    @Override
    public void onDisable() {
        writeState("state", "disabling");
        atTheEnd.forEach(Runnable::run);
        for (int line = 1; line <= disableLines; line++) {
            getLogger().info("last words " + line);
        }
        try {
            Thread.sleep(disableMillis);
        } catch (InterruptedException error) {
            writeState("state", "interrupted");
        }
        writeState("state", "disabled");
    }

    private void writeState(String key, Object value) {
        JsonObject line = new JsonObject();
        line.add(key, Journal.json(value));
        journal.write(line);
    }

    @Override
    public boolean onCommand(CommandSender sender, Command command, String label, String[] words) {
        String id = words.length > 0 ? words[0] : "?";
        try {
            start(id, words);
        } catch (Exception error) {
            answer(id, null, error);
        }
        return true;
    }

    private void start(String id, String[] words) throws Exception {
        switch (words[1]) {
            case "now" -> run(id, null, words, 2);
            case "when" -> {
                Run run = new Run(id, words, 3);
                runs.put(id, run);
                Recorder.listen(this, words[2], run, EventPriority.NORMAL, run::go);
                answer(id + ".set", "waiting for " + words[2], null);
            }
            case "every" -> {
                Run run = new Run(id, words, 3);
                runs.put(id, run);
                long ticks = Long.parseLong(words[2]);
                run.task = Bukkit.getScheduler().runTaskTimer(this, () -> run.go(null), ticks, ticks)::cancel;
                answer(id + ".set", "repeating", null);
            }
            case "every-async" -> {
                Run run = new Run(id, words, 3);
                runs.put(id, run);
                long ticks = Long.parseLong(words[2]);
                run.task = Bukkit.getScheduler().runTaskTimerAsynchronously(this, () -> run.go(null), ticks, ticks)::cancel;
                answer(id + ".set", "repeating", null);
            }
            case "later" -> Bukkit.getScheduler().runTaskLater(this, () -> run(id, null, words, 3), Long.parseLong(words[2]));
            case "async" -> Bukkit.getScheduler().runTaskAsynchronously(this, () -> run(id, null, words, 2));
            case "global" -> Bukkit.getGlobalRegionScheduler().execute(this, () -> run(id, null, words, 2));
            case "at" -> {
                World world = Bukkit.getWorld(words[2]);
                int x = Integer.parseInt(words[3]) >> 4;
                int z = Integer.parseInt(words[4]) >> 4;
                Bukkit.getRegionScheduler().execute(this, world, x, z, () -> run(id, null, words, 5));
            }
            case "with" -> Bukkit.getPlayerExact(words[2]).getScheduler()
                .execute(this, () -> run(id, null, words, 3), () -> answer(id, "retired", null), 1);
            default -> throw new IllegalArgumentException("Unknown way to run: " + words[1]);
        }
    }

    /** Runs the action that starts at this word and writes the answer. */
    private void run(String id, Event event, String[] words, int from) {
        try {
            answer(id, call(event, words, from), null);
        } catch (Throwable error) {
            answer(id, null, error);
        }
    }

    private Object call(Event event, String[] words, int from) throws Exception {
        Action action = actions.get(words[from]);
        if (action == null) {
            throw new IllegalArgumentException("Unknown action " + words[from]);
        }
        return action.run(new Action.Call(event, Arrays.copyOfRange(words, from + 1, words.length)));
    }

    void answer(String id, Object value, Throwable error) {
        JsonObject line = new JsonObject();
        line.addProperty("id", id);
        if (error == null) {
            line.add("answer", Journal.json(value));
        } else {
            line.addProperty("error", error.toString());
            line.addProperty("where", String.valueOf(Arrays.stream(error.getStackTrace()).limit(6).toList()));
            if (error.getCause() != null) {
                line.addProperty("cause", error.getCause() + " "
                    + Arrays.stream(error.getCause().getStackTrace()).limit(6).toList());
            }
        }
        journal.write(line);
    }

    /** An action that runs again and again. */
    private final class Run implements Listener {
        private final String id;
        private final String[] words;
        private final int from;
        private final AtomicLong count = new AtomicLong();
        private final AtomicLong errors = new AtomicLong();
        private final AtomicLong sum = new AtomicLong();
        private volatile Runnable task = () -> { };

        Run(String id, String[] words, int from) {
            this.id = id;
            this.words = words;
            this.from = from;
        }

        void go(Event event) {
            boolean written = count.incrementAndGet() <= WRITTEN_RUNS;
            try {
                Object value = call(event, words, from);
                if (value instanceof Integer number) {
                    sum.addAndGet(number);
                }
                if (written) {
                    answer(id, value, null);
                }
            } catch (Throwable error) {
                if (errors.incrementAndGet() <= WRITTEN_RUNS) {
                    answer(id, null, error);
                }
            }
        }

        void stop() {
            HandlerList.unregisterAll(this);
            task.run();
        }

        Map<String, Long> summary() {
            return Map.of("runs", count.get(), "errors", errors.get(), "sum", sum.get());
        }
    }
}
