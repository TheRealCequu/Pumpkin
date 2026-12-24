"""What plugins may expect of threads. Paper has one main thread, on Phynix each region looks like it."""

import threading
import time

from bots import BotError
from testing import test

GOLD = "minecraft:gold_block"


def dig(t, bot, dx=1, dz=0):
    """Breaks the grass next to the bot."""
    bot.do("dig", at=t.at(dx, dz, -1), ticks=30)


@test(broken={"the async task is none": "an async task is not on the main thread"})
def thread_primary(t):
    """isPrimaryThread in a command, a task, an event and an async task."""
    bot, later = t.bot("Main"), t.bot("Later")
    t.equal("a command is on the main thread", True, t.server.probe("primary"))
    t.equal("a task is on the main thread", True, t.server.probe("primary", "later 1"))
    how = "later 1" if t.broken_by("the async task is none") else "async"
    t.equal("an async task is not on the main thread", False, t.server.probe("primary", how))
    run = t.server.when("BlockBreakEvent", "primary")
    dig(t, bot)
    t.equal("an event is on the main thread", True, t.server.probe_answer(run, 5))
    x, _, z = t.at()
    t.equal("a region task is on the main thread", True, t.server.probe("primary", f"at world {x} {z}"))
    answers = [t.server.probe("primary", f"with {player.name}") for player in (bot, later)]
    t.equal("the task of an entity is on the main thread", [True, True], answers)
    t.server.probe(f"stop {run}")


@test(broken={"the event is not fired": "the listener ran before callEvent returned"})
def thread_nested_event(t):
    """A listener fires another event, whose listeners run at once."""
    bot = t.bot("Nest")
    t.server.probe("record 5 ProbeEvent")
    run = t.server.when("BlockBreakEvent", "primary" if t.broken_by("the event is not fired") else "fire")
    start = len(t.server.journal())
    dig(t, bot)
    t.server.probe_answer(run, 5)
    order = [line.get("event") or line["id"] for line in t.server.journal()[start:]]
    order = [name for name in order if name in ("ProbeEvent", run)]
    t.equal("the listener ran before callEvent returned", ["ProbeEvent", run], order)
    t.server.probe(f"stop {run}")


@test(broken={"it runs on the main thread": "the async task gets the value of the main thread"})
def thread_sync_method(t):
    """callSyncMethod().get() in an async task and in an async event."""
    how = "now" if t.broken_by("it runs on the main thread") else "async"
    seen = {"primary": True, "block": "GRASS_BLOCK"}
    t.equal("the async task gets the value of the main thread", seen, t.server.probe("sync-method", how, 30))
    run = t.server.when("AsyncPlayerPreLoginEvent", "sync-method")
    t.bot("Sync")
    t.equal("the pre-login event gets it too", seen, t.server.probe_answer(run, 5))
    t.server.probe(f"stop {run}")


@test(broken={"the event is fired on the main thread": "a sync event from an async task throws"})
def thread_async_event(t):
    """Paper refuses a sync event of another thread, plugins rely on noticing it."""
    how = "now" if t.broken_by("the event is fired on the main thread") else "async"
    t.like("a sync event from an async task throws", "IllegalStateException.*synchron", t.server.probe("fire", how))


@test(alone=True, broken={"another name": "the world is there"})
def thread_create_world(t):
    """createWorld in a command and in an event, and a player in the new world."""
    bot = t.bot("World")
    name = f"made{t.number}"
    t.equal("the command makes a world", {"name": name, "listed": True}, t.server.probe(f"create-world {name}", seconds=60))
    run = t.server.when("BlockBreakEvent", f"create-world {name}event")
    dig(t, bot)
    t.equal("the event makes a world", {"name": f"{name}event", "listed": True}, t.server.probe_answer(run, 60))
    t.server.probe(f"stop {run}")
    wanted = f"{name}x" if t.broken_by("another name") else name
    t.equal("the world is there", True, wanted in t.server.probe("worlds"))
    since = bot.mark()
    t.equal("the player goes there", True, t.server.probe(f"teleport {bot.name} {name} 8 200 8"))
    t.equal("the player is there", True, bot.wait("respawn", since=since) is not None)
    t.equal("the player's region ticks", t.ticking(bot), t.ticks(bot))


@test(broken={"nobody writes": "the other region has the block"})
def thread_foreign_write(t):
    """Listeners in two regions write into each other's region."""
    near, far = t.bot("Near"), t.bot("Far", at=t.far())
    to_far, to_near = t.far(3, 3), t.at(3, 3)
    block = "minecraft:air" if t.broken_by("nobody writes") else GOLD
    run = t.server.when("BlockBreakEvent", "set-block world {} {} {} {}".format(*to_far, block))
    dig(t, near)
    t.equal("the listener sees its own write", block, t.server.probe_answer(run, 20))
    t.server.probe(f"stop {run}")
    t.equal("the other region has the block", GOLD, far.wait_block(*to_far, GOLD))
    run = t.server.when("BlockBreakEvent", "set-block world {} {} {} {}".format(*to_near, block))
    far.do("dig", at=t.far(1, 0, -1), ticks=30)
    t.server.probe_answer(run, 20)
    t.server.probe(f"stop {run}")
    t.equal("and the other way round", GOLD, near.wait_block(*to_near, GOLD))
    t.equal("both regions tick", t.ticking(near, far), t.ticks(near, far))


@test(only="phynix", broken={"nobody writes": "nothing else ticks after a foreign write"})
def thread_others_stand_still(t):
    """A clock in another region runs while a listener only looks, and stands still once it has written there."""
    near = t.bot("Near")
    t.bot("Far", at=t.far())
    x, y, z = t.far(3, 3)
    t.console(
        f"setblock {x} {y} {z} minecraft:observer[facing=east]",
        f"setblock {x + 1} {y} {z} minecraft:observer[facing=west]",
    )
    look = f"watch-block world {x} {y} {z} 1000"
    run = t.server.when("BlockBreakEvent", look)
    dig(t, near)
    t.at_least("the clock runs while the listener looks", 5, t.server.probe_answer(run, 5))
    t.server.probe(f"stop {run}")
    write = "" if t.broken_by("nobody writes") else " world {} {} {} {}".format(*t.far(3, 5), GOLD)
    run = t.server.when("BlockBreakEvent", look + write)
    dig(t, near, 0, 1)
    t.equal("nothing else ticks after a foreign write", 0, t.server.probe_answer(run, 5))
    t.server.probe(f"stop {run}")
    # Not with a command of the console, no region ticks while that runs.
    run = t.server.when("BlockBreakEvent", look)
    dig(t, near, 1, 1)
    t.at_least("the clock runs again", 5, t.server.probe_answer(run, 5))


@test(only="phynix", broken={"no command runs": "nothing else ticks once the command has run"})
def thread_foreign_command(t):
    """A listener that runs a command of the server as the console reaches another region, which stands still then."""
    near, far = t.bot("Near"), t.bot("Far", at=t.far())
    x, y, z = t.far(3, 3)
    t.console(
        f"setblock {x} {y} {z} minecraft:observer[facing=east]",
        f"setblock {x + 1} {y} {z} minecraft:observer[facing=west]",
    )
    gold = t.far(3, 5)
    look = f"watch-block world {x} {y} {z} 1000"
    command = "" if t.broken_by("no command runs") else " run minecraft:setblock {} {} {} {}".format(*gold, GOLD)
    run = t.server.when("BlockBreakEvent", look + command)
    dig(t, near)
    t.equal("nothing else ticks once the command has run", 0, t.server.probe_answer(run, 5))
    t.server.probe(f"stop {run}")
    t.equal("the other region has the block", GOLD, far.wait_block(*gold, GOLD))
    # Not with a command of the console, no region ticks while that runs.
    run = t.server.when("BlockBreakEvent", look)
    dig(t, near, 1, 1)
    t.at_least("the clock runs again", 5, t.server.probe_answer(run, 5))


@test(broken={"the listener blocks the main thread": "the others are ticked while the listener sleeps"})
def thread_slow_login(t):
    """A listener that blocks AsyncPlayerPreLoginEvent stops neither the ticks nor other logins."""
    seconds = 8
    bot = t.bot("Early")
    run = t.server.when("AsyncPlayerPreLoginEvent", f"sleep {seconds * 1000}")
    blocker = None
    if t.broken_by("the listener blocks the main thread"):
        blocker = t.server.probe_start(f"sleep {seconds * 1000}", "later 1")
    took, started = {}, time.monotonic()

    def join(label):
        try:
            t.bot(label, join_seconds=60)
            took[label] = time.monotonic() - started
        except (BotError, RuntimeError) as error:
            took[label] = str(error)

    joins = [threading.Thread(target=join, args=(label,)) for label in ("LateA", "LateB")]
    for thread in joins:
        thread.start()
    pauses = []
    while time.monotonic() < started + seconds - 1:
        before = time.monotonic()
        bot.alive(seconds * 2)
        pauses.append(time.monotonic() - before)
        time.sleep(0.1)
    for thread in joins:
        thread.join()
    t.at_most("the others are ticked while the listener sleeps", 2, round(max(pauses), 1), " s")
    numbers = all(isinstance(value, float) for value in took.values())
    t.check("both join, at the same time", f"{seconds} to {seconds * 1.8} s", took,
            numbers and seconds * 0.9 < min(took.values()) and max(took.values()) < seconds * 1.8)
    t.server.probe(f"stop {run}")
    if blocker:
        t.server.probe_answer(blocker, 20)


@test(broken={"the command isn't used": "a Brigadier command answers"})
def thread_commands(t):
    """Commands that plugins register, by both ways, and the answers of vanilla commands."""
    bot = t.bot("Cmd", op=True)
    word = "say" if t.broken_by("the command isn't used") else "probe-double"
    t.equal("a Brigadier command answers", "Twice is 42", bot.command(f"{word} 21", "Twice", 5))
    t.server.probe(f"register-command hello{t.number}")
    t.equal("a command registered at runtime answers", f"Hello {bot.name} from hello{t.number}[]",
            bot.command(f"hello{t.number}", "Hello", 5))
    t.equal("it completes its words", ["first", "second"], bot.do("complete", text=f"/hello{t.number} "))
    x, y, z = t.at(2, 2)
    said = t.server.probe(f"command minecraft:setblock {x} {y} {z} minecraft:stone")
    t.equal("a vanilla command answers the plugin", {"found": True, "said": [f"Changed the block at {x}, {y}, {z}"]}, said)
    t.equal("and does its work", "minecraft:stone", bot.wait_block(x, y, z, "minecraft:stone"))


@test(plugins=None, alone=True, tty=True, only="phynix", broken={"the second line isn't there": "both lines are run"})
def terminal_lines(t):
    """Two lines that arrive in a terminal at once, as when somebody pastes them."""
    since = t.server.mark()
    lines = ["say first-line", "say second-line"]
    t.server.process.type(*lines[: 1 if t.broken else 2])
    t.server.process.wait_line(r"\] second-line", 5, since)
    ran = [word for word in ("first", "second") if any(f"] {word}-line" in line for line in t.server.said(since))]
    t.equal("both lines are run", ["first", "second"], ran)


@test(plugins=None, alone=True, tty=True, only="phynix", broken={"nobody types": "commands were typed meanwhile"})
def terminal_busy(t):
    """Lines are typed into a terminal while many threads write into it."""
    places = t.at(), t.far(), t.at(3), t.far(3)
    bots = [t.bot(f"Chat{number}", at=place, op=True) for number, place in enumerate(places)]
    typed = 0
    for _ in range(20):
        requests = [bot.bots.request(bot.name, "command", text="say busy") for bot in bots for _ in range(10)]
        for _ in range(0 if t.broken_by("nobody types") else 3):
            t.server.process.send("list")
            typed += 1
        for request in requests:
            bots[0].bots.answer(request, 20)
        if not bots[0].alive():
            break
    t.at_least("commands were typed meanwhile", 3, typed)
    t.equal("the server still ticks", [bot.name for bot in bots], [bot.name for bot in bots if bot.alive()])
