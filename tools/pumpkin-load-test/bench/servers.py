"""The servers the bench can start: Phynix, and Paper for comparison."""
import gzip
import json
import re
import shutil
import struct
import subprocess
import tomllib
from pathlib import Path

SEED = "20261222"
FLAT_LAYERS = [("minecraft:bedrock", 1), ("minecraft:dirt", 2), ("minecraft:grass_block", 1)]
FLAT_GROUND = -60  # where a player stands on these layers
FLAT_WORLD = {
    "biome": "minecraft:plains",
    "features": False,
    "lakes": False,
    "layers": [{"block": block, "height": height} for block, height in FLAT_LAYERS],
    "structure_overrides": [],
}


# --- config of Phynix -----------------------------------------------------------------------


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


# --- NBT ------------------------------------------------------------------------------------


def nbt(value):
    """Tag id and content of a value. Every number becomes a long."""
    if isinstance(value, bool):
        return 1, bytes([value])
    if isinstance(value, int):
        return 4, struct.pack(">q", value)
    if isinstance(value, str):
        text = value.encode()
        return 8, struct.pack(">H", len(text)) + text
    if isinstance(value, list):
        items = [nbt(item) for item in value]
        kind = items[0][0] if items else 0
        return 9, struct.pack(">bi", kind, len(items)) + b"".join(content for _, content in items)
    entries = b""
    for key, child in value.items():
        kind, content = nbt(child)
        entries += bytes([kind]) + nbt(key)[1] + content
    return 10, entries + b"\0"


# --- servers --------------------------------------------------------------------------------


class Software:
    """What the bench has to know about a server."""

    # name: pattern of the thread names, as far as the kernel keeps them (15 characters)
    thread_kinds = {}

    def thread_kind(self, name):
        for kind, pattern in self.thread_kinds.items():
            if re.match(pattern, name):
                return kind
        return "other"

    def tps(self, bot):
        """Ticks per second of a player, from the report of a bot that measures."""
        return bot["tps"]

    def heap_mb(self, pid):
        """Memory in use inside of the process, if that isn't the same as what it takes."""
        return None


class Phynix(Software):
    name = "phynix"
    started = r"Server is now running"
    tick_threads = "regions"
    thread_kinds = {
        "regions": r"Region-Ticker",
        "server tick": r"Server-Ticker",
        "helpers of regions": r"Simulation",
        "network": r"tokio",
        "chunks": r"Rayon|Compute|Chunk|Schedule",
    }

    def __init__(self, args):
        self.args = args
        self.description = str(args.server)

    def command(self):
        return [str(self.args.server)]

    def prepare(self, directory, view_distance, simulation_distance, players):
        config = base_config(self.args.port, view_distance, simulation_distance)
        config["networking"]["java"]["max_players"] = max(1000, players + 10)
        for extra in self.args.config_extra:
            merge(config, tomllib.loads(Path(extra).read_text()))
        for assignment in self.args.set:
            merge(config, parse_set(assignment))
        # The old name works for builds from before the rename too.
        (directory / "pumpkin.toml").write_text(to_toml(config))

    def make_flat(self, world):
        """A world that the server has just created gets another generator."""
        path = world / "data/minecraft/world_gen_settings.dat"
        generator = {"type": "minecraft:flat", "settings": FLAT_WORLD}
        dimensions = {"minecraft:overworld": {"type": "minecraft:overworld", "generator": generator}}
        settings = {"seed": int(SEED), "generate_structures": False, "dimensions": dimensions}
        path.write_bytes(gzip.compress(b"\x0a\0\0" + nbt(settings)[1]))
        for name in ("region", "entities", "poi"):
            shutil.rmtree(world / "dimensions/minecraft/overworld" / name, ignore_errors=True)

    def regions(self, server):
        """Load of the last 15 seconds of every region with players, and what all threads did."""
        lines = server.ask("tps 100000")
        found, current = [], None
        for line in lines:
            if match := re.search(r"Region \d+ in .* at (-?\d+), (-?\d+)", line):
                current = {"at": [int(match.group(1)), int(match.group(2))]}
            if not current:
                continue
            if match := re.search(r"([\d.]+) TPS\s+([\d.]+)ms\s+([\d.]+)%", line):
                tps, mspt, load = map(float, match.groups())
                current.update(tps=tps, mspt=mspt, utilisation=load)
            if match := re.search(r"(\d+) chunks, (\d+) players, (\d+) entities", line):
                current.update(zip(("chunks", "players", "entities"), map(int, match.groups())))
                found.append(current)
                current = None
        busy = next(
            (re.search(r"Utilisation: ([\d.]+)% of (\d+)%", line) for line in lines if "Utilisation" in line),
            None,
        )
        return {
            "regions": [region for region in found if region["players"]],
            "ticking_chunks": sum(region["chunks"] for region in found) or None,
            "threads": int(busy.group(2)) // 100 if busy else None,
            "busy_threads": float(busy.group(1)) / 100 if busy else None,
        }


class Paper(Software):
    """A Paper server that has been started once in `args.paper`. Only what doesn't change is used
    from there, the runs have directories of their own."""

    name = "paper"
    started = r"Done \([\d.]+s\)!"
    tick_threads = "main thread"
    thread_kinds = {
        "main thread": r"Server thread",
        "network": r"Netty",
        "chunks": r"Paper Common|Paper I/O|Paper Density",
        "garbage collector": r"GC |G1 |VM Thread|Z[A-Z]",
        "compiler": r"C[12] Compiler",
    }

    def __init__(self, args):
        self.args = args
        self.home = args.paper.resolve()
        self.description = str(self.home)
        if not (self.home / "versions").is_dir() or not (self.home / "paper.jar").exists():
            raise SystemExit(f"{self.home} needs a paper.jar that has been started there once")
        self.check_eula()

    def check_eula(self):
        # Only the user can accept it, so the bench neither writes the file nor has an option.
        path = self.home / "eula.txt"
        for line in path.read_text().splitlines() if path.exists() else []:
            key, _, value = line.partition("=")
            if key.strip() == "eula" and value.strip().lower() == "true":
                return
        raise SystemExit(
            f"Paper only runs if you accept Minecraft's EULA (https://aka.ms/MinecraftEULA) in {path}"
        )

    def command(self):
        return [
            self.args.java,
            *self.args.java_args.split(),
            "-Dterminal.jline=false",
            "-Dterminal.ansi=false",
            "-jar",
            "paper.jar",
            "--nogui",
        ]

    def prepare(self, directory, view_distance, simulation_distance, players):
        for name in ("paper.jar", "cache", "libraries", "versions"):
            if (self.home / name).exists():
                (directory / name).symlink_to(self.home / name)
        shutil.copy(self.home / "eula.txt", directory)
        properties = {
            "server-ip": "127.0.0.1",
            "server-port": self.args.port,
            "online-mode": False,
            "enforce-secure-profile": False,
            "white-list": False,
            "max-players": max(1000, players + 10),
            "view-distance": view_distance,
            "simulation-distance": simulation_distance,
            "level-seed": SEED,
            "level-type": "minecraft:flat",
            "generator-settings": json.dumps(FLAT_WORLD),
            "generate-structures": False,
            "gamemode": "creative",
            "force-gamemode": True,
            "difficulty": "normal",
            "allow-flight": True,
            "spawn-protection": 0,
            "pause-when-empty-seconds": -1,
        }
        text = lambda value: str(value).lower() if isinstance(value, bool) else value
        (directory / "server.properties").write_text(
            "".join(f"{key}={text(value)}\n" for key, value in properties.items())
        )
        config = {
            # Without it the bots, which all have the same address, count as an attack.
            "misc": {"connection-throttle": 0, "enable-nether": False, "enable-end": False},
            "spark": {"enabled": False},
            "update-checker": {"enabled": False},
        }
        original = self.home / "config/paper-global.yml"
        if original.exists() and (version := re.search(r"^_version: (\d+)", original.read_text(), re.M)):
            config["_version"] = int(version.group(1))
        (directory / "config").mkdir()
        # JSON is valid YAML.
        (directory / "config/paper-global.yml").write_text(json.dumps(config))
        metrics = directory / "plugins/bStats/config.yml"
        metrics.parent.mkdir(parents=True)
        metrics.write_text("enabled: false\n")

    def make_flat(self, world):
        """The settings in server.properties did it already."""

    def tps(self, bot):
        # Everything has the same tick, and the bots miss some when Paper catches up.
        return bot["clock_tps"] or bot["tps"]

    def regions(self, server):
        """The whole server as one region."""
        ticks = server.tick_query() or {}
        chunks = dict(re.findall(r"(Total|Entity Ticking): (\d+)", "".join(server.ask("paper chunkinfo"))))
        return {
            "regions": [],
            "ticking_chunks": int(chunks.get("Entity Ticking", 0)) or None,
            "loaded_chunks": int(chunks.get("Total", 0)) or None,
            "threads": 1,
            "busy_threads": min(1.0, ticks["avg"] / 50) if "avg" in ticks else None,
        }

    def heap_mb(self, pid):
        jcmd = Path(shutil.which(self.args.java) or self.args.java).resolve().parent / "jcmd"
        if not jcmd.exists():
            return None
        info = subprocess.run([jcmd, str(pid), "GC.heap_info"], capture_output=True, text=True).stdout
        used = re.findall(r"heap\s.*?used (\d+)K", info)
        return int(used[0]) // 1024 if used else None
