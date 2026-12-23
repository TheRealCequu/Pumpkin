"""Which events a plugin gets, how often and with which values, compared with the same play on Paper."""

import re
import time

from bots import SHIFT_CLICK
from testing import test

# The events of the plugins of the first release and their neighbours.
EVENTS = """
AsyncPlayerPreLoginEvent PlayerJoinEvent PlayerQuitEvent AsyncPlayerChatEvent AsyncChatEvent
PlayerCommandPreprocessEvent PlayerInteractEvent PlayerInteractEntityEvent PlayerItemHeldEvent
PlayerDropItemEvent EntityPickupItemEvent PlayerToggleSneakEvent PlayerTeleportEvent PlayerRespawnEvent
PlayerGameModeChangeEvent PlayerDeathEvent EntityDamageEvent EntityDamageByEntityEvent EntityDeathEvent
EntitySpawnEvent ItemSpawnEvent BlockBreakEvent BlockPlaceEvent BlockPistonExtendEvent EntityExplodeEvent
BlockRedstoneEvent InventoryOpenEvent InventoryClickEvent InventoryCloseEvent InventoryDragEvent
BlockDropItemEvent BlockDamageEvent PlayerLevelChangeEvent FoodLevelChangeEvent PlayerItemConsumeEvent
SignChangeEvent WorldSaveEvent ServerCommandEvent
""".split()


@test(broken={"the block isn't broken": "BlockBreakEvent"})
def events_like_paper(t):
    """One player's day. Each event is one step: its number and its first values."""
    t.server.probe(f"record 3 {' '.join(EVENTS)}")
    start = len(t.server.journal())
    before = t.server.probe("counts")
    other = t.bot("Other", at=t.at(0, 6))
    bot = t.bot("Player", op=True)
    dirt, spot = t.at(2, 0, -1), t.at(2, 1)

    bot.do("chat", text="good morning")
    bot.command("minecraft:time query gametime")
    t.give(bot, 1, 8)
    bot.hold(1)
    bot.hold(0)
    if not t.broken_by("the block isn't broken"):
        bot.do("dig", at=dirt, ticks=30)
    bot.do("use_on", at=t.at(2, 1, -1), face=1)
    bot.wait_block(*spot, "minecraft:stone")
    t.chest(t.at(-2, 0), mark=2, count=5)
    if bot.open(*t.at(-2, 0)):
        bot.click(0, mode=SHIFT_CLICK)
    bot.close()
    bot.do("look", yaw=0, pitch=90)
    bot.do("drop")
    time.sleep(3)
    bot.do("sneak", on=True)
    bot.do("sneak", on=False)
    x, y, z = t.at(0, 2)
    t.console(f"summon minecraft:pig {x}.5 {y} {z}.5 {{NoAI:1b,Health:1f}}")
    time.sleep(1)
    pigs = [e for e in bot.entities("pig") if abs(e["position"][0] - x) < 2 and abs(e["position"][2] - z) < 2]
    if t.check("the pig is there", "one", pigs, len(pigs) == 1):
        bot.do("interact", entity=pigs[0]["id"])
        bot.do("attack", entity=pigs[0]["id"])
    bot.sync()
    t.console(f"experience add {bot.name} 3 levels")
    t.console(f"gamemode creative {bot.name}", f"gamemode survival {bot.name}")
    x, y, z = t.at(-4, 4)
    t.console(f"setblock {x} {y} {z} minecraft:piston[facing=east]", f"setblock {x} {y} {z - 1} minecraft:redstone_block")
    t.console(f"summon minecraft:tnt {x - 6}.5 {y} {z - 6}.5 {{fuse:1}}")
    time.sleep(1)
    t.console(f"kill {bot.name}")
    bot.do("respawn")
    time.sleep(1)
    bot.leave()
    time.sleep(1)
    after = t.server.probe("counts")
    lines = [line for line in t.server.journal()[start:] if "event" in line]
    for event in EVENTS:
        number = after.get(event, 0) - before.get(event, 0)
        first = next((line for line in lines if line["event"] == event), None)
        t.same_as_paper(event, {"number": number, "first": normal(t, first)} if number else {"number": 0})


def normal(t, line):
    """Without what differs from run to run: the test's place and the names of its bots."""
    if line is None:
        return None
    values = {}
    for getter, value in line["values"].items():
        text = str(value)
        for label in ("Player", "Other"):
            text = text.replace(t.name_of(label), label)
        text = re.sub(r"\b(world) (-?\d+) (-?\d+) (-?\d+)",
                      lambda m: f"{m[1]} x{int(m[2]) - t.x:+} y{int(m[3])} z{int(m[4]) - t.z:+}", text)
        if not re.search("Address|UniqueId|Time|Hostname|Profile|Connection|Duration", getter):
            values[getter] = text
    return {"async": line["async"], "cancelled": line["cancelled"], **values}
