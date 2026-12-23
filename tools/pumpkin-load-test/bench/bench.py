#!/usr/bin/env python3
"""Runs load scenarios against a server and stores one JSON result per run.

    cargo build --release -p pumpkin -p pumpkin-load-test
    bench.py --label regions --scenario all
    bench.py --label single-tick --set region_threading.enabled=false --scenario all
    report.py single-tick regions

    bench.py --label phynix --players 1000 --groups 1 5 20 50 100 250
    bench.py --label paper --players 1000 --groups 20 --paper DIRECTORY
    report.py phynix paper

Every run copies the pre-generated world (made on first use, takes a while) into a fresh
directory, starts the server there, joins the bots, puts them in place, waits until no chunk has
arrived for a while and then measures. Keep the machine idle otherwise: "Other cores" in the
table should be close to 0. Everything is stored in `target/bench`, or in $BENCH_DIR.
"""
import argparse
import json
import os
import re
import shutil
import signal
import sys
import time
from pathlib import Path

import crowd
from harness import (
    BENCH,
    CORES,
    CpuSample,
    HEIGHT,
    RESULTS,
    Session,
    TARGET,
    log,
    memory_mb,
    problems,
)
from servers import Paper, Phynix

TEMPLATE = BENCH / "world-template"

SPACING = 3200  # blocks between the bots of the spread scenarios
COLUMNS, ROWS = 7, 6
CLUSTER_CENTER = (1600, 1600)  # between the spread positions
CLUSTER_SPACING = 14  # 7 x 6 bots in 84 x 70 blocks


def grid(count, spacing, center):
    return [
        (
            center[0] + (i % COLUMNS - (COLUMNS - 1) // 2) * spacing,
            center[1] + (i // COLUMNS - (ROWS - 1) // 2) * spacing,
        )
        for i in range(count)
    ]


def spread(count):
    return grid(count, SPACING, (0, 0))


def cluster(count):
    return grid(count, CLUSTER_SPACING, CLUSTER_CENTER)


SCENARIOS = {
    "spread": {"bots": 40, "positions": spread},
    "cluster": {"bots": 40, "positions": cluster},
    "lag": {"bots": 20, "positions": spread, "load": True},
    # The lag scenario without the load, to tell the load's cost apart.
    "lag-idle": {"bots": 20, "positions": spread},
}


# --- runs -----------------------------------------------------------------------------------


def summon_grid(entity, count, center, height, spacing, nbt=""):
    side = int(count**0.5 + 0.999)
    for i in range(count):
        x = center[0] + (i % side - side / 2) * spacing
        z = center[1] + (i // side - side / 2) * spacing
        yield f"summon {entity} {x:.2f} {height} {z:.2f} {nbt}".rstrip()


LOADS = {
    # name: (commands before, entity, default count, spacing, nbt)
    "cows": ([], "minecraft:cow", 2000, 0.4, ""),
    "villagers": ([], "minecraft:villager", 1500, 0.4, ""),
    "zombies": ([], "minecraft:zombie", 1500, 0.4, ""),
    "tnt-minecarts": ([], "minecraft:tnt_minecart", 2000, 0.4, ""),
    "items": ([], "minecraft:item", 5000, 0.2, '{{Item:{{id:"minecraft:stick",count:1,components:{{"minecraft:custom_data":{{n:{i}}}}}}},Age:-32768s}}'),
}


def fill_layers(blocks):
    """Fills the glass box with blocks, `blocks` tells what goes into column x and layer y."""
    def commands(x0, x1, floor, z0, z1, layers):
        for layer in range(layers):
            for x in range(x0 + 1, x1):
                yield f"fill {x} {floor + 1 + layer} {z0 + 1} {x} {floor + 1 + layer} {z1 - 1} {blocks(x, layer)}"
    return commands


# Loads made of blocks: `--load-count` layers in a box of 41 x 41 blocks.
BLOCK_LOADS = {
    "furnaces": fill_layers(lambda x, y: "minecraft:furnace"),
    "hoppers": fill_layers(lambda x, y: "minecraft:hopper[facing=down]"),
    # Pairs of observers that watch each other are clocks.
    "observers": fill_layers(
        lambda x, y: f"minecraft:observer[facing={'east' if x % 2 else 'west'}]" if y % 2 == 0 else "minecraft:air"
    ),
}


def load_commands(name, count, center):
    if name in BLOCK_LOADS:
        floor = HEIGHT + 20
        x0, x1, z0, z1 = (int(c + d) for c in center for d in (-21, 21))
        layers = count or 4
        yield f"fill {x0} {floor} {z0} {x1} {floor + layers + 2} {z1} minecraft:glass hollow"
        yield from BLOCK_LOADS[name](x0, x1, floor, z0, z1, layers)
        return
    before, entity, default_count, spacing, nbt = LOADS[name]
    count = count or default_count
    # A closed glass box keeps the load together and off the terrain.
    side = int(count**0.5 + 0.999) * spacing / 2 + 2
    floor = HEIGHT + 20
    x0, x1 = int(center[0] - side), int(center[0] + side)
    z0, z1 = int(center[1] - side), int(center[1] + side)
    yield f"fill {x0} {floor} {z0} {x1} {floor + 6} {z1} minecraft:glass hollow"
    yield f"fill {x0} {floor} {z0} {x1} {floor} {z1} minecraft:stone"
    yield from before
    for i, command in enumerate(summon_grid(entity, count, center, floor + 1, spacing, nbt)):
        yield command.format(i=i) if nbt else command


def region_query(server):
    """TPS, milliseconds per tick and utilisation of the busiest regions, from `tps 50`."""
    since = len(server.lines)
    server.send("tps 50")
    server.drain()
    time.sleep(0.5)
    found = [
        re.search(r"([\d.]+) TPS\s+([\d.]+)ms\s+([\d.]+)%", line) for _, line in server.lines[since:]
    ]
    return [[float(value) for value in match.groups()] for match in found if match]


def start(args, bots, view_distance, world, name):
    def copy_world(directory):
        # Without the saved players every bot joins at the spawn, as on the first run.
        ignored = lambda folder, _: ["players"] if Path(folder) == world else []
        shutil.copytree(world, directory, ignore=ignored)

    return Session(args, Phynix(args), bots, view_distance, copy_world if world else None, name)


def measure(args, scenario, run):
    name = f"{args.label}-{scenario}-{run}"
    spec = SCENARIOS[scenario]
    positions = spec["positions"](spec["bots"])
    result = {
        "label": args.label,
        "scenario": scenario,
        "run": run,
        "server_binary": str(args.server),
        "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "load_average": os.getloadavg(),
        "simulation_distance": args.simulation_distance,
        "view_distance": args.view_distance,
        "set": args.set,
        "env": args.env,
    }
    session = None
    try:
        session = start(args, spec["bots"], args.view_distance, TEMPLATE, name)
        server = session.server
        result["start_seconds"] = session.start_seconds
        session.join(args.behaviour, args.duration, args.radius)
        session.place(positions)
        result["chunks_settled"] = session.settle(4, 90)
        result["chunks_missing"] = session.missing_chunks()
        if spec.get("load"):
            commands = list(load_commands(args.load, args.load_count, positions[0]))
            for command in commands:
                server.send(command)
            server.drain()
            result["load"] = {"kind": args.load, "commands": len(commands)}
        time.sleep(args.warmup)

        result["entities"] = server.query(
            "execute if entity @e", r"[Cc]ount: (\d+)"
        )
        if spec.get("load") and args.load in LOADS:
            entity = LOADS[args.load][1]
            result["load"]["entities"] = server.query(
                f"execute if entity @e[type={entity}]", r"[Cc]ount: (\d+)"
            )
        first = CpuSample(server.pid, session.bots.pid)
        clock = [(time.monotonic(), server.query("time query gametime", r"game time is (\d+)"))]
        session.bots.send("start")
        ticks = []
        deadline = time.monotonic() + args.duration
        while (left := deadline - time.monotonic()) > 0:
            time.sleep(min(left, 5))
            if left > 5:
                ticks.append(server.tick_query())
        last = CpuSample(server.pid, session.bots.pid)
        clock.append((time.monotonic(), server.query("time query gametime", r"game time is (\d+)")))
        result["regions"] = region_query(server)
        result["memory"] = memory_mb(server.pid)
        result["cores"] = first.cores_until(last)
        result["mspt"] = ticks
        if clock[0][1] and clock[1][1]:
            result["game_time_tps"] = round(
                (int(clock[1][1]) - int(clock[0][1])) / (clock[1][0] - clock[0][0]), 2
            )
        session.bots.send("leave")
        session.bots.process.wait(60)
        session.bot_reader.join(5)
        result["bots"] = json.loads(session.bot_output[0])
        result["bot_errors"] = [
            line for _, line in session.bots.lines if not line.startswith("status")
        ]
    except Exception as error:  # the other runs go on, the result says what happened
        log(f"{name} failed: {error!r}")
        result["error"] = repr(error)
    finally:
        if session:
            result["stop"] = session.close()
            result["problems"] = problems(session.server)
            if not args.keep:
                shutil.rmtree(session.directory, ignore_errors=True)
    (RESULTS / f"{name}.json").write_text(json.dumps(result, indent=1))
    return result


def make_template(args):
    """Generates everything the scenarios can see, with margin for the walking.

    A few places at a time and with server restarts in between: with all bots spread out at once
    the server blocks its tick on the generation and needs more than 4 GB. The finished batches
    are kept, so an interrupted generation goes on where it was.
    """
    distance = args.view_distance + 3
    count = max(spec["bots"] for spec in SCENARIOS.values())
    size = 5
    places = spread(count)
    batches = [places[i : i + size] for i in range(0, count, size)] + [cluster(count)]
    partial = BENCH / "world-template-partial"
    done_file = BENCH / "world-template-partial.done"
    done = int(done_file.read_text()) if partial.exists() and done_file.exists() else 0
    stalls = 0
    while done < len(batches):
        positions = batches[done]
        log(f"generating the template world, part {done + 1} of {len(batches)}")
        source = partial if partial.exists() else None
        session = start(args, len(positions), distance, source, "template")
        try:
            session.join()
            session.place(positions)
            started = time.monotonic()
            settled = session.settle(10, 600)
            log(f"settled: {settled} after {time.monotonic() - started:.0f}s: {session.status()}")
        finally:
            stopped = session.close()
            log(f"server stopped: {stopped}")
        if stopped["exit_code"] != 0:
            raise RuntimeError("the server did not stop cleanly")
        # What a stalled server generated is saved, so the same part goes on once with a fresh
        # server and is then taken as it is.
        shutil.rmtree(partial, ignore_errors=True)
        shutil.move(session.directory / "world", partial)
        shutil.rmtree(session.directory, ignore_errors=True)
        stalls = 0 if settled else stalls + 1
        if settled or stalls > 1:
            if not settled:
                log(f"warning: part {done + 1} may be incomplete, going on")
            done, stalls = done + 1, 0
        done_file.write_text(str(done))
    shutil.rmtree(TEMPLATE, ignore_errors=True)
    partial.rename(TEMPLATE)
    done_file.unlink()


def summary_line(result):
    line = short_line(result)
    if load := result.get("load"):
        line += f" load {load['kind']} {load.get('entities', '')}"
    if regions := result.get("regions"):
        line += " slowest region " + "/".join(map(str, max(regions, key=lambda region: region[1])))
    return line


def short_line(result):
    if "error" in result:
        return f"FAILED {result['error']}"
    bots, cores = result["bots"], result["cores"]
    return (
        f"tps min/mean {bots['tps']['min']:.1f}/{bots['tps']['mean']:.1f}"
        f" latency p50/p95/max {bots['tick_latency_ms']['p50']:.0f}/"
        f"{bots['tick_latency_ms']['p95']:.0f}/{bots['tick_latency_ms']['max']:.0f} ms"
        f" mspt {[t and t.get('avg') for t in result['mspt']]}"
        f" cores server {cores['server']} bots {cores['bots']} other {cores['other']}"
        f" lost {bots['disconnected']}"
    )


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--server", type=Path, default=TARGET / "release/phynix")
    parser.add_argument("--bots-binary", type=Path, default=TARGET / "release/pumpkin-load-test")
    parser.add_argument("--label", default="local", help="name of the result files")
    parser.add_argument("--scenario", nargs="+", default=["all"], choices=["all", *SCENARIOS])
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--first-run", type=int, default=1, help="number of the first run")
    parser.add_argument("--duration", type=int, default=35, help="seconds to measure")
    parser.add_argument("--warmup", type=float, default=6, help="seconds between settled and measuring")
    parser.add_argument("--behaviour", default="walk", choices=["stand", "walk", "circle"])
    parser.add_argument("--radius", type=int, default=32)
    parser.add_argument("--view-distance", type=int, default=8)
    parser.add_argument("--simulation-distance", type=int, default=6)
    parser.add_argument("--load", default="villagers", choices=[*LOADS, *BLOCK_LOADS], help="load of the lag scenario")
    parser.add_argument("--load-count", type=int, help="entities, or layers of blocks")
    parser.add_argument("--players", type=int, nargs="+", help="run crowds of this many players instead")
    parser.add_argument("--groups", type=int, nargs="+", default=[1], help="groups to split the players into")
    parser.add_argument("--paper", type=Path, metavar="DIRECTORY",
                        help="use the Paper server there, which has been started once, for the crowds")
    parser.add_argument("--java", default="java")
    parser.add_argument("--java-args", default="-Xms4G -Xmx4G")
    parser.add_argument("--join-rate", type=int, default=20, help="players that join per second")
    parser.add_argument("--warm-up", type=int, default=30, help="seconds the crowds walk before measuring")
    parser.add_argument("--mobs", action="store_true", help="let mobs spawn around the crowds")
    parser.add_argument("--bot-cores", type=int, default=0,
                        help="cores for the bots alone, the server gets the others")
    parser.add_argument("--min-free-memory", type=int, default=1000, help="stop when less MB are free")
    parser.add_argument("--trial", action="store_true", help="mark the results as not measured properly")
    parser.add_argument("--set", action="append", default=[], metavar="a.b=VALUE",
                        help="config value (TOML), on top of the bench config")
    parser.add_argument("--config-extra", action="append", default=[], help="TOML file to merge in")
    parser.add_argument("--env", action="append", default=[], metavar="KEY=VALUE")
    parser.add_argument("--port", type=int, default=25599)
    parser.add_argument("--temp", type=Path, default=BENCH / "tmp")
    parser.add_argument("--keep", action="store_true", help="keep the server directories")
    parser.add_argument("--new-template", action="store_true", help="generate the world again")
    parser.add_argument("--template-only", action="store_true")
    args = parser.parse_args()
    # SIGINT is ignored in background jobs of a script; both have to clean up the processes.
    for stop in (signal.SIGINT, signal.SIGTERM):
        signal.signal(stop, lambda number, _: sys.exit(128 + number))
    args.server = args.server.resolve()
    args.bots_binary = args.bots_binary.resolve()
    args.temp.mkdir(parents=True, exist_ok=True)
    RESULTS.mkdir(parents=True, exist_ok=True)

    if args.players:
        if args.bot_cores >= len(CORES):
            parser.error("the server needs a core too")
        crowd.run_all(args, Paper(args) if args.paper else Phynix(args))
        return
    if args.new_template or not TEMPLATE.exists():
        make_template(args)
    if args.template_only:
        return
    scenarios = ["spread", "cluster", "lag"] if "all" in args.scenario else args.scenario
    for run in range(args.first_run, args.first_run + args.runs):
        for scenario in scenarios:
            log(f"{args.label} {scenario} run {run}")
            log(summary_line(measure(args, scenario, run)))


if __name__ == "__main__":
    main()
