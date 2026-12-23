"""Things during which a listener writes into a foreign region. Afterwards every region still has to tick."""

import re
import threading
import time

from bots import DROP_CLICK, SHIFT_CLICK, add_marks, count_marks
from testing import test

GOLD = "minecraft:gold_block"
IDLE = "the listener does nothing"
WRITTEN = "the listener has written into the other region"


class Foreign:
    """A listener on an event that writes into a region far away, where a second bot watches."""

    def __init__(self, t, event, near_label="Near", op=False):
        self.t = t
        self.near = t.bot(near_label, op=op)
        self.far = t.bot("Far", at=t.far())
        action = "primary" if t.broken_by(IDLE) else "set-block world {} {} {} {}".format(*t.far(3, 3), GOLD)
        self.run = t.server.when(event, action)
        self.more = []

    def also(self, event, action):
        run = self.t.server.when(event, action)
        self.more.append(run)
        return run

    def finish(self, seconds=20):
        """The checks that all these tests have in common."""
        t = self.t
        t.server.probe_answer(self.run, seconds)
        t.equal(WRITTEN, GOLD, self.far.wait_block(*t.far(3, 3), GOLD))
        for run in (self.run, *self.more):
            summary = t.server.probe(f"stop {run}")
            errors = isinstance(summary, dict) and summary["errors"]
            t.equal("no listener threw", 0, errors if isinstance(summary, dict) else summary)
        t.equal("both regions tick afterwards", t.ticking(self.near, self.far), t.ticks(self.near, self.far))


def dig(t, bot):
    bot.do("dig", at=t.at(1, 0, -1), ticks=30)


@test(alone=True, broken={IDLE: WRITTEN, "the listener hangs": "both regions tick afterwards"})
def freeze_break(t):
    """The plainest case, a broken block. Its second broken case shows that a real freeze is noticed."""
    foreign = Foreign(t, "BlockBreakEvent")
    if t.broken_by("the listener hangs"):
        foreign.also("BlockBreakEvent", "hang")
        foreign.near.bots.request(foreign.near.name, "dig", at=t.at(1, 0, -1), ticks=30)
        t.server.probe_answer("hanging", 20)
        both = foreign.near, foreign.far
        alive = [bot.name for bot in both if bot.alive()]
        t.equal("both regions tick afterwards", [bot.name for bot in both], alive)
        t.server.kill()
        return
    dig(t, foreign.near)
    foreign.finish()


@test(broken={IDLE: WRITTEN})
def freeze_drop_and_close(t):
    """A listener closes the window out of which a player is throwing an item."""
    foreign = Foreign(t, "PlayerDropItemEvent")
    foreign.also("PlayerDropItemEvent", "close self")
    bot, chest = foreign.near, t.at(2, 0)
    t.chest(chest, mark=6, count=64)
    t.need(t.equal("the chest opens", True, bot.open(*chest) is not None))
    since = bot.mark()
    bot.click(0, button=1, mode=DROP_CLICK)
    t.equal("the window closes", True, bot.wait("window_closed", since=since) is not None)
    foreign.finish()
    # The thrown stack comes back into the inventory, or it lies there.
    window = bot.open(*chest)
    left = add_marks({6: 0}, count_marks(window["slots"][:27])) if window else {}
    bot.close()
    deadline = time.monotonic() + 10
    while add_marks(left, bot.marks()).get(6) != 64 and time.monotonic() < deadline:
        time.sleep(0.5)
    x, y, z = t.at()
    lying = ground(t, x, y, z, 12)
    t.equal("no item is lost or doubled", {6: 64}, add_marks(left, bot.marks(), lying))


def ground(t, x, y, z, radius):
    """The marked items that lie around a place."""
    marks = {}
    said = t.console(
        f"execute positioned {x} {y} {z} as @e[type=minecraft:item,distance=..{radius}] run data get entity @s Item"
    )
    for line in said:
        amount, mark = re.search(r"count: (\d+)", line), re.search(r'"?probe:mark"?: (\d+)', line)
        if mark:
            marks = add_marks(marks, {int(mark[1]): int(amount[1]) if amount else 1})
    return marks


@test(broken={IDLE: WRITTEN, "no button is pressed": "the sword is enchanted"})
def freeze_enchant(t):
    """Enchanting at a table."""
    foreign = Foreign(t, "EnchantItemEvent")
    bot, table = foreign.near, t.at(2, 0)
    x, y, z = table
    t.console(
        f"setblock {x} {y} {z} minecraft:enchanting_table",
        f"give {bot.name} minecraft:diamond_sword",
        f"give {bot.name} minecraft:lapis_lazuli 16",
        f"experience add {bot.name} 30 levels",
    )
    bot.sync()
    t.need(t.equal("the table opens", True, bot.open(*table) is not None))
    for item in ("diamond_sword", "lapis_lazuli"):
        slots = bot.window()["slots"]
        slot = next((n for n, i in enumerate(slots) if i and i["id"] == f"minecraft:{item}"), None)
        t.need(t.check(f"the bot has a {item}", item, slots, slot is not None))
        bot.click(slot, mode=SHIFT_CLICK)
    time.sleep(0.5)
    if not t.broken_by("no button is pressed"):
        bot.do("button", button=0)
    bot.sync()
    time.sleep(0.5)
    sword = bot.window()["slots"][0]
    t.check("the sword is enchanted", "enchantments", sword, sword and "enchantments" in str(sword.get("components")))
    bot.close()
    foreign.finish()


@test(plugins=["LuckPerms"], broken={IDLE: WRITTEN, "nobody gets op": "the player is op"})
def freeze_op(t):
    """/op and /deop by a player, with the permissions of LuckPerms."""
    foreign = Foreign(t, "PlayerCommandPreprocessEvent", op=True)
    other = foreign.far.name

    def is_op():
        return (t.server.probe(f"player {other}") or {}).get("op")

    if t.broken_by("nobody gets op"):
        foreign.near.command("list")
    else:
        foreign.near.command(f"op {other}")
    t.equal("the player is op", True, is_op())
    foreign.near.command(f"deop {other}")
    t.equal("the player is no op any more", False, is_op())
    foreign.finish()


@test(
    alone=True,
    functions={
        "scheduled": ["scoreboard players add scheduled probe 1", "setblock 3000 -60 3000 minecraft:iron_block"],
        "each_tick": [
            "scoreboard players add ticks probe 1",
            "execute if score go probe matches 1 run setblock 3002 -60 3000 minecraft:iron_block",
        ],
        "#tick": ["each_tick"],
    },
    broken={IDLE: WRITTEN, "nothing is scheduled": "the scheduled function wrote its block"},
)
def freeze_functions(t):
    """A listener uses /schedule, and starts what a #minecraft:tick function does in another region."""
    foreign = Foreign(t, "BlockBreakEvent")
    third = t.bot("Third", at=(3000, t.y, 3003))
    t.console("scoreboard objectives add probe dummy", "scoreboard players set go probe 0")
    if not t.broken_by("nothing is scheduled"):
        foreign.also("BlockBreakEvent", "console schedule function probe:scheduled 1t")
        foreign.also("BlockBreakEvent", "console scoreboard players set go probe 1")
    dig(t, foreign.near)
    iron = "minecraft:iron_block"
    t.equal("the scheduled function wrote its block", iron, third.wait_block(3000, t.y, 3000, iron))
    t.equal("the tick function wrote its block", iron, third.wait_block(3002, t.y, 3000, iron))
    first = t.query("scoreboard players get ticks probe", r"has \d+")
    time.sleep(1)
    second = t.query("scoreboard players get ticks probe", r"has \d+")
    t.check("the tick function still runs", "a growing number", [first, second], "has" in first and first != second)
    foreign.finish()


@test(broken={IDLE: WRITTEN})
def freeze_save(t):
    """World.save() in an event."""
    foreign = Foreign(t, "BlockBreakEvent")
    saving = foreign.also("BlockBreakEvent", "save-world world")
    dig(t, foreign.near)
    t.equal("save returns", "saved", t.server.probe_answer(saving, 30))
    foreign.finish()


@test(alone=True, broken={IDLE: WRITTEN})
def freeze_unload_world(t):
    """unloadWorld in a command, and in an event of the world that goes."""
    foreign = Foreign(t, "EntitySpawnEvent")
    for name in ("gone1", "gone2"):
        t.need(t.equal(f"{name} is there", {"name": name, "listed": True}, t.server.probe(f"create-world {name}", seconds=60)))
    t.equal("the command unloads it", True, t.server.probe("unload-world gone1", seconds=30))
    unloading = foreign.also("EntitySpawnEvent", "unload-world gone2")
    t.server.probe("spawn gone2 0 100 0 armor_stand", seconds=30)
    t.same_as_paper("unloadWorld in the event returns", t.server.probe_answer(unloading, 30))
    t.server.probe(f"stop {unloading}")
    foreign.more.remove(unloading)
    left = [name for name in t.server.probe("worlds") if name.startswith("gone")]
    t.same_as_paper("worlds that are left", left)
    foreign.finish()


@test(broken={"nobody writes": "the plugin writes into both regions"})
def freeze_login(t):
    """Players log in while a plugin makes all regions wait again and again."""
    near, far = t.bot("Near"), t.bot("Far", at=t.far())
    action = "primary" if t.broken_by("nobody writes") else "flip-block world {} {} {}"
    runs = [t.server.probe_start(action.format(*place), "every 1") for place in (t.at(3, 3), t.far(3, 3))]
    took = {}

    def join(label):
        started = time.monotonic()
        try:
            t.bot(label, join_seconds=30)
            took[label] = round(time.monotonic() - started, 1)
        except Exception as error:  # Each of them has to be told apart.
            took[label] = str(error)

    joins = [threading.Thread(target=join, args=(f"Join{letter}",)) for letter in "ABCDE"]
    for thread in joins:
        thread.start()
    for thread in joins:
        thread.join()
    # The logins can be over before the plugin has written much.
    time.sleep(1)
    # A client gives up after 30 s.
    t.check("everybody joins within 30 s", "5 times", took,
            len(took) == 5 and all(isinstance(value, float) and value < 30 for value in took.values()))
    summaries = [t.server.probe(f"stop {run}") for run in runs]
    t.check("the plugin writes into both regions", "at least 20 writes, no error", summaries,
            all(isinstance(s, dict) and s["sum"] >= 20 and s["errors"] == 0 for s in summaries))
    t.equal("both regions tick afterwards", t.ticking(near, far), t.ticks(near, far))


@test(slow=True, broken={IDLE: WRITTEN})
def freeze_raid(t):
    """Winning a raid. It takes about three minutes."""
    foreign = Foreign(t, "RaidFinishEvent")
    bot = foreign.near
    x, y, z = t.at(4, 0)
    t.console(
        "time set night",
        f"gamemode creative {bot.name}",
        f"setblock {x} {y} {z} minecraft:red_bed[part=head,facing=north]",
        f"setblock {x} {y} {z + 1} minecraft:red_bed[part=foot,facing=north]",
        f"setblock {x + 2} {y} {z} minecraft:composter",
        f"summon minecraft:villager {x}.5 {y} {z + 2}.5 {{Invulnerable:1b,PersistenceRequired:1b}}",
    )
    time.sleep(20)
    t.console(f"gamemode survival {bot.name}", f"effect give {bot.name} minecraft:resistance 600 4",
              f"effect give {bot.name} minecraft:bad_omen 600 0")
    since = t.server.mark()
    deadline = time.monotonic() + 300
    while not t.server.probe_answers(foreign.run) and time.monotonic() < deadline:
        t.console(*(f"kill @e[type=minecraft:{kind}]" for kind in ("pillager", "vindicator", "ravager", "witch", "evoker")))
        time.sleep(3)
    t.check("the raid ends", "RaidFinishEvent", t.server.said(since)[-3:], bool(t.server.probe_answers(foreign.run)))
    foreign.finish()
