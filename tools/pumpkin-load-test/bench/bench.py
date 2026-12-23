#!/usr/bin/env python3
"""Runs load scenarios against a Phynix server binary and stores one JSON result per run.

    cargo build --release -p pumpkin -p pumpkin-load-test
    bench.py --label regions --scenario all
    bench.py --label single-tick --set region_threading.enabled=false --scenario all
    report.py single-tick regions

Every run copies the pre-generated world (made on first use, takes a while) into a fresh
directory, starts the server there, joins the bots, puts them in place, waits until no chunk has
arrived for a while and then measures. Keep the machine idle otherwise: "Other cores" in the
table should be close to 0. Everything is stored in `target/bench`.
"""
import argparse
import contextlib
import ctypes
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from pathlib import Path

TARGET = Path(__file__).resolve().parents[3] / "target"
BENCH = TARGET / "bench"
RESULTS = BENCH / "results"
TEMPLATE = BENCH / "world-template"
SEED = "20261222"
CLK_TCK = os.sysconf("SC_CLK_TCK")
CORES = os.cpu_count()

SPACING = 3200  # blocks between the bots of the spread scenarios
COLUMNS, ROWS = 7, 6
HEIGHT = 120
CLUSTER_CENTER = (1600, 1600)  # between the spread positions
CLUSTER_SPACING = 14  # 7 x 6 bots in 84 x 70 blocks

ANSI = re.compile(r"\x1b\[[0-9;]*m")


def grid(count, spacing, center):
    return [
        (
            center[0] + (i % COLUMNS - (COLUMNS - 1) // 2) * spacing,
            center[1] + (i // COLUMNS - (ROWS - 1) // 2) * spacing,
        )
        for i in range(count)
    ]


def view_chunks(distance):
    """How many chunks the server sends for a view distance (`Cylindrical::is_within_distance`)."""
    span = range(-distance - 2, distance + 3)
    return sum(
        max(0, abs(x) - 2) ** 2 + max(0, abs(z) - 2) ** 2 < distance**2 for x in span for z in span
    )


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


def log(message):
    print(f"[{time.strftime('%H:%M:%S')}] {message}", file=sys.stderr, flush=True)


# --- config ---------------------------------------------------------------------------------


def base_config(port, view_distance, simulation_distance):
    return {
        "seed": SEED,
        "default_gamemode": "Creative",
        "force_gamemode": True,
        "allow_nether": False,
        "allow_end": False,
        "networking": {
            "java": {
                "address": f"127.0.0.1:{port}",
                "encryption": False,
                "online_mode": False,
                "view_distance": view_distance,
                "simulation_distance": simulation_distance,
            },
            "bedrock": {"enabled": False, "online_mode": False},
        },
        "commands": {"use_tty": False, "broadcast_console_to_ops": False},
        "logging": {"color": False},
        "update_checker": {"enabled": False},
        "telemetry": {"enabled": False},
    }


def merge(base, extra):
    for key, value in extra.items():
        if isinstance(value, dict) and isinstance(base.get(key), dict):
            merge(base[key], value)
        else:
            base[key] = value
    return base


def parse_set(assignment):
    path, _, raw = assignment.partition("=")
    try:
        value = tomllib.loads(f"value = {raw}")["value"]
    except tomllib.TOMLDecodeError:
        value = raw
    for key in reversed(path.split(".")):
        value = {key: value}
    return value


def to_toml(table, prefix=()):
    lines, tables = [], []
    for key, value in table.items():
        if isinstance(value, dict):
            tables.append((key, value))
        else:
            # JSON strings, numbers, booleans and flat lists are valid TOML.
            lines.append(f"{key} = {json.dumps(value)}")
    text = "\n".join(lines) + "\n"
    if prefix and lines:
        text = f"[{'.'.join(prefix)}]\n{text}"
    for key, value in tables:
        text += to_toml(value, (*prefix, key))
    return text


# --- processes ------------------------------------------------------------------------------


LIBC = ctypes.CDLL(None)


def die_with_parent():
    PR_SET_PDEATHSIG = 1
    LIBC.prctl(PR_SET_PDEATHSIG, signal.SIGTERM)


class Process:
    """A child whose output is kept with arrival times."""

    def __init__(self, command, **options):
        self.lines = []
        self.changed = threading.Condition()
        self.process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            text=True,
            errors="replace",
            bufsize=1,
            preexec_fn=die_with_parent,
            **options,
        )
        self.pid = self.process.pid

    def read(self, stream, log_path=None):
        def run():
            sink = open(log_path, "w") if log_path else None
            for line in stream:
                line = ANSI.sub("", line.rstrip("\n"))
                if sink:
                    sink.write(line + "\n")
                    sink.flush()
                with self.changed:
                    self.lines.append((time.monotonic(), line))
                    self.changed.notify_all()
            with self.changed:
                self.changed.notify_all()

        thread = threading.Thread(target=run, daemon=True)
        thread.start()
        return thread

    def send(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def wait_line(self, pattern, timeout, since=0):
        """The match of the first line from index `since` on, None on timeout or exit."""
        regex, deadline, index = re.compile(pattern), time.monotonic() + timeout, since
        with self.changed:
            while True:
                while index < len(self.lines):
                    if match := regex.search(self.lines[index][1]):
                        return match
                    index += 1
                left = deadline - time.monotonic()
                if left <= 0 or self.process.poll() is not None:
                    return None
                self.changed.wait(min(left, 0.5))


class Server(Process):
    def __init__(self, binary, directory, env, log_path):
        super().__init__(
            [str(binary)],
            cwd=directory,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        self.reader = self.read(self.process.stdout, log_path)
        self.markers = 0

    def query(self, command, pattern, timeout=10):
        since = len(self.lines)
        self.send(command)
        match = self.wait_line(pattern, timeout, since)
        return match.group(1) if match else None

    def drain(self, timeout=120):
        """Waits until every command sent so far has run; the console runs them in order."""
        self.markers += 1
        marker = f"bench-marker-{self.markers}"
        since = len(self.lines)
        self.send(f"say {marker}")
        if not self.wait_line(marker, timeout, since):
            raise RuntimeError("the console did not answer")

    def stop(self):
        started = time.monotonic()
        with contextlib.suppress(OSError):
            self.send("stop")
        for how in (None, signal.SIGTERM, signal.SIGKILL):
            if how:
                log(f"server ignores stop, sending {how.name}")
                self.process.send_signal(how)
            try:
                code = self.process.wait(90)
                break
            except subprocess.TimeoutExpired:
                code = None
        self.reader.join(5)
        return {"exit_code": code, "seconds": round(time.monotonic() - started, 1)}


# --- /proc ----------------------------------------------------------------------------------


def stat_fields(path):
    text = Path(path).read_text()
    name = text[text.index("(") + 1 : text.rindex(")")]
    return name, text[text.rindex(")") + 2 :].split()


def cpu_seconds(pid):
    _, fields = stat_fields(f"/proc/{pid}/stat")
    return (int(fields[11]) + int(fields[12])) / CLK_TCK


def thread_seconds(pid):
    """CPU seconds by thread name, numbered threads added up."""
    result = {}
    for task in Path(f"/proc/{pid}/task").iterdir():
        with contextlib.suppress(OSError, ValueError):
            name, fields = stat_fields(task / "stat")
            name = re.sub(r"[-\d]+$", "", name)
            result[name] = result.get(name, 0) + (int(fields[11]) + int(fields[12])) / CLK_TCK
    return result


def machine_busy_seconds():
    fields = [int(x) for x in Path("/proc/stat").read_text().split("\n", 1)[0].split()[1:]]
    user, nice, system, idle, iowait, irq, softirq, steal = fields[:8]
    return (user + nice + system + irq + softirq) / CLK_TCK, steal / CLK_TCK


def memory_mb(pid):
    status = Path(f"/proc/{pid}/status").read_text()
    return {
        key: int(re.search(rf"{field}:\s+(\d+)", status).group(1)) // 1024
        for key, field in (("rss_mb", "VmRSS"), ("peak_rss_mb", "VmHWM"))
    }


class CpuSample:
    def __init__(self, server, bots):
        self.at = time.monotonic()
        self.server = cpu_seconds(server)
        self.threads = thread_seconds(server)
        self.bots = cpu_seconds(bots)
        self.busy, self.steal = machine_busy_seconds()

    def cores_until(self, end):
        seconds = end.at - self.at
        server, bots = end.server - self.server, end.bots - self.bots
        threads = {
            name: round((value - self.threads.get(name, 0)) / seconds, 2)
            for name, value in end.threads.items()
        }
        return {
            "seconds": round(seconds, 2),
            "server": round(server / seconds, 2),
            "server_threads": {
                name: value
                for name, value in sorted(threads.items(), key=lambda item: -item[1])
                if value >= 0.01
            },
            "bots": round(bots / seconds, 2),
            "other": round((end.busy - self.busy - server - bots) / seconds, 2),
            "steal": round((end.steal - self.steal) / seconds, 2),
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


PREPARE = [
    "gamerule minecraft:advance_time false",
    "gamerule minecraft:advance_weather false",
    "gamerule minecraft:send_command_feedback true",
    "gamerule minecraft:max_entity_cramming 0",
    "gamerule minecraft:spawn_patrols false",
    "gamerule minecraft:spawn_wandering_traders false",
    "gamerule minecraft:max_block_modifications 1000000",
    "time set noon",
    "weather clear",
]


class Session:
    """A running server with its bots."""

    def __init__(self, args, bots, view_distance, world, name):
        self.directory = Path(tempfile.mkdtemp(prefix=f"pumpkin-{name}-", dir=args.temp))
        self.server = self.bots = None
        self.bot_count = bots
        if world:
            # Without the saved players every bot joins at the spawn, as on the first run.
            shutil.copytree(
                world,
                self.directory / "world",
                ignore=lambda folder, _: ["players"] if Path(folder) == Path(world) else [],
            )
        config = base_config(args.port, view_distance, args.simulation_distance)
        for extra in args.config_extra:
            merge(config, tomllib.loads(Path(extra).read_text()))
        for assignment in args.set:
            merge(config, parse_set(assignment))
        # The old name works for builds from before the rename too.
        (self.directory / "pumpkin.toml").write_text(to_toml(config))
        env = dict(os.environ, **dict(item.split("=", 1) for item in args.env))
        started = time.monotonic()
        self.server = Server(args.server, self.directory, env, RESULTS / f"{name}.server.log")
        if not self.server.wait_line(r"Server is now running", 120):
            raise RuntimeError(f"server did not start, see {name}.server.log")
        self.start_seconds = round(time.monotonic() - started, 1)
        for command in PREPARE:
            self.server.send(command)
        self.server.drain()

    def join(self, args, view_distance, behaviour="stand", duration=1):
        self.bots = Process(
            [
                str(args.bots_binary),
                f"--address=127.0.0.1:{args.port}",
                f"--bots={self.bot_count}",
                f"--duration={duration}",
                f"--behaviour={behaviour}",
                f"--radius={args.radius}",
                f"--view-distance={view_distance}",
                "--wait-for-start",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.bots.read(self.bots.process.stderr)
        self.bot_output = []
        self.bot_reader = threading.Thread(
            target=lambda: self.bot_output.append(self.bots.process.stdout.read()), daemon=True
        )
        self.bot_reader.start()
        if not self.bots.wait_line(rf"joined={self.bot_count} lost=0", 120):
            raise RuntimeError(f"bots did not join: {self.bots.lines[-1:]}")

    def place(self, positions, first=0):
        self.chunks_before = self.status()["chunks"]
        self.placed = len(positions)
        for i, (x, z) in enumerate(positions, first):
            self.server.send(f"op Bot{i}")
            self.server.send(f"tp Bot{i} {x} {HEIGHT} {z}")
        self.server.drain()

    def settle(self, idle_seconds, timeout, view_distance, stall_seconds=45):
        """Waits until the bots have their whole view and no chunk came for `idle_seconds`."""
        wanted = self.chunks_before + 0.98 * self.placed * view_chunks(view_distance)
        started = reported = time.monotonic()
        while time.monotonic() - started < timeout:
            status = self.status()
            if status["idle_ms"] >= idle_seconds * 1000 and status["chunks"] >= wanted:
                return True
            if status["idle_ms"] >= stall_seconds * 1000:
                log(f"warning: no chunk for {stall_seconds} s: {status}, expected {wanted:.0f} chunks")
                return False
            if time.monotonic() - reported > 15:
                reported = time.monotonic()
                log(f"{reported - started:.0f}s: {status}, waiting for {wanted:.0f} chunks")
            if status["lost"]:
                raise RuntimeError(f"bots lost their connection: {status}")
            self.check_alive()
            time.sleep(0.5)
        log(f"warning: chunks did not settle in {timeout} s: {self.status()}")
        return False

    def check_alive(self):
        for name, process in (("server", self.server.process), ("bot process", self.bots.process)):
            if process.poll() is not None:
                raise RuntimeError(f"the {name} exited with {process.returncode}")

    def missing_chunks(self, view_distance):
        wanted = self.chunks_before + self.placed * view_chunks(view_distance)
        return max(0, wanted - self.status()["chunks"])

    def status(self):
        for _, line in reversed(self.bots.lines):
            if line.startswith("status "):
                return {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", line)}
        return {"idle_ms": 0, "chunks": 0, "lost": 0, "joined": 0}

    def close(self):
        if self.bots and self.bots.process.poll() is None:
            self.bots.process.kill()
            self.bots.process.wait()
        stopped = self.server.stop() if self.server else None
        return stopped


def tick_query(server):
    """Average, P50, P95 and P99 of the last 100 ticks in ms, from `tick query`."""
    since = len(server.lines)
    server.send("tick query")
    if not server.wait_line(r"P50|[Pp]ercentile", 10, since):
        return None
    lines = [line for _, line in server.lines[since:]]
    result = {}
    for line in lines:
        if match := re.search(r"[Aa]verage time per tick: ([\d.]+)", line):
            result["avg"] = float(match.group(1))
        if match := re.search(r"P50: ([\d.]+)\D+P95: ([\d.]+)\D+P99: ([\d.]+)", line):
            result.update(zip(("p50", "p95", "p99"), map(float, match.groups())))
    return result or {"raw": lines}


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


def problems(server):
    pattern = re.compile(
        r"panic|ERROR|WARN|kick|Can't keep up|lost connection|crash|region tick (failed|has been running)",
        re.I,
    )
    ignored = re.compile(r"heavy development|not a TTY")
    found = {}
    for _, line in server.lines:
        if pattern.search(line) and not ignored.search(line):
            key = re.sub(r"\d+", "N", line[9:])
            entry = found.setdefault(key, {"count": 0, "first": line})
            entry["count"] += 1
    return sorted(found.values(), key=lambda entry: -entry["count"])[:25]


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
        session = Session(args, spec["bots"], args.view_distance, TEMPLATE, name)
        server = session.server
        result["start_seconds"] = session.start_seconds
        session.join(args, args.view_distance, args.behaviour, args.duration)
        session.place(positions)
        result["chunks_settled"] = session.settle(4, 90, args.view_distance)
        result["chunks_missing"] = session.missing_chunks(args.view_distance)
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
                ticks.append(tick_query(server))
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
        session = Session(args, len(positions), distance, source, "template")
        try:
            session.join(args, distance)
            session.place(positions)
            started = time.monotonic()
            settled = session.settle(10, 600, distance)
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
