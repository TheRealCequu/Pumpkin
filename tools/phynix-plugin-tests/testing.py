"""What a test looks like: `@test(...) def name(t)`, and what `t` can do."""

import re
import time
import zipfile

from bots import Bot, BotError, Bots
from server import SURFACE

TESTS = []


class Broken:
    """A deliberately broken run of a test, and the step that has to notice it."""

    def __init__(self, step, without=()):
        self.step = step
        self.without = without


def test(
    plugins=(), broken=None, files=None, functions=None, alone=False, tty=False, nether=True, only=None,
    slow=False
):
    """
    plugins    names of jars that the server gets besides the probe, None for a server without any plugin
    broken     name -> step that has to fail, or Broken(...). The test asks `t.broken_by(name)`
    files      path in the plugin folder -> text, or a function of the jars that returns it
    functions  data pack functions of the namespace `probe`, `#tick` is the list of those that run each tick
    alone      the test stops the server or may freeze it, so nobody shares it
    nether     whether the server has the nether
    only       the servers it makes sense on, "phynix" or "paper"
    slow       only runs when it is asked for by name
    """

    def register(function):
        function.settings = {
            "plugins": None if plugins is None else tuple(plugins),
            "broken": {
                name: step if isinstance(step, Broken) else Broken(step) for name, step in (broken or {}).items()
            },
            "files": files or {},
            "functions": functions or {},
            "alone": alone,
            "tty": tty,
            "nether": nether,
            "only": only,
            "slow": slow,
        }
        TESTS.append(function)
        return function

    return register


def from_jar(plugin, path, changes):
    """A file out of a plugin's jar with some lines changed: pattern -> replacement."""

    def read(jars):
        with zipfile.ZipFile(jars[plugin]) as jar:
            text = jar.read(path).decode()
        for pattern, replacement in changes.items():
            text, count = re.subn(pattern, lambda _: replacement, text, flags=re.MULTILINE)
            if count != 1:
                raise ValueError(f"{pattern} is {count} times in {path} of {plugin}")
        return text

    return read


class Stopped(Exception):
    """A step failed without which the rest makes no sense."""


class Test:
    def __init__(self, server, options, name, number, broken=None, baseline=None):
        self.server = server
        self.options = options
        self.name = name
        self.number = number
        self.broken = broken
        self.baseline = baseline or {}
        self.rows = []
        self.facts = {}
        self.programs = []
        self.players = []
        # Every run has its own place, 8 chunks around it belong to nobody else.
        self.x = 1000 + number % 16 * 320
        self.z = 1000 + number // 16 * 320
        self.y = SURFACE

    def broken_by(self, name):
        return self.broken == name

    # --- results ---

    def check(self, step, expected, got, good):
        self.rows.append({"step": step, "expected": str(expected), "got": str(got), "ok": bool(good)})
        return bool(good)

    def equal(self, step, expected, got):
        return self.check(step, expected, got, expected == got)

    def like(self, step, pattern, got):
        return self.check(step, f"/{pattern}/", got, re.search(pattern, str(got)))

    def near(self, step, expected, got, distance=0.5):
        good = got is not None and all(abs(a - b) <= distance for a, b in zip(expected, got))
        return self.check(step, [round(v, 2) for v in expected], got and [round(v, 2) for v in got], good)

    def at_most(self, step, limit, got, unit=""):
        good = got is not None and got <= limit
        return self.check(step, f"at most {limit}{unit}", got, good)

    def at_least(self, step, limit, got, unit=""):
        return self.check(step, f"at least {limit}{unit}", got, got is not None and got >= limit)

    def need(self, good):
        """`t.need(t.equal(...))`: the test ends here when the step failed."""
        if not good:
            raise Stopped

    def same_as_paper(self, step, got):
        """Writes the value down, and compares it with the one in the results given by --baseline."""
        self.facts[step] = got
        if step in self.baseline:
            return self.equal(step, self.baseline[step], got)
        return True

    # --- the world ---

    def at(self, dx=0, dz=0, dy=0):
        return (self.x + dx, self.y + dy, self.z + dz)

    def far(self, dx=0, dz=0, dy=0):
        """The same place in another region."""
        return (self.x + dx, self.y + dy, self.z + dz + 6000)

    def console(self, *commands):
        """Vanilla commands from the console, whatever plugins have the same names."""
        return self.server.run(*(self.server.vanilla(command) for command in commands))

    def query(self, command, pattern, seconds=10):
        return self.server.ask(self.server.vanilla(command), pattern, seconds)

    def server_block(self, position, block):
        """Whether the server has this block there, whatever the clients see."""
        x, y, z = position
        return "passed" in self.query(f"execute if block {x} {y} {z} {block}", "Test (passed|failed)")

    def chest(self, position, mark=0, count=0, block="chest"):
        """Puts a container with marked stone there. The chunk has to be loaded."""
        slots = []
        for slot in range(0, (count + 63) // 64):
            slots.append(
                f"{{Slot:{slot}b,id:\"minecraft:stone\",count:{min(64, count - 64 * slot)},components:{MARK % mark}}}"
            )
        x, y, z = position
        self.console(f"setblock {x} {y} {z} minecraft:{block}{{Items:[{','.join(slots)}]}}")

    def give(self, bot, mark, count, item="stone"):
        if self.server.prefix or not self.server.jars:
            self.console(f"give {bot.name} minecraft:{item}[minecraft:custom_data={MARK_DATA % mark}] {count}")
        else:
            # Another plugin may have taken the name of the command.
            self.server.probe(f"give {bot.name} {item} {mark} {count}")
        bot.sync()

    def ticks(self, *bots):
        """The players, whose regions still tick, and the world's clock still runs."""
        alive = [bot.name for bot in bots if bot.alive()]
        times = []
        for _ in range(2):
            line = self.query("time query gametime", r"time is (\d+)")
            times.append(line if line.startswith("only") else int(re.search(r"time is (\d+)", line)[1]))
            time.sleep(0.3)
        return {"players": alive, "time": times[0] != times[1]}

    def ticking(self, *bots):
        return {"players": [bot.name for bot in bots], "time": True}

    # --- bots ---

    def program(self):
        """The bot program for this run of the server."""
        if not self.programs or not self.programs[-1].running():
            log = self.server.directory / f"bots-{self.name}-{self.number}.log"
            self.programs.append(Bots(self.options.bots, self.server.port, log))
        return self.programs[-1]

    def name_of(self, label):
        return f"{label}{self.number}"

    def bot(self, label, at=None, op=False, game_mode=None, join_seconds=60, moved_by_plugin=0):
        """A new player who stands at `at`, by default at the test's place.

        A plugin may move new players itself in the first `moved_by_plugin` seconds."""
        bot = Bot(self.program(), self.name_of(label))
        self.players.append(bot)
        bot.join(join_seconds)
        # A plugin may get to know the player a moment after the client.
        deadline = time.monotonic() + 15
        while "no player" in str(self.server.probe(f"player {bot.name}")) and time.monotonic() < deadline:
            time.sleep(0.1)
        time.sleep(moved_by_plugin)
        self.put(bot, at or self.at())
        if op:
            self.console(f"op {bot.name}")
        if game_mode:
            self.console(f"gamemode {game_mode} {bot.name}")
        return bot

    def rejoin(self, bot):
        """The same player after a restart of the server."""
        bot.bots = self.program()
        since = self.server.mark()
        bot.join()
        self.server.process.wait_line(f"{bot.name} joined the game", 20, since)

    def put(self, bot, position):
        x, y, z = position
        mark = bot.mark()
        self.console(f"tp {bot.name} {x + 0.5} {y} {z + 0.5}")
        if bot.wait("teleport", since=mark) is None:
            raise BotError(f"{bot.name} was not teleported")
        # The chunk under the feet comes after the position.
        deadline = time.monotonic() + 15
        while bot.block(x, y - 1, z) is None and time.monotonic() < deadline:
            time.sleep(0.1)
            # EssentialsX sends who is new to the spawn, a moment after the join.
            if bot.since(mark, "teleport")[-1]["position"] != [x + 0.5, y, z + 0.5]:
                mark = bot.mark()
                self.console(f"tp {bot.name} {x + 0.5} {y} {z + 0.5}")
                bot.wait("teleport", since=mark)
        if bot.block(x, y - 1, z) is None:
            raise BotError(f"{bot.name} got no chunk at {position} for 15 seconds, it is at {bot.position()}")
        bot.sync()

    def end(self):
        for program in self.programs:
            if program.running():
                unreadable = {}
                for bot in self.players:
                    if bot.bots is program:
                        try:
                            unreadable.update({text: bot.name for text in bot.state()["unreadable"]})
                        except BotError:
                            pass  # It has left.
                self.equal("the clients understand every packet", {}, unreadable)
            program.kill()


MARK_DATA = '{PublicBukkitValues:{"probe:mark":%d}}'
MARK = '{"minecraft:custom_data":' + MARK_DATA + "}"
