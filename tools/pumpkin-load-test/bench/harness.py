"""Processes, their use of the machine, and a running server with its bots."""
import contextlib
import ctypes
import os
import re
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

TARGET = Path(__file__).resolve().parents[3] / "target"
BENCH = Path(os.environ.get("BENCH_DIR") or TARGET / "bench").resolve()
RESULTS = BENCH / "results"
CLK_TCK = os.sysconf("SC_CLK_TCK")
CORES = sorted(os.sched_getaffinity(0))

HEIGHT = 120  # of the bots, above the ground everywhere

ANSI = re.compile(r"\x1b\[[0-9;]*m")


def log(message):
    print(f"[{time.strftime('%H:%M:%S')}] {message}", file=sys.stderr, flush=True)


def view_chunks(distance):
    """How many chunks the server sends for a view distance (`Cylindrical::is_within_distance`)."""
    span = range(-distance - 2, distance + 3)
    return sum(
        max(0, abs(x) - 2) ** 2 + max(0, abs(z) - 2) ** 2 < distance**2 for x in span for z in span
    )


# --- processes ------------------------------------------------------------------------------


LIBC = ctypes.CDLL(None)


def start_child(cores):
    PR_SET_PDEATHSIG = 1
    LIBC.prctl(PR_SET_PDEATHSIG, signal.SIGTERM)
    os.sched_setaffinity(0, cores)
    # One file for every player on both sides.
    _, most = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (most, most))


class Process:
    """A child whose output is kept with arrival times."""

    def __init__(self, command, cores=CORES, **options):
        self.lines = []
        self.changed = threading.Condition()
        self.process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            text=True,
            errors="replace",
            bufsize=1,
            preexec_fn=lambda: start_child(cores),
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
    def __init__(self, command, directory, env, log_path, cores=CORES):
        super().__init__(
            command,
            cores,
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

    def ask(self, command, timeout=30):
        """The lines the server prints because of a command, and what else it has to say."""
        since = len(self.lines)
        self.send(command)
        self.drain(timeout)
        time.sleep(0.5)
        return [line for _, line in self.lines[since:]]

    def tick_query(self):
        """Average, P50, P95 and P99 of the last 100 ticks in ms, from `tick query`."""
        since = len(self.lines)
        self.send("tick query")
        if not self.wait_line(r"P50|[Pp]ercentile", 10, since):
            return None
        lines = [line for _, line in self.lines[since:]]
        result = {}
        for line in lines:
            if match := re.search(r"[Aa]verage time per tick: ([\d.]+)", line):
                result["avg"] = float(match.group(1))
            if match := re.search(r"P50: ([\d.]+)\D+P95: ([\d.]+)\D+P99: ([\d.]+)", line):
                result.update(zip(("p50", "p95", "p99"), map(float, match.groups())))
        return result or {"raw": lines}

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


def threads_of(pid):
    """Name, CPU seconds and seconds spent waiting for a free core, for every thread."""
    result = {}
    for task in Path(f"/proc/{pid}/task").iterdir():
        with contextlib.suppress(OSError, ValueError):
            name, fields = stat_fields(task / "stat")
            waiting = int((task / "schedstat").read_text().split()[1]) / 1e9
            result[task.name] = (name, (int(fields[11]) + int(fields[12])) / CLK_TCK, waiting)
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


def free_memory_mb():
    return int(re.search(r"MemAvailable:\s+(\d+)", Path("/proc/meminfo").read_text()).group(1)) // 1024


class CpuSample:
    def __init__(self, server, bots):
        self.at = time.monotonic()
        self.server = cpu_seconds(server)
        self.threads = threads_of(server)
        self.bot_threads = threads_of(bots)
        self.bots = cpu_seconds(bots)
        self.busy, self.steal = machine_busy_seconds()

    def cores_until(self, end, kind=lambda name: name):
        """Cores in use on average. `kind` puts the threads of the server into groups."""
        seconds = end.at - self.at
        server, bots = end.server - self.server, end.bots - self.bots

        def used(before, after):
            for task, (name, cpu, waiting) in after.items():
                _, cpu_before, waiting_before = before.get(task, (name, 0, 0))
                yield name, (cpu - cpu_before) / seconds, (waiting - waiting_before) / seconds

        threads, kinds, waiting = {}, {}, 0
        for name, cpu, wait in used(self.threads, end.threads):
            stripped = re.sub(r"[-#\d]+$", "", name)
            threads[stripped] = threads.get(stripped, 0) + cpu
            kinds.setdefault(kind(name), []).append(round(cpu, 3))
            waiting += wait
        return {
            "seconds": round(seconds, 2),
            "server": round(server / seconds, 2),
            "server_threads": {
                name: round(value, 2)
                for name, value in sorted(threads.items(), key=lambda item: -item[1])
                if value >= 0.005
            },
            "server_kinds": {name: sorted(values, reverse=True) for name, values in kinds.items()},
            "server_waiting": round(waiting, 2),
            "bots": round(bots / seconds, 2),
            "bots_waiting": round(sum(wait for _, _, wait in used(self.bot_threads, end.bot_threads)), 2),
            "other": round((end.busy - self.busy - server - bots) / seconds, 2),
            "steal": round((end.steal - self.steal) / seconds, 2),
        }


# --- a server with its bots -----------------------------------------------------------------


PREPARE = [
    "gamerule minecraft:advance_time false",
    "gamerule minecraft:advance_weather false",
    "gamerule minecraft:send_command_feedback true",
    "gamerule minecraft:max_entity_cramming 0",
    # Phynix doesn't have it. Paper updates every player for every step of every other one.
    "gamerule minecraft:locator_bar false",
    "gamerule minecraft:spawn_patrols false",
    "gamerule minecraft:spawn_wandering_traders false",
    "gamerule minecraft:max_block_modifications 1000000",
    "time set noon",
    "weather clear",
]


class Session:
    """A running server with its bots."""

    def __init__(self, args, software, bots, view_distance, make_world, name):
        """`make_world` puts a world into a directory. Without it the server makes a new one."""
        self.args = args
        self.software = software
        self.view_distance = view_distance
        self.directory = Path(tempfile.mkdtemp(prefix=f"pumpkin-{name}-", dir=args.temp))
        self.server = self.bots = self.stopped = None
        self.bot_count = bots
        if make_world:
            make_world(self.directory / "world")
        software.prepare(self.directory, view_distance, args.simulation_distance, bots)
        env = dict(os.environ, **dict(item.split("=", 1) for item in args.env))
        self.bot_cores = CORES[-args.bot_cores :] if args.bot_cores else CORES
        self.server_cores = CORES[: -args.bot_cores] if args.bot_cores else CORES
        started = time.monotonic()
        self.server = Server(
            software.command(), self.directory, env, RESULTS / f"{name}.server.log", self.server_cores
        )
        if not self.server.wait_line(software.started, 180):
            self.close()
            if not args.keep:
                shutil.rmtree(self.directory)
            raise RuntimeError(f"server did not start, see {name}.server.log")
        self.start_seconds = round(time.monotonic() - started, 1)
        for command in PREPARE:
            self.server.send(command)
        self.server.drain()

    def start_bots(self, *options, behaviour="stand", duration=1, radius=32):
        self.bots = Process(
            [
                str(self.args.bots_binary),
                f"--address=127.0.0.1:{self.args.port}",
                f"--bots={self.bot_count}",
                f"--duration={duration}",
                f"--behaviour={behaviour}",
                f"--radius={radius}",
                f"--view-distance={self.view_distance}",
                f"--software={self.software.name}",
                "--wait-for-start",
                *options,
            ],
            self.bot_cores,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.bots.read(self.bots.process.stderr)
        self.bot_output = []
        self.bot_reader = threading.Thread(
            target=lambda: self.bot_output.append(self.bots.process.stdout.read()), daemon=True
        )
        self.bot_reader.start()

    def join(self, behaviour="stand", duration=1, radius=32):
        self.start_bots(behaviour=behaviour, duration=duration, radius=radius)
        if not self.bots.wait_line(rf"joined={self.bot_count} lost=0", 120):
            raise RuntimeError(f"bots did not join: {self.bots.lines[-1:]}")

    def join_at(self, places, *options, join_rate=20, **behaviour):
        """Joins the bots one after the other and puts each of them in place at once, so that no
        crowd builds up at the spawn."""
        self.start_bots(f"--join-rate={join_rate}", *options, **behaviour)
        deadline = time.monotonic() + 3 * len(places) / join_rate + 60
        joined, index = 0, 0
        while joined < len(places):
            self.check_alive()
            if time.monotonic() > deadline:
                raise RuntimeError(f"only {joined} of {len(places)} bots joined in time")
            if index == len(self.bots.lines):
                time.sleep(0.02)
                continue
            line = self.bots.lines[index][1]
            index += 1
            if match := re.fullmatch(r"joined Bot(\d+)", line):
                x, y, z = places[int(match.group(1))]
                self.server.send(f"tp Bot{match.group(1)} {x} {y} {z}")
                joined += 1
            elif line.startswith("lost "):
                raise RuntimeError(f"a bot did not get into the game: {line}")
        self.server.drain()

    def place(self, positions, first=0):
        self.chunks_before = self.status()["chunks"]
        self.placed = len(positions)
        for i, (x, z) in enumerate(positions, first):
            self.server.send(f"op Bot{i}")
            self.server.send(f"tp Bot{i} {x} {HEIGHT} {z}")
        self.server.drain()

    def settle(self, idle_seconds, timeout, stall_seconds=45):
        """Waits until the bots have their whole view and no chunk came for `idle_seconds`."""
        wanted = self.chunks_before + 0.98 * self.placed * view_chunks(self.view_distance)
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

    def wait_for_chunks(self, idle_seconds, timeout):
        """Waits until no chunk came for `idle_seconds`, however many there are."""
        deadline = time.monotonic() + timeout
        # The first status after the bots were put in place can be older than that.
        time.sleep(2)
        while time.monotonic() < deadline:
            if self.status()["idle_ms"] >= idle_seconds * 1000:
                return True
            self.check_alive()
            time.sleep(0.5)
        log(f"warning: chunks still arrive after {timeout} s: {self.status()}")
        return False

    def check_alive(self):
        for name, process in (("server", self.server.process), ("bot process", self.bots.process)):
            if process.poll() is not None:
                raise RuntimeError(f"the {name} exited with {process.returncode}")
        if (free := free_memory_mb()) < self.args.min_free_memory:
            raise RuntimeError(f"stopped: only {free} MB of memory are free")

    def missing_chunks(self):
        wanted = self.chunks_before + self.placed * view_chunks(self.view_distance)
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
        if self.server and not self.stopped:
            self.stopped = self.server.stop()
        return self.stopped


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
