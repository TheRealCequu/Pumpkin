# Plugin tests

Starts a server with Java plugins, lets bots play on it, and compares what the bots see with what is expected. The same
tests run on Paper, which decides what is right.

- `src`: the bots. One process holds them all, it takes and gives JSON lines (`src/main.rs`).
- `probe`: a plugin that writes the events it gets into `probe.jsonl` in the server's folder and runs actions for the tests.
- `run.py`, `server.py`, `bots.py`, `testing.py`: the runner. It needs Python 3.11 and nothing else.
- `tests`: the tests.

## Running

```sh
cargo build -p phynix-plugin-tests -p pumpkin
JAVA_HOME=... probe/build.sh PAPER/libraries probe.jar

./run.py --server phynix --binary target/debug/phynix --bots target/debug/phynix-test-bots --probe probe.jar \
    --paper-cache PAPER --jars PLUGINS --work /var/tmp
```

`PAPER` is a folder in which Paper has unpacked its `cache`, `libraries` and `versions`. `PLUGINS` holds the plugin jars.
`--list` shows the tests. Names and patterns choose some of them: `./run.py ... 'freeze_*' soak`.

Some tests need neither Java nor plugins, `--binary` and `--bots` are enough for them: `items_teleport_click`,
`terminal_lines` and `terminal_busy`.

A baseline of Paper needs an `eula.txt` whose owner has agreed to Minecraft's EULA. The tool never writes one.

```sh
./run.py --server paper --binary PAPER/paper-*.jar --eula eula.txt ... --results paper.json
./run.py --server phynix --binary target/debug/phynix ... --baseline paper.json
```

`--prove` also runs each test in its broken cases. Every one has to be noticed by the step that is meant for it, otherwise
that step proves nothing. Before a release: `--players 20 --minutes 30`, `freeze_raid`, and `soak --minutes 360`.

## The probe

`/probe ID HOW ACTION ARGUMENTS` answers with a line `{"id": ID, "answer": ...}` or `{"id": ID, "error": ...}`.

| HOW | |
|---|---|
| `now` | in the command |
| `when EVENT` | in each event of this kind, `EVENT` is the simple name of its class |
| `every TICKS`, `every-async TICKS`, `later TICKS`, `async` | with the Bukkit scheduler |
| `at WORLD X Z`, `with PLAYER`, `global` | with the schedulers of Folia |

The actions are in the `*Probe.java` of their area, `actions.put("name", call -> ...)` is all that a new one needs. In a
test: `t.server.probe("block world 0 64 0")`, `run = t.server.when("BlockBreakEvent", "cancel")`.
`probe ID now record 3 EVENT...` counts events and writes the first three of each with all their getters. That works for
every Bukkit and Paper event without more code; the ones that are tested, with
what they have to say, are `EXPECTED` in `tests/events.py`. With `--baseline` all their values are compared.

## A new test

```python
@test(plugins=["LuckPerms"], broken={"nobody asks": "the answer comes"})
def my_test(t):
    bot = t.bot("Name", op=True)
    if not t.broken_by("nobody asks"):
        bot.command("lp info")
    t.like("the answer comes", "Running LuckPerms", ...)
```

`plugins=None` gives the test a server without any plugin and without the probe.

Every "nothing happened" needs a step before it in which the same action did happen. `alone=True` gives the test a server
of its own, it has to be there when the test stops the server or may freeze it.
