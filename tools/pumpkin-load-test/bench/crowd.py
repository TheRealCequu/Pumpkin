"""Many players in groups that are far from each other, on Phynix or Paper."""
import json
import math
import os
import re
import shutil
import statistics
import time
import zipfile
from pathlib import Path

from harness import (
    BENCH,
    CORES,
    CpuSample,
    RESULTS,
    Session,
    free_memory_mb,
    log,
    memory_mb,
    problems,
    view_chunks,
)
from servers import FLAT_GROUND

# Every group has the middle of a region file of its own, with an unused one in every direction, so
# only the files of the groups in a run have to be there. The spawn is nobody's neighbour.
REGION_FILE = 512
GROUP_FILES = 2
FIRST_FILE = 2
COLUMNS = 16

# The players start on a square and stay close to their place: a crowd within 5x5 chunks.
GROUP_SIZE = 48
RADIUS = 16
# Chunks around the view of a player in the middle that the others of the group see too.
MARGIN = 3

# The first bots measure, which are in different groups. A fixed number, so that the additional
# packets don't depend on the players. More only if there are more groups.
MEASURING = 250

NATURAL_SPAWNS = "gamerule minecraft:spawn_mobs {}"


def group_file(group):
    return tuple(FIRST_FILE + GROUP_FILES * n for n in (group % COLUMNS, group // COLUMNS))


def group_center(group):
    return tuple(n * REGION_FILE + REGION_FILE // 2 for n in group_file(group))


def places(players, groups):
    """Bot `i` is in group `i % groups`."""
    result = []
    for i in range(players):
        x, z = group_center(i % groups)
        members = len(range(i % groups, players, groups))
        side = math.ceil(math.sqrt(members))
        column, row = divmod(i // groups, side)
        offset = lambda n: (n + 0.5) * GROUP_SIZE / side - GROUP_SIZE / 2
        result.append((round(x + offset(column), 1), FLAT_GROUND, round(z + offset(row), 1)))
    return result


def unused_files(groups):
    """Picks the region files that no player of these groups comes near to."""
    used = {group_file(group) for group in range(groups)} | {(0, 0), (-1, 0), (0, -1), (-1, -1)}

    def skip(name):
        match = re.fullmatch(r"r\.(-?\d+)\.(-?\d+)\.(mca|pump)", name)
        return bool(match) and not any(
            abs(int(match[1]) - x) <= 1 and abs(int(match[2]) - z) <= 1 for x, z in used
        )

    return skip


# --- world ----------------------------------------------------------------------------------


class Template:
    """The flat world of a server with the surroundings of the first groups, packed: the region
    files consist mostly of zeros."""

    def __init__(self, args, software):
        self.args, self.software = args, software
        self.path = BENCH / f"crowd-{software.name}-{args.view_distance}.zip"

    def groups(self):
        if not self.path.exists():
            return 0
        with zipfile.ZipFile(self.path) as archive:
            return int(archive.comment)

    def unpack(self, directory, groups):
        skip = unused_files(groups)
        with zipfile.ZipFile(self.path) as archive:
            names = [name for name in archive.namelist() if not skip(Path(name).name)]
            archive.extractall(directory, names)

    def pack(self, world, groups):
        partial = self.path.with_suffix(".part")
        with zipfile.ZipFile(partial, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as archive:
            archive.comment = str(groups).encode()
            for file in sorted(world.rglob("*")):
                if file.is_file() and "players" not in file.relative_to(world).parts:
                    archive.write(file, file.relative_to(world))
        partial.replace(self.path)

    def create(self):
        """Any server gives its world a normal generator, so that one is replaced before anything
        is generated for the groups."""
        session = Session(self.args, self.software, 1, 2, None, "template")
        session.close()
        world = session.directory / "world"
        self.software.make_flat(world)
        self.pack(world, 0)
        shutil.rmtree(session.directory)

    def grow(self, groups, batch=25):
        """Generates the surroundings of the groups that are missing, a few at a time."""
        if self.groups() == 0:
            self.create()
        while (done := self.groups()) < groups:
            wanted = min(groups, done + batch)
            log(f"generating the {self.software.name} world, groups {done + 1} to {wanted}")
            distance = self.args.view_distance + MARGIN
            unpack = lambda world: self.unpack(world, wanted)
            session = Session(self.args, self.software, wanted - done, distance, unpack, "template")
            try:
                session.server.send(NATURAL_SPAWNS.format("false"))
                centers = [group_center(group) for group in range(done, wanted)]
                session.join_at([(x, FLAT_GROUND, z) for x, z in centers], join_rate=5)
                if not session.wait_for_chunks(5, 600):
                    raise RuntimeError("the world was not generated in time")
                stopped = session.close()
                if stopped["exit_code"] != 0:
                    raise RuntimeError(f"the server did not stop cleanly: {stopped}")
                self.merge(session.directory / "world", done, wanted)
            finally:
                session.close()
                if not self.args.keep:
                    shutil.rmtree(session.directory, ignore_errors=True)

    def merge(self, world, done, groups):
        """The server only had the files it needed; the others are still in the old archive."""
        with zipfile.ZipFile(self.path) as archive:
            for name in archive.namelist():
                if not (world / name).exists():
                    archive.extract(name, world)
        self.pack(world, groups)
        log(f"{self.path.name}: {self.path.stat().st_size / 1e6:.1f} MB for {groups} groups")


# --- a run ----------------------------------------------------------------------------------


def run_name(args, software, players, groups, run):
    return f"{args.label}-{software.name}-crowd-{players}x{groups}-{run}"


def machine():
    cpuinfo = Path("/proc/cpuinfo").read_text()
    model = re.search(r"model name\s*:\s*(.*)", cpuinfo)
    meminfo = Path("/proc/meminfo").read_text()
    return {
        "cpu": model.group(1) if model else None,
        "cores": len(CORES),
        "memory_mb": int(re.search(r"MemTotal:\s+(\d+)", meminfo).group(1)) // 1024,
    }


def measure(args, software, players, groups, run):
    name = run_name(args, software, players, groups, run)
    result = {
        "label": args.label,
        "scenario": "crowd",
        "trial": args.trial,
        "server": software.name,
        "players": players,
        "groups": groups,
        "run": run,
        "server_binary": software.description,
        "java_args": args.java_args if software.name == "paper" else None,
        "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "machine": machine(),
        "bot_cores": args.bot_cores,
        "load_average": os.getloadavg(),
        "simulation_distance": args.simulation_distance,
        "view_distance": args.view_distance,
        "warm_up": args.warm_up,
        "set": args.set,
        "env": args.env,
    }
    session = None
    try:
        unpack = lambda world: Template(args, software).unpack(world, groups)
        session = Session(args, software, players, args.view_distance, unpack, name)
        server = session.server
        server.send(NATURAL_SPAWNS.format(str(args.mobs).lower()))
        result["mobs"] = args.mobs
        result["start_seconds"] = session.start_seconds
        result["server_cores"] = len(session.server_cores)
        result["memory_empty"] = memory_mb(server.pid)
        session.join_at(
            places(players, groups),
            f"--warm-up={args.warm_up}",
            f"--measuring={max(MEASURING, groups)}",
            join_rate=args.join_rate,
            behaviour=args.behaviour,
            duration=args.duration,
            radius=RADIUS,
        )
        log(f"{players} players joined, waiting for their chunks")
        result["chunks_settled"] = session.wait_for_chunks(5, 300)
        session.bots.send("start")
        if not session.bots.wait_line("^measuring$", args.warm_up + 60):
            raise RuntimeError("the bots did not start")

        first = CpuSample(server.pid, session.bots.pid)
        ticks, free = [], [free_memory_mb()]
        deadline = time.monotonic() + args.duration + 60
        while not session.bots.wait_line("^measured$", 5):
            session.check_alive()
            if time.monotonic() > deadline:
                raise RuntimeError("the bots did not finish")
            free.append(free_memory_mb())
            ticks.append(server.tick_query())
        last = CpuSample(server.pid, session.bots.pid)
        # The players go on until they are told to leave, so the server still has all of its load.
        result["cores"] = first.cores_until(last, software.thread_kind)
        result["memory"] = memory_mb(server.pid)
        result["bot_memory"] = memory_mb(session.bots.pid)
        result["least_free_memory_mb"] = min(free)
        result["mspt"] = ticks
        try:
            result["ticking"] = software.regions(server)
        except RuntimeError as error:  # what the players saw of such a server counts all the more
            log(f"{name}: {error}")
            result["ticking"] = None
        result["tick_kinds"] = software.tick_kinds
        result["heap_mb"] = software.heap_mb(server.pid)
        session.bots.send("leave")
        session.bots.process.wait(60)
        session.bot_reader.join(5)
        result["bots"] = json.loads(session.bot_output[0])
        result["bot_errors"] = [line for _, line in session.bots.lines if line.startswith("lost ")]
        result["per_group"] = per_group(result)
        result["limits"] = limits(result)
    except Exception as error:  # the other runs go on, the result says what happened
        log(f"{name} failed: {error!r}")
        result["error"] = repr(error)
    finally:
        if session:
            result["stop"] = session.close()
            result["problems"] = problems(session.server)
            if not args.keep:
                shutil.rmtree(session.directory, ignore_errors=True)
    (RESULTS / f"{name}.json").write_text(json.dumps(result))
    return result


def per_group(result):
    """What the players of every group saw, and the region the server had for them."""
    regions = (result["ticking"] or {}).get("regions", [])
    found = []
    for group in range(result["groups"]):
        bots = result["bots"]["per_bot"][group :: result["groups"]]
        measuring = [bot for bot in bots if "tps" in bot]
        x, z = group_center(group)
        reach = GROUP_SIZE / 2 + RADIUS + 1
        entry = {
            "at": (x, z),
            "players": len(bots),
            "lost": sum(bot["disconnect"] is not None for bot in bots),
            "astray": sum(
                max(abs(bot["position"][0] - x), abs(bot["position"][2] - z)) > reach
                for bot in bots
                if bot["disconnect"] is None
            ),
            "clock_tps": statistics.median(bot["clock_tps"] for bot in measuring),
            "tps": statistics.median(bot["tps"] for bot in measuring),
        }
        for percentile in ("p50", "p95", "p99"):
            entry[percentile] = statistics.median(bot["tick_interval_ms"][percentile] for bot in measuring)
        near = [region for region in regions if math.dist(region["at"], entry["at"]) < REGION_FILE]
        if len(near) == 1:
            entry["region"] = near[0]
        found.append(entry)
    return found


def limits(result):
    """What kept the server from doing better, or the numbers from being about the server."""
    cores, bots, groups = result["cores"], result["bots"], result["per_group"]
    own, others = cores["server"] + cores["bots"], cores["other"] + cores["steal"]
    playing = [bot for bot in bots["per_bot"] if bot["disconnect"] is None]
    found = {}
    if playing and (bots["client_tps"]["mean"] < 19.5 or bots["client_tick_interval_ms"]["p99"] > 75):
        found["bots"] = "the bots did not get enough CPU, they are a part of the lag"
    if cores["server"] > 0.93 * result["server_cores"]:
        found["cores"] = f"the server used all of its {result['server_cores']} cores"
    elif own > 0.93 * len(CORES):
        found["cores"] = f"the server and the bots together used all {len(CORES)} cores"
    if others > 0.1 * len(CORES):
        found["others"] = f"other programs used {others:.1f} cores"
    if not found and any(group["tps"] < 19.5 for group in groups if group["lost"] < group["players"]):
        found["server"] = f"the server lagged with cores to spare: its {result['tick_kinds'][0]} are the limit"
    if lost := bots["disconnected"]:
        found["lost"] = f"{lost} players lost the connection, the server had less to do"
    if any(bot["view_chunks"] < 0.95 * view_chunks(result["view_distance"]) for bot in playing):
        found["chunks"] = "some players did not have all chunks around them"
    if astray := sum(group["astray"] for group in groups):
        found["places"] = f"{astray} players were not at their place"
    if (result["ticking"] or {}).get("regions"):
        shared = sum(group["lost"] < group["players"] and "region" not in group for group in groups)
        if shared:
            found["regions"] = f"{shared} groups did not have a region of their own"
    return found


def worst_tps(result):
    return min(group["tps"] for group in result["per_group"])


def summary_line(result):
    if "error" in result:
        return f"FAILED {result['error']}"
    bots, cores = result["bots"], result["cores"]
    interval = bots["tick_interval_ms"]
    line = (
        f"tps of the worst group {worst_tps(result):.1f}"
        f" tick p50/p95/p99 {interval['p50']:.0f}/{interval['p95']:.0f}/{interval['p99']:.0f} ms"
        f" cores server {cores['server']} bots {cores['bots']} other {cores['other']}"
        f" memory {result['memory']['rss_mb']} MB lost {bots['disconnected']}"
    )
    return line + "".join(f"\n    limit: {text}" for text in result["limits"].values())


def run_all(args, software):
    ladder = [(players, groups) for players in args.players for groups in args.groups if groups <= players]
    Template(args, software).grow(max(groups for _, groups in ladder))
    if args.template_only:
        return
    for run in range(args.first_run, args.first_run + args.runs):
        for players, groups in ladder:
            log(f"{args.label}: {players} players in {groups} groups on {software.name}, run {run}")
            log(summary_line(measure(args, software, players, groups, run)))
