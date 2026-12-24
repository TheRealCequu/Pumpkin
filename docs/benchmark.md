# How many players does my server take?

Phynix can measure that itself. It starts a second server with a world of its own, lets simulated
players join and play, and looks for the highest number it can keep at 20 TPS.

```bash
./phynix-X64-Linux --benchmark # the name of your program
```

This takes about 15 minutes. At the end it says something like this:

```
This server keeps 20 TPS with about 100 players spread over the map in groups of 5, or about 235 in one place.
Players in one place: The limit is how fast a single region ticks: players in one place share a region, and it can't use all CPU cores.
Without plugins and without new land being generated: both can cost a lot on a real server.
All numbers and how they were measured: logs/benchmark-2026-12-23_14-52-01.json
```

- **Your server stays as it is.** World, players, `phynix.toml`, bans and operators are never
  changed. Everything happens in the folder `phynix-benchmark-tmp`, which is deleted at the end. If
  the benchmark was killed, the next start of the server deletes it.
- **Your settings count.** View distance, regions, entity limits and compression come from your
  `phynix.toml`. The players see at most 12 chunks, like a Minecraft client that nobody has changed.
  If yours see more, add `--view-distance 16`.
- **Stop it** with Ctrl+C or by typing `stop`.
- **Best with the server stopped.** Players who are online feel heavy lag meanwhile, and the
  result is lower than it could be.

## From a running server

Without a shell, for example on a panel, use the console or the game as an operator of level 4:

| Command | What it does |
| --- | --- |
| `/phynix benchmark start` | Says what happens to your players and asks |
| `/phynix benchmark start confirm` | Starts, within two minutes after the question |
| `/phynix benchmark` | How far it is, or the last result |
| `/phynix benchmark stop` | Stops it |

Your server and the benchmark share the memory, so both have to fit.

## Options

`--benchmark --help` lists them all.

| Option | What it does |
| --- | --- |
| `--players 100` | Measures 100 players instead of looking for the highest number |
| `--spread groups,together,alone` | Groups of five, everybody in one place, everybody alone |
| `--regions off` | Compares with regions turned off (`off`) or with the world in one piece (`whole`) |
| `--threads 6` | Region threads |
| `--view-distance 8` | Chunks the players see, otherwise 12, at most what your settings allow |
| `--scenario walk` | Players only walk (`walk`) or stand (`stand`) instead of playing |
| `--time 30` | Seconds of every measurement |

## How good are the numbers?

The players log in like real ones and walk, build, open chests, fight and chat, in a clear night
with monsters around. They run on the same machine, so a real server has a little more CPU left.
Real players also explore new land, and plugins cost time. Plan with some reserve.

The benchmark needs about 2 GB of free memory. It refuses to start with less, and it ends its own
server before the memory runs out.
