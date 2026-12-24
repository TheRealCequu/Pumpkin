"""What a plugin learns of fire and of blocks that fade, and what it stops."""

import re
import time

from testing import test
from tests.blocks import during, put, slot
from tests.events import normal

EVENTS = ["BlockIgniteEvent", "BlockBurnEvent", "BlockSpreadEvent", "BlockFadeEvent"]


def lines(t, event, **wanted):
    """The values of the events so far that have these."""
    found = [normal(t, line) for line in t.server.journal() if line.get("event") == event]
    return [values for values in found if all(re.search(pattern, values[getter]) for getter, pattern in wanted.items())]


def wait_for(t, event, seconds=20, **wanted):
    end = time.time() + seconds
    while not (found := lines(t, event, **wanted)) and time.time() < end:
        time.sleep(0.25)
    return found


def place(t, position):
    return "world x{:+} y{} z{:+}".format(position[0] - t.x, position[1], position[2] - t.z)


@test(alone=True, broken={"nobody cancels": "cancelled flint and steel lights nothing"})
def fire_events(t):
    """Every way in which a fire starts, with its cause, and that a plugin can prevent each."""
    bot = t.bot("Builder", op=True)
    t.server.probe(f"record 100000 {' '.join(EVENTS)}")
    t.console("gamerule minecraft:random_tick_speed 0", "difficulty hard")
    for effect in ("resistance", "fire_resistance"):
        t.console(f"effect give {bot.name} {effect} infinite 4")

    def cause(name, block, by_block="None", by_entity="None", player="None"):
        found = wait_for(t, "BlockIgniteEvent", getCause=f"^{name}$", getBlock="^" + re.escape(block) + "\\b")
        t.equal(f"{name} at {block}", [by_block, by_entity, player],
                found and [str(found[-1][getter]) for getter in ("getIgnitingBlock", "getIgnitingEntity", "getPlayer")])

    def prevented(act, words="cancel"):
        if t.broken_by("nobody cancels"):
            act()
            time.sleep(0.5)
        else:
            during(t, "BlockIgniteEvent", words, act)

    ground, spot = t.at(2, 0, -1), t.at(2, 0)
    put(t, ground, "stone")
    light = lambda: bot.do("use_on", at=ground, face=1)
    slot(t, bot, "flint_and_steel")
    prevented(light)
    t.equal("cancelled flint and steel lights nothing", True, t.server_block(spot, "air"))
    cause("FLINT_AND_STEEL", place(t, spot), by_entity="Builder", player="Builder")
    t.like("and does not wear off", "no elements", t.query(f"data get entity {bot.name} SelectedItem.components", "following entity data|no elements"))
    light()
    t.like("it lights the ground", "minecraft:fire", bot.wait_block(*spot, "minecraft:fire"))
    put(t, spot, "air")

    slot(t, bot, "fire_charge", 5)
    prevented(light)
    t.equal("a cancelled fire charge lights nothing", True, t.server_block(spot, "air"))
    cause("FIREBALL", place(t, spot), by_entity="Builder", player="Builder")
    t.like("and is not used up", "has 5 |Found 5", t.query(f"clear {bot.name} minecraft:fire_charge 0", "Found \\d+|has \\d+|No items"))

    put(t, ground, "campfire[lit=false]")
    slot(t, bot, "flint_and_steel")
    prevented(light)
    t.equal("a campfire too", True, t.server_block(ground, "campfire[lit=false]"))
    cause("FLINT_AND_STEEL", place(t, ground), by_entity="Builder", player="Builder")
    arrow = lambda: t.console("summon arrow {}.5 {} {}.5 {{Fire:200s,Motion:[0.0,-1.0,0.0]}}".format(ground[0], ground[1] + 2, ground[2]))
    prevented(arrow)
    t.equal("a burning arrow as well", True, t.server_block(ground, "campfire[lit=false]"))
    cause("ARROW", place(t, ground), by_entity="minecraft:arrow")
    arrow()
    time.sleep(0.5)
    t.equal("which lights it otherwise", True, t.server_block(ground, "campfire[lit=true]"))
    put(t, ground, "candle[lit=false]")
    prevented(arrow)
    t.equal("a candle", True, t.server_block(ground, "candle[lit=false]"))
    put(t, ground, "stone")

    dispenser, above = t.at(-3, 0), t.at(-3, 0, 1)
    put(t, dispenser, "dispenser[facing=up]{Items:[{Slot:0b,id:\"minecraft:flint_and_steel\",count:1}]}")
    # Only on something it can stand on or next to something that burns.
    put(t, t.at(-2, 0, 1), "netherrack")
    put(t, t.at(-3, 1, 1), "oak_planks")
    prevented(lambda: put(t, t.at(-4, 0), "redstone_block"))
    t.equal("a dispenser", True, t.server_block(above, "air"))
    found = wait_for(t, "BlockIgniteEvent", getIgnitingBlock="minecraft:dispenser")
    t.equal("which is the block that ignites", [place(t, above) + " minecraft:air", "FLINT_AND_STEEL"], found and [found[0]["getBlock"], found[0]["getCause"]])
    for position in (dispenser, t.at(-2, 0, 1), t.at(-3, 1, 1), t.at(-4, 0)):
        put(t, position, "air")

    ball = lambda kind, more="": t.console("summon {} {}.5 {} {}.5 {{Motion:[0.0,-1.0,0.0]{}}}".format(kind, spot[0], spot[1] + 3, spot[2], more))
    prevented(lambda: (ball("small_fireball"), time.sleep(1)))
    t.equal("a small fireball", True, t.server_block(spot, "air"))
    cause("FIREBALL", place(t, spot), by_entity="minecraft:small_fireball")

    fires = lambda: "Successfully" in t.query("fill {} {} {} {} {} {} air replace fire".format(*t.at(-6, -6, -2), *t.at(6, 6, 6)), "filled \\d+|No blocks")
    fires()
    strike = lambda: [(t.console("summon lightning_bolt {} {} {}".format(*spot)), time.sleep(0.4)) for _ in range(4)]
    prevented(strike)
    t.equal("lightning", False, fires())
    cause("LIGHTNING", place(t, spot), by_entity="minecraft:lightning_bolt")
    strike()
    t.equal("which burns otherwise", True, fires())

    prevented(lambda: (ball("fireball", ",ExplosionPower:4"), time.sleep(1.5)))
    t.equal("an explosion", False, fires())
    found = lines(t, "BlockIgniteEvent", getCause="EXPLOSION")
    t.equal("with the fireball", [True, "minecraft:fireball"], [len(found) > 0, found and found[0]["getIgnitingEntity"]])

    # Lava below planks, which burn by nothing else.
    floor = t.at(12, 12, 4)
    t.console("fill {} {} {} {} {} {} stone".format(*t.at(9, 9, 4), *t.at(15, 15, 4)))
    t.console("fill {} {} {} {} {} {} oak_planks".format(*t.at(9, 9, 7), *t.at(15, 15, 7)))
    put(t, floor, "lava")
    t.console("gamerule minecraft:random_tick_speed 400")
    prevented(lambda: wait_for(t, "BlockIgniteEvent", getCause="LAVA"))
    t.console("gamerule minecraft:random_tick_speed 0")
    found = lines(t, "BlockIgniteEvent", getCause="LAVA")
    t.like("lava, which is the block that ignites", "minecraft:lava", found and found[0]["getIgnitingBlock"])
    t.console("fill {} {} {} {} {} {} air".format(*t.at(9, 9, 4), *t.at(15, 15, 8)))

    # Fires that never go out, below wool.
    t.console("fill {} {} {} {} {} {} netherrack".format(*t.at(-13, -13, 3), *t.at(-11, -11, 3)))
    wool = (*t.at(-13, -13, 5), *t.at(-11, -11, 5))
    t.console("fill {} {} {} {} {} {} white_wool".format(*wool))
    burning = t.server.when("BlockBurnEvent", "cancel")
    igniting = t.server.when("BlockIgniteEvent", "cancel")
    t.console("fill {} {} {} {} {} {} fire".format(*t.at(-13, -13, 4), *t.at(-11, -11, 4)))
    burnt = wait_for(t, "BlockBurnEvent", 40)
    spread = wait_for(t, "BlockIgniteEvent", 40, getCause="SPREAD")
    left = t.query("fill {} {} {} {} {} {} white_wool replace fire".format(*t.at(-14, -14, 5), *t.at(-10, -10, 9)), "filled \\d+|No blocks")
    t.equal("cancelled fires burn and spread nowhere", True, "No blocks" in left)
    t.like("a block that burns", "minecraft:white_wool", burnt and burnt[0]["getBlock"])
    t.like("by the fire next to it", "minecraft:fire", burnt and burnt[0]["getIgnitingBlock"])
    t.like("a fire that spreads", "minecraft:fire", spread and spread[0]["getIgnitingBlock"])
    t.equal("no BlockSpreadEvent for what may not ignite", [], lines(t, "BlockSpreadEvent", getSource="minecraft:fire"))
    during(t, "BlockSpreadEvent", "event-form gold_block", lambda: (
        t.server.probe(f"stop {burning}"), t.server.probe(f"stop {igniting}"),
        wait_for(t, "BlockSpreadEvent", 40, getSource="minecraft:fire")))
    t.equal("a fire spreads from a fire", True, bool(lines(t, "BlockSpreadEvent", getSource="minecraft:fire")))
    gold = t.query("fill {} {} {} {} {} {} air replace gold_block".format(*t.at(-15, -15, 2), *t.at(-9, -9, 10)), "filled \\d+|No blocks")
    t.like("and becomes what the plugin says", "Successfully", gold)
    t.console("fill {} {} {} {} {} {} air".format(*t.at(-15, -15, 3), *t.at(-9, -9, 10)))


@test(alone=True, broken={"nobody cancels": "ice stays ice"})
def fading_blocks(t):
    """What melts, dies, dries or goes out tells the plugins first."""
    t.bot("Builder", op=True, game_mode="creative")
    # What stands there, what has to be next to it, and what it becomes.
    fading = {
        "ice": ({(0, 1): "glowstone"}, "water"),
        "snow": ({(0, 1): "glowstone"}, "air"),
        "redstone_ore[lit=true]": ({}, "redstone_ore[lit=false]"),
        "tube_coral_block": ({}, "dead_tube_coral_block"),
        "tube_coral[waterlogged=false]": ({}, "dead_tube_coral[waterlogged=false]"),
        "tube_coral_fan[waterlogged=false]": ({}, "dead_tube_coral_fan[waterlogged=false]"),
        "farmland": ({}, "dirt"),
        "dirt_path": ({(1, 0): "stone"}, "dirt"),
        "grass_block": ({(1, 0): "stone"}, "dirt"),
        "mycelium": ({(1, 0): "stone"}, "dirt"),
        "crimson_nylium": ({(1, 0): "stone"}, "netherrack"),
        "fire": ({}, "air"),
    }
    places = {block: t.at(-12 + 4 * (number % 6), -4 + 4 * (number // 6)) for number, block in enumerate(fading)}
    places["ice"] = t.at(-12, -16)  # Its water reaches no other.
    t.console("gamerule minecraft:random_tick_speed 300")
    t.server.probe(f"record 100000 {' '.join(EVENTS)}")
    run = None if t.broken_by("nobody cancels") else t.server.when("BlockFadeEvent", "cancel")
    for block, (around, _) in fading.items():
        x, y, z = places[block]
        put(t, (x, y - 1, z), "stone")
        put(t, (x, y, z), block)
        for (up, on), other in around.items():
            put(t, (x, y + up, z + on), other)
        name = block.split("[")[0]
        wait_for(t, "BlockFadeEvent", 60, getBlock=re.escape(place(t, (x, y, z))) + f" minecraft:{name}")
        t.equal(f"{name} stays {name}", True, t.server_block((x, y, z), name))
    if run:
        t.server.probe(f"stop {run}")
    for block, (_, after) in fading.items():
        name = block.split("[")[0]
        found = lines(t, "BlockFadeEvent", getBlock=re.escape(place(t, places[block])) + f" minecraft:{name}\\b")
        new = found[0]["getNewState"].split("minecraft:")[1] if found else ""
        t.like(f"{name} becomes {after}", "^" + re.escape(after.rstrip("]")), new)
        if name.startswith("tube") or name == "dirt_path":
            continue  # They try it only once.
        end = time.time() + 30
        while (stays := t.server_block(places[block], block)) and time.time() < end:
            time.sleep(0.5)
        t.equal(f"{name} is gone in the end", False, stays)

    grass, dirt = t.at(0, 12), t.at(1, 12)
    put(t, grass, "grass_block")
    during(t, "BlockSpreadEvent", "event-form gold_block", lambda: (put(t, dirt, "dirt"), wait_for(t, "BlockSpreadEvent", 20, getBlock=re.escape(place(t, dirt)))))
    found = lines(t, "BlockSpreadEvent", getBlock=re.escape(place(t, dirt)))
    t.like("grass spreads", "minecraft:grass_block", found and found[0]["getSource"])
    t.equal("into what the plugin says", True, t.server_block(dirt, "gold_block"))
    t.console("gamerule minecraft:random_tick_speed 3")
