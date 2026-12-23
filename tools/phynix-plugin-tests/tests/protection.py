"""What plugins need to protect an area: each thing works, does nothing when a plugin is against it, and says who did it."""

import time

from testing import test
from tests.blocks import during, put, settled, slot
from tests.events import normal

RECORDED = [
    "BlockGrowEvent", "BlockFadeEvent", "StructureGrowEvent", "PortalCreateEvent", "EntityChangeBlockEvent", "EntityInteractEvent",
]


class Place:
    """One block of the test's place, and what happens to it."""

    def __init__(self, t, dx, dz, dy=0):
        self.t, self.position = t, t.at(dx, dz, dy)

    def set(self, block):
        put(self.t, self.position, block)

    def has(self, block):
        return self.t.server_block(self.position, f"minecraft:{block}")


def check(t, what, event, prepare, act, happened, untouched):
    """Without a listener it happens. With one that cancels, everything is as before."""
    prepare()
    found = []
    during(t, event, "cancel", lambda: (act(), found.extend((happened(), untouched()))))
    t.equal(f"{what}: nothing happens when a plugin is against it", [False, True], found)
    prepare()
    act()
    t.equal(f"{what}: it happens", True, happened())


def fast_ticks(t, seconds=3):
    t.console("gamerule minecraft:random_tick_speed 1000")
    time.sleep(seconds)
    t.console("gamerule minecraft:random_tick_speed 0")
    time.sleep(0.3)


def summon(t, kind, position, more=""):
    x, y, z = position
    t.console(f"summon minecraft:{kind} {x}.5 {y} {z}.5 {{Tags:[\"guest{t.number}\"]{more}}}")
    time.sleep(1.5)


def gone(t):
    t.console(f"kill @e[tag=guest{t.number}]", "kill @e[type=item]")


@test(alone=True, broken={"no plugin is against it": "falling sand: nothing happens when a plugin is against it"})
def protection_world(t):
    """Plants, trees, ice, portals, and what mobs do to blocks."""
    bot = t.bot("Builder", op=True)
    t.server.probe(f"record 4 {' '.join(RECORDED)}")
    t.console("gamerule minecraft:random_tick_speed 0")

    cane, above = Place(t, 3, 3), Place(t, 3, 3, 1)
    Place(t, 4, 3, -1).set("water")
    def plant():
        above.set("air")
        cane.set("sugar_cane[age=15]")
    check(t, "sugar cane", "BlockGrowEvent", plant, lambda: fast_ticks(t), lambda: above.has("sugar_cane"), lambda: cane.has("sugar_cane"))
    cane.set("air")

    ice = Place(t, -3, 3, -1)  # In the ground, or its water would wash the sapling away.
    Place(t, -4, 3, -1).set("glowstone")
    check(t, "ice", "BlockFadeEvent", lambda: ice.set("ice"), lambda: fast_ticks(t), lambda: not ice.has("ice"), lambda: ice.has("ice"))
    ice.set("dirt")

    sapling, top = Place(t, 0, 3), Place(t, 0, 3, 2)
    def sow():
        Place(t, 0, 3, 1).set("air")
        sapling.set("birch_sapling[stage=1]")
    def fertilize(times):
        slot(t, bot, "bone_meal", 64)
        for _ in range(times):
            bot.do("use_on", at=sapling.position, face=1)
            bot.sync()
    check(t, "a birch", "StructureGrowEvent", sow, lambda: fertilize(20), lambda: top.has("birch_log"), lambda: sapling.has("birch_sapling"))
    x, y, z = sapling.position
    t.console(f"fill {x - 3} {y} {z - 3} {x + 3} {y + 9} {z + 3} minecraft:air")

    fire = Place(t, 0, -4)
    x, y, z = fire.position
    t.console(f"fill {x - 1} {y - 1} {z} {x + 2} {y + 3} {z} minecraft:obsidian")
    def empty():
        t.console(f"fill {x} {y} {z} {x + 1} {y + 2} {z} minecraft:air")
        slot(t, bot, "flint_and_steel")
    t.put(bot, t.at(0, -2))
    check(t, "a nether portal", "PortalCreateEvent", empty, lambda: bot.do("use_on", at=(x, y - 1, z), face=1),
          lambda: fire.has("nether_portal"), lambda: Place(t, 1, -4, 1).has("air"))
    t.console(f"fill {x - 1} {y} {z} {x + 2} {y + 3} {z} minecraft:air", f"fill {x - 1} {y - 1} {z} {x + 2} {y - 1} {z} minecraft:grass_block")
    t.put(bot, t.at())

    sand, fallen = Place(t, 4, 0, 4), Place(t, 4, 0)
    def pile():
        fallen.set("air")
        sand.set("air")
    event = "BlockGrowEvent" if t.broken_by("no plugin is against it") else "EntityChangeBlockEvent"
    check(t, "falling sand", event, pile, lambda: (sand.set("sand"), time.sleep(2)), lambda: fallen.has("sand"), lambda: sand.has("sand"))
    pile()

    field = Place(t, -4, -1, -1)
    drop = (field.position[0], field.position[1] + 12, field.position[2])
    for event in ("EntityInteractEvent", "EntityChangeBlockEvent"):
        check(t, f"trampling, {event}", event, lambda: (gone(t), field.set("farmland[moisture=7]")), lambda: summon(t, "cow", drop, ",Health:1000f"),
              lambda: field.has("dirt"), lambda: field.has("farmland"))
    gone(t)

    plate = Place(t, -4, -4)
    check(t, "a pressure plate", "EntityInteractEvent", lambda: (gone(t), plate.set("stone_pressure_plate")),
          lambda: summon(t, "cow", plate.position, ",NoAI:1b"), lambda: plate.has("stone_pressure_plate[powered=true]"),
          lambda: plate.has("stone_pressure_plate[powered=false]"))
    gone(t)

    lines = [line for line in t.server.journal() if "event" in line]
    counts = t.server.probe("counts")
    for event in RECORDED:
        seen = [settled(normal(t, line)) for line in lines if line["event"] == event]
        t.equal(f"{event} comes", True, bool(counts.get(event)))
        t.same_as_paper(f"{event}, all values", seen)
