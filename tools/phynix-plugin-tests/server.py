"""Starts a server with plugins: Phynix with today's bridge, Phynix with its own Java plugins, or Paper."""

import fcntl
import json
import os
import pty
import re
import shutil
import signal
import socket
import struct
import subprocess
import termios
import threading
import time
from pathlib import Path

from process import ANSI, Process, die_with_parent

SEED = "20261224"
VIEW_DISTANCE = 6
SURFACE = -60  # The feet of a player who stands on the flat world

FLAT_WORLD = {
    "type": "minecraft:overworld",
    "generator": {
        "type": "minecraft:flat",
        "settings": {
            "biome": "minecraft:plains",
            "features": False,
            "lakes": False,
            "layers": [
                {"block": "minecraft:bedrock", "height": 1},
                {"block": "minecraft:dirt", "height": 2},
                {"block": "minecraft:grass_block", "height": 1},
            ],
            "structure_overrides": [],
        },
    },
}
PACK = {"pack": {"description": "Flat world of the plugin tests", "min_format": 121, "max_format": 121}}

PHYNIX_CONFIG = """
seed = "{seed}"
default_gamemode = "Survival"
allow_nether = {nether}
allow_end = false
spawn_protection = 0

[networking.java]
max_players = 100
address = "127.0.0.1:{port}"
encryption = false
online_mode = false
view_distance = {view}
simulation_distance = {view}

[networking.bedrock]
enabled = false
online_mode = false

[commands]
use_tty = {tty}

[region_threading]
whole_worlds = {whole_worlds}

[logging]
color = false

[update_checker]
enabled = false

[telemetry]
enabled = false
"""
PAPER_CONFIG = """
allow-flight=true
difficulty=easy
enforce-secure-profile=false
gamemode=survival
level-seed={seed}
max-players=100
online-mode=false
pause-when-empty-seconds=-1
server-ip=127.0.0.1
server-port={port}
simulation-distance={view}
spawn-protection=0
view-distance={view}
white-list=false
"""

# What must never be in the log. The bridge swallows some errors, so a clean log alone proves nothing.
BAD_LINES = (
    r"Could not pass event|NoSuchMethodError|NoClassDefFoundError|NoSuchFieldError|AbstractMethodError"
    r"|not connected yet|could not be built|Error occurred while enabling|Could not load plugin"
    r"|panicked at|A region tick (has been running|failed)|has not responded for|generated an exception"
    r"|An internal error occurred|still waiting|failed main thread check"
)


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def link(source, target):
    """A copy without the space. The servers only replace these files, they don't write into them."""
    try:
        os.link(source, target)
    except OSError:
        shutil.copy2(source, target)


def link_tree(source, target):
    shutil.copytree(source, target, copy_function=link, dirs_exist_ok=True)


class Server:
    """A folder with a world. It can be started again and again."""

    def __init__(self, options, directory, jars, files=None, functions=None, tty=False, nether=True):
        self.options = options
        self.kind = options.server
        self.directory = Path(directory)
        self.port = free_port()
        self.tty = tty
        self.nether = nether
        self.process = None
        self.number = 0
        self.numbers = threading.Lock()
        self.starts = 0
        self.prefix = ""
        self.jars = list(jars)
        self._prepare(files or {}, functions or {})

    @property
    def is_paper(self):
        return self.kind == "paper"

    def _prepare(self, files, functions):
        folder, options = self.directory, self.options
        plugins = folder / "plugins"
        plugins.mkdir(parents=True)
        values = {"port": self.port, "seed": SEED, "view": VIEW_DISTANCE, "tty": str(self.tty).lower(),
                  "nether": str(self.nether).lower(), "whole_worlds": json.dumps(options.whole_world)}
        if self.is_paper:
            if not options.eula:
                raise SystemExit("Paper needs --eula: an eula.txt whose owner has agreed to Minecraft's EULA")
            shutil.copy(options.eula, folder / "eula.txt")
            link_tree(options.paper_cache, folder)
            (folder / "server.properties").write_text(PAPER_CONFIG.format(**values))
            # The profiler and the statistics of plugins need the internet.
            (folder / "bukkit.yml").write_text("settings:\n  allow-end: false\n  connection-throttle: -1\n")
            (folder / "config").mkdir()
            (folder / "config/paper-global.yml").write_text("spark:\n  enabled: false\n")
        else:
            (folder / "phynix.toml").write_text(PHYNIX_CONFIG.format(**values))
            if options.eula:
                shutil.copy(options.eula, folder / "eula.txt")
            if not self.jars:
                pass  # Then nothing needs Java.
            elif self.kind == "bridge":
                link(options.bridge, plugins / Path(options.bridge).name)
                plugins = plugins / "data/patchbukkit"
                link_tree(options.paper_cache, plugins / "cache/paper")
                plugins = plugins / "patchbukkit-plugins"
                plugins.mkdir()
            else:
                link_tree(options.paper_cache, folder / "cache/java")
        self.plugins = plugins
        # Libraries that plugins would download.
        if options.plugin_libraries and self.jars:
            shutil.copytree(options.plugin_libraries, plugins, dirs_exist_ok=True)
        for jar in self.jars:
            shutil.copy(jar, plugins / Path(jar).name)
        for name, text in files.items():
            path = plugins / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        pack = folder / "world/datapacks/plugin-tests"
        self._write_json(pack / "pack.mcmeta", PACK)
        self._write_json(pack / "data/minecraft/dimension/overworld.json", FLAT_WORLD)
        for name, lines in functions.items():
            if name == "#tick":
                tag = pack / "data/minecraft/tags/function/tick.json"
                self._write_json(tag, {"values": [f"probe:{function}" for function in lines]})
                continue
            path = pack / f"data/probe/function/{name}.mcfunction"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("\n".join(lines) + "\n")

    @staticmethod
    def _write_json(path, value):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value))

    def start(self, seconds=300):
        """Returns when the plugins are enabled. False when the server did not get that far."""
        options = self.options
        java = Path(options.java) / "bin/java"
        if self.is_paper:
            command = [str(java), "-Xms512M", "-Xmx1500M", "-jar", str(options.binary), "nogui"]
        else:
            command = [str(options.binary)]
        environment = dict(os.environ, JAVA_HOME=str(options.java), RUST_BACKTRACE="1")
        log = self.directory / "console.log"
        self.starts += 1
        self.process = Process(
            command, log, cwd=self.directory, env=environment, stderr=subprocess.STDOUT
        ) if not self.tty else TerminalProcess(command, log, cwd=self.directory, env=environment)
        ready = r"Done \(" if self.is_paper else "Server is now running"
        if not self.process.wait_line(ready, seconds):
            return False
        # Nobody comes at night to kill the bots, and they can't read how the other server moves mobs.
        self.process.send("gamerule minecraft:spawn_mobs false")
        self._learn_prefix()
        if self.kind == "bridge" and self.jars:
            loaded = self.process.wait_line("initialization complete|Failed to initialize JVM", seconds)
            return bool(loaded) and "Failed" not in loaded.group()
        return True

    def _learn_prefix(self):
        since = self.mark()
        self.process.send("minecraft:say prefix-works")
        # A terminal also shows what was typed.
        self.process.wait_line(r"incomplete command|\] prefix-works", 30, since)
        works = not any("incomplete command" in line for line in self.said(since))
        self.prefix = "minecraft:" if works else ""

    # --- the console ---

    def vanilla(self, command):
        """The command of vanilla, even when a plugin has one of the same name."""
        return self.prefix + command

    def mark(self):
        return len(self.process.lines)

    def said(self, since):
        return self.process.lines[since:]

    def ask(self, command, pattern, seconds=10):
        """Sends a console command. The line that fits, or what the console said instead."""
        since = self.mark()
        self.process.send(command)
        if self.process.wait_line(pattern, seconds, since):
            return next(line for line in self.said(since) if re.search(pattern, line))
        return "only: " + " | ".join(self.said(since))

    def run(self, *commands):
        """Runs console commands and waits until they are done."""
        with self.numbers:
            self.number += 1
            marker = f"marker-{self.number}-"
        since = self.mark()
        for command in commands:
            self.process.send(command)
        self.process.send(self.vanilla(f"say {marker}"))
        if not self.process.wait_line(rf"\] {marker}", 60, since):
            raise RuntimeError(f"The console does not answer: {commands}")
        return self.said(since)

    def answers(self):
        """Whether the console still works, and the plugins if there are any."""
        if self.jars:
            # Twice, a terminal can lose a line.
            return any("no answer" not in str(self.probe("primary")) for _ in range(2))
        try:
            return bool(self.run())
        except RuntimeError:
            return False

    def bad_lines(self, since=0):
        bad = re.compile(BAD_LINES)
        lines = self.said(since)
        # EssentialsX trips over itself when its update check gets no answer.
        return [line for number, line in enumerate(lines)
                if bad.search(line) and "UpdateChecker" not in "".join(lines[number : number + 4])]

    # --- the probe plugin ---

    def journal(self):
        path = self.directory / "probe.jsonl"
        if not path.exists():
            return []
        lines = path.read_text().split("\n")
        return [json.loads(line) for line in lines if line.endswith("}")]

    def probe(self, words, how="now", seconds=15):
        """Lets the probe run an action. Its answer, or the text of its error."""
        name = self.probe_start(words, how)
        return self.probe_answer(name, seconds)

    def probe_start(self, words, how="now"):
        with self.numbers:
            self.number += 1
            name = f"a{self.starts}.{self.number}"
        self.process.send(f"probe {name} {how} {words}")
        return name

    def probe_answers(self, name):
        """What an action that was started with `when` or `every` has said so far."""
        return [line for line in self.journal() if line.get("id") == name]

    def probe_answer(self, name, seconds=15):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if lines := self.probe_answers(name):
                return lines[0].get("answer", lines[0].get("error"))
            time.sleep(0.1)
        return f"no answer from the probe within {seconds} s"

    def when(self, event, words):
        """Runs an action in every event of this kind until `stop_probe`."""
        name = self.probe_start(words, f"when {event}")
        self.probe_answer(name + ".set")
        return name

    # --- the end ---

    def running(self):
        return self.process is not None and self.process.running()

    def stop(self, how="stop", seconds=60):
        """Seconds until the server has ended, None when it had to be killed."""
        started = time.monotonic()
        if how == "stop":
            self.process.send("stop")
        else:
            self.process.process.send_signal(getattr(signal, how))
        try:
            self.process.process.wait(seconds)
        except subprocess.TimeoutExpired:
            self.process.kill()
            return None
        self.process.reader.join(10)
        return time.monotonic() - started

    def wait(self, seconds):
        """Waits for a server that ends by itself. Its exit code, None if it is still there."""
        try:
            code = self.process.process.wait(seconds)
        except subprocess.TimeoutExpired:
            return None
        self.process.reader.join(10)
        return code

    def kill(self):
        if self.process is not None:
            self.process.kill()

    def memory_mb(self):
        status = Path(f"/proc/{self.process.process.pid}/status").read_text()
        line = next(line for line in status.split("\n") if line.startswith("VmRSS"))
        return int(line.split()[1]) // 1024


class TerminalProcess(Process):
    """A server in a terminal, as a panel runs it."""

    def __init__(self, command, log_path, **options):
        ours, theirs = pty.openpty()
        # Wide enough that no line is broken.
        fcntl.ioctl(ours, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 1000, 0, 0))
        self.terminal = ours
        self.asks = False
        self.lines = []
        self.changed = threading.Condition()
        self.writing = threading.Lock()
        self.process = subprocess.Popen(
            command,
            stdin=theirs,
            stdout=theirs,
            stderr=theirs,
            start_new_session=True,
            preexec_fn=die_with_parent,
            **options,
        )
        os.close(theirs)
        self.reader = threading.Thread(target=self._read, args=(log_path,), daemon=True)
        self.reader.start()

    def _read(self, log_path):
        rest = ""
        prompt = re.compile(r"(^|\$ )\$ $")
        with open(log_path, "a") as log:
            while True:
                try:
                    data = os.read(self.terminal, 65536)
                except OSError:
                    break
                if not data:
                    break
                *lines, rest = (rest + data.decode(errors="replace")).split("\n")
                # Before the lines: whoever waits for one of them asks for this next.
                self.asks = bool(prompt.search(ANSI.sub("", rest)))
                for line in lines:
                    self.received(ANSI.sub("", line))
                    log.write(ANSI.sub("", line) + "\n")
                    log.flush()
                with self.changed:
                    self.changed.notify_all()
        with self.changed:
            self.changed.notify_all()

    def send(self, line):
        """Types a line and waits until the server asks for the next one."""
        with self.writing:
            since = len(self.lines)
            self.type(line)
            self.wait_until(lambda: self.asks and any(line in said for said in self.lines[since:]), 5)

    def type(self, *lines):
        os.write(self.terminal, "".join(f"{line}\r" for line in lines).encode())
