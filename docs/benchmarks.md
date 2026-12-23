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

## Results

TPS that the players see, mean of three runs of 35 seconds. 4 cores of a Xeon at 2.1 GHz for the
server and the bots, view distance 8, simulation distance 6, a generated world, entity limits off,
`region_threading.threads = 4`. "Before" is the commit this work started from.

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
