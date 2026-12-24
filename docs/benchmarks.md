# Benchmarks

`tools/pumpkin-load-test` joins bots that walk around like players. `bench/bench.py` builds the
scenarios with them and `bench/report.py` prints the results as a table:

```bash
cargo build --release -p pumpkin -p pumpkin-load-test
python3 tools/pumpkin-load-test/bench/bench.py --label regions --scenario all
python3 tools/pumpkin-load-test/bench/bench.py --label single-tick --scenario all \
    --set region_threading.enabled=false
python3 tools/pumpkin-load-test/bench/report.py single-tick regions
```

| Scenario | Players |
| --- | --- |
| `cluster` | 40 within 84x70 blocks |
| `lag-idle` | 20, each 3200 blocks from the next |
| `lag` | like `lag-idle`, with villagers (or `--load items`, `hoppers`, `observers` ...) around the first one |
| `spread` | 40, each 3200 blocks from the next |

Compare with the same load: the entity limits refuse a part of the villagers, so turn them off with
`--set performance.entities.limits.enabled=false`. Keep the machine idle otherwise.

## The built-in benchmark

How many players keep 20 TPS, found by `phynix --benchmark` ([how it works](benchmark.md)) with
view and simulation distance 16, of which the players see 12. The default is 10 for both by now,
which is a lighter load. 4 cores of a Xeon at 2.3 GHz with 16 GB for the server and the players, a
release build. The players walk, build, fight and chat in a clear night with monsters, on land that
is generated already.

| `--regions` | Groups of 5 all over the map | In one place |
| --- | --- | --- |
| `on` | 100 | 235 |
| `off` | 60 | 230 |
| `whole`, the world in one piece | 50 | 185 |

The same with a fixed number of players, two or more measurements of 20 seconds each. TPS of the
slowest region, or of the server tick without regions:

| Players | Groups, `on` | Groups, `off` | One place, `on` | One place, `off` |
| --- | --- | --- | --- | --- |
| 100 | 19.9 to 20.0 | 9.4 to 9.9 | 19.9 to 20.0 | 20.0 |
| 250 | 5.0 to 5.4 | 3.0 to 3.1 | 15.8 to 18.2 | 15.4 to 18.0 |
| 500 | 1.8 to 2.5 | out of memory | 0.3 | players time out |
| 1000 | 0.5 to 0.7 | out of memory | players time out | players time out |

"Out of memory" means that the benchmark ended its own server before the machine ran out of it.
With regions, all region threads are busy with 100 players in groups. In one place a single region
is the limit, and the tick gets much longer beyond about 250 players.

## Many players

With `--players`, the bots stand in groups instead, which are 1024 blocks apart and so have a
region each. A group starts on 48x48 blocks and walks around there. Several numbers after
`--players` and `--groups` run one after the other:

```bash
B="python3 tools/pumpkin-load-test/bench/bench.py --bot-cores 1 --runs 3 --duration 60"
$B --label phynix --players 1000 --groups 1 5 20 50 100 250
$B --label phynix --players 100 250 500 --groups 20
$B --label paper --paper ~/paper --players 1000 --groups 1 5 20 50 100 250
$B --label paper --paper ~/paper --players 100 250 500 --groups 20
python3 tools/pumpkin-load-test/bench/report.py --groups phynix paper
```

- `--paper` takes the directory of a Paper server that has been started there once and whose
  `eula.txt` you have accepted. The runs only read from it.
- `--bot-cores 1` keeps one core for the bots, the server gets the rest. Without it both compete
  for all cores.
- Every run is a JSON file in `target/bench/results`. `report.py` prints the tables, with
  `--groups` also one line for every group.
- The first run generates the world, a minute or more for every 25 groups. It is kept as a small
  archive for the next ones. While a run lasts, the world takes 10 MB of disk per group on Paper
  and half an MB on Phynix.
- A run stops by itself when less than 1 GB of memory is free (`--min-free-memory`).

The columns that need an explanation:

- **TPS of the players**: 250 of them send a harmless block action every 23 ms. Both servers confirm
  the actions of a player once per tick, so every confirmation is a tick. Players who lost the
  connection have 0 from then on. Ticks that catch up right after each other can count as one here,
  but not in **TPS the server counts**, which is Paper's world clock or what `/tps` says about the
  regions at the end.
- **Tick to tick** is a share of the time: during 5 % of it, the players were waiting for a tick
  that took longer than P95. A second without ticks is as much of it as 20 normal ones.
- **Work per tick** is the time from the start to the end of a tick, with the waiting for a core.
- **Ticks** are the region threads with their helpers and the server tick, or Paper's main thread.
- **Updates of every neighbour**: steps of each other player in the group that a player gets per
  second. A server that sends fewer has less to do.

"Limited by" says what kept a run below 20 TPS, or its numbers from being about the server:

| Word | Meaning |
| --- | --- |
| `server` | the region threads or Paper's main thread, there were cores to spare |
| `cores` | the server used all cores it had, more of them would help |
| `bots` | the bot process did not get enough CPU, so the lag is partly its own |
| `others` | other programs used more than a tenth of the machine |
| `lost` | players lost the connection, so the server had less to do |
| `chunks` | some players did not have all chunks around them yet |
| `places` | some players were not where their group is |
| `regions` | groups shared a region, or were split into several |

Both servers get the same flat world without mobs and structures, the same seed, view and
simulation distance, creative mode and compression threshold, and the players only walk. What is
not equal:

- Paper runs on a JVM that is warmed up for 30 seconds (`--warm-up`) and has 4 GB of heap
  (`--java-args`), so its memory says little. The heap in use is in brackets.
- Java's own flags are the default ones. Others go into `--java-args` too.
- Phynix compresses at level 4, Paper at the default of its library.
- Paper's connection throttle is off, because all bots have the same address, and so is the
  profiler it always has running.
- The locator bar is off, because Phynix doesn't have it. It is on by default on Paper, which then
  goes through all other players for every step of each.
- Phynix also answers every block action of the 250 players with the state of that block.
- At the same simulation distance Paper keeps more chunks ticking around players who walk, see
  "Ticking chunks".
- Paper does more for every player that Phynix doesn't do yet, and the other way around.

## Results

TPS that the players see, mean of three runs of 35 seconds. 4 cores of a Xeon at 2.1 GHz for the
server and the bots, view distance 8, simulation distance 6, a generated world, entity limits off,
`region_threading.threads = 4`. "Before" is the commit this work started from. The bots counted
the ticks with one ping at a time back then, which misses some when a busy server answers late.

| Scenario | Before | Regions off | Regions on |
| --- | --- | --- | --- |
| `cluster` | 20.0 | 20.0 | 20.0 |
| `lag-idle` | 9.9 | 19.8 | 20.0 |
| `lag`, 406 villagers | 5.4 | 17.5 | 20.0 |
| `lag`, 1506 villagers, no throttling: the other players | not measured | 4.7 | 20.0 |
| `lag`, 1506 villagers, no throttling: the player next to them | not measured | 4.7 | 5.3 |
| `spread` | 2.7 | 8.2 | 13.1 |

`spread` keeps all cores busy, so more cores would help. With regions, 95 % of the ticks reach the
players within 87 ms there, before within 407 ms.

## Single optimisations

Time per tick of the busiest region, with regions, one option changed at a time:

| Option | Load | Off | On |
| --- | --- | --- | --- |
| `entities.tick_throttling` | 406 villagers, before the lookup below | 322 ms | 121 ms |
| Looking up villages in memory (no option) | 406 villagers, no throttling | 320 ms | 33 ms |
| `redstone.update_throttling` | 20,000 observers that trigger each other | 72 ms | 21 ms |
| `items.lazy_ticking` | 5000 items | 42 ms | 29 ms |
| `block_entities.lazy_hoppers` | 6400 hoppers | 15.3 ms | 12.2 ms |

`block_entities.tick_throttling` hardly helps so far: 60,000 idle furnaces take 45 ms without it and
39 ms with it, not much more than the runs differ from each other.

The redstone throttling delays the ticks over its budget, so an overloaded clock runs slower.
