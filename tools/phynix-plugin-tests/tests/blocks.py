"""What a plugin learns of blocks that players and the world change, and what it changes about that."""

import re
import time

from testing import test
from tests.events import normal

RECORDED = [
    "BlockPlaceEvent", "BlockMultiPlaceEvent", "BlockBreakEvent", "BlockExpEvent", "BlockDamageEvent", "SignChangeEvent", "PlayerOpenSignEvent",
    "EntityExplodeEvent", "BlockExplodeEvent", "BlockDispenseEvent", "PlayerBucketEmptyEvent", "PlayerBucketFillEvent",
    "BlockFormEvent", "CauldronLevelChangeEvent", "LeavesDecayEvent", "BlockFertilizeEvent", "BlockPistonExtendEvent", "BlockPistonRetractEvent",
]


def during(t, event, words, act):
    """Does something while a listener runs an action in each event of this kind. What the action has answered."""
    run = t.server.when(event, words)
    try:
        act()
        time.sleep(0.5)
        return [line.get("answer", line.get("error")) for line in t.server.probe_answers(run)]
    finally:
        t.server.probe(f"stop {run}")


def slot(t, bot, item, count=1):
    t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:{item} {count}")
    bot.hold(0)
    bot.sync()


def put(t, position, block):
    t.console("setblock {} {} {} minecraft:{}".format(*position, block))


def settled(values):
    """Without what is rolled: the experience of coal and the throw of a dispenser."""
    if values.get("getExpToDrop") in ("0", "1", "2"):
        values["getExpToDrop"] = "0 to 2"
    if "getVelocity" in values:
        parts = [float(part) for part in values["getVelocity"].split(",")]
        values["getVelocity"] = "a small throw" if all(abs(part) < 1 for part in parts) else values["getVelocity"]
    if "getBlocks" in values:
        values["getBlocks"] = re.sub(r"wheat\[age=[1-7]\]", "grown wheat", values["getBlocks"])
    # Whether it is still a piston or moves already.
    if "getRetractLocation" in values:
        values["getBlock"] = values["getBlock"].split(" minecraft:")[0]
    return values


def items_near(t, position, item):
    """Whether such an item lies there."""
    return "passed" in t.query(
        'execute positioned {} {} {} if entity @e[type=item,distance=..8,nbt={{Item:{{id:"minecraft:{}"}}}}]'.format(*position, item),
        "Test (passed|failed)",
    )


@test(alone=True, broken={"nobody cancels": "a cancelled white_bed is gone"})
def blocks_with_two_halves(t):
    """What takes two places leaves the place behind them alone, and gives both back when a plugin cancels it."""
    bot = t.bot("Builder", op=True)
    bot.do("look", yaw=0, pitch=60)
    items = {"white_bed": (0, 1), "oak_door": (1, 0), "sunflower": (1, 0), "small_dripleaf": (1, 0), "straw_bed": (0, 1)}
    for item, (up, on) in items.items():
        ground, spot, half, behind = t.at(0, 3, -1), t.at(0, 3), t.at(0, 3 + on, up), t.at(0, 3 + 2 * on, 2 * up)
        place = lambda: bot.do("use_on", at=ground, face=1)
        put(t, ground, "moss_block")
        put(t, half, "light[level=7]")
        put(t, behind, "chest{Items:[{Slot:0b,id:\"minecraft:dirt\",count:7}]}")
        kept = lambda: t.server.probe("container world {} {} {}".format(*behind))
        slot(t, bot, item)
        if t.broken_by("nobody cancels"):
            place()
            time.sleep(0.5)
        else:
            during(t, "BlockPlaceEvent", "cancel", place)
        t.equal(f"a cancelled {item} is gone", [True, True, {"0": "7 dirt"}],
                [t.server_block(spot, "minecraft:air"), t.server_block(half, "minecraft:light[level=7]"), kept()])
        t.equal("for the client too", ["minecraft:air", "minecraft:light[level=7,waterlogged=false]"],
                [bot.wait_block(*spot, "minecraft:air"), bot.wait_block(*half, "minecraft:light[level=7,waterlogged=false]")])
        slot(t, bot, item)
        place()
        t.like(f"both halves of a {item} stand", item, bot.wait_block(*half, f"minecraft:{item}"))
        time.sleep(0.3)
        t.equal("and the block behind them stays", [True, {"0": "7 dirt"}], [t.server_block(spot, f"minecraft:{item}"), kept()])
        for position in (half, spot, behind):
            put(t, position, "air")


@test(alone=True, broken={"nobody changes the place event": "a cancelled block is taken back"})
def block_events(t):
    """Blocks that a player places and breaks, signs, buckets, and what the world does itself."""
    bot = t.bot("Builder", op=True)
    ask = t.server.probe
    ask(f"record 4 {' '.join(RECORDED)}")

    slot(t, bot, "chest", 5)
    ground, spot = t.at(2, 0, -1), t.at(2, 0)
    place = lambda: bot.do("use_on", at=ground, face=1)  # Where the ground is by then.
    if t.broken_by("nobody changes the place event"):
        place()
    else:
        during(t, "BlockPlaceEvent", "cancel", place)
    t.equal("a cancelled block is taken back", ["minecraft:air", True],
            [bot.wait_block(*spot, "minecraft:air"), t.server_block(spot, "minecraft:air")])
    t.like("it stays in the hand", "has 5", t.query(f"clear {bot.name} minecraft:chest 0", "Found|has \\d+|No items").replace("Found 5", "has 5"))
    put(t, spot, "air")
    slot(t, bot, "chest", 5)
    standing = during(t, "BlockPlaceEvent", "event-standing", place)
    t.like("the block stands while the plugins are asked", "minecraft:chest", (standing or [""])[0])
    t.like("it stays", "minecraft:chest", bot.wait_block(*spot, "minecraft:chest"))
    put(t, spot, "air")
    during(t, "BlockPlaceEvent", "event-standing gold_block", place)
    t.equal("a block that a plugin puts there instead stays", "minecraft:gold_block", bot.wait_block(*spot, "minecraft:gold_block"))

    bot.do("look", yaw=0, pitch=60)
    ground, spot = t.at(0, 3, -1), t.at(0, 3)
    for item, other in {"white_bed": t.at(0, 4), "oak_door": t.at(0, 3, 1)}.items():
        slot(t, bot, item)
        during(t, "BlockPlaceEvent", "cancel", place)
        place()
        t.like(f"both halves of a {item} stand", item, bot.wait_block(*other, f"minecraft:{item}"))
        put(t, spot, "air")
        put(t, other, "air")

    slot(t, bot, "diamond_pickaxe")
    ore = t.at(1, 1)
    dig = lambda: bot.do("dig", at=ore, ticks=30)
    put(t, ore, "coal_ore")
    during(t, "BlockBreakEvent", "event-set setDropItems false", dig)
    t.equal("no drops, as the plugin says", False, items_near(t, ore, "coal"))
    t.console(f"experience set {bot.name} 0 levels", f"experience set {bot.name} 0 points")
    put(t, ore, "coal_ore")
    during(t, "BlockBreakEvent", "event-set setExpToDrop 50", dig)
    # Several orbs, and a player takes one at a time.
    levels, end = "", time.time() + 10
    while "has 4 " not in levels and time.time() < end:
        time.sleep(0.5)
        levels = t.query(f"experience query {bot.name} levels", "has \\d+ experience")
    t.like("the experience that the plugin gives", "has 4 ", levels)

    slot(t, bot, "oak_sign", 3)
    bot.do("use_on", at=t.at(0, 2, -1), face=1)
    sign = t.at(0, 2)
    bot.wait_block(*sign, "minecraft:oak_sign")
    during(t, "SignChangeEvent", "event-line 1 changed", lambda: bot.do("sign", at=sign, lines=["first", "second", "", ""]))
    text = t.query("data get block {} {} {} front_text".format(*sign), "front_text|has the following")
    t.equal("the sign has both lines", [True, True, False], [word in text for word in ("first", "changed", "second")])
    slot(t, bot, "air")
    bot.do("use_on", at=sign, face=1)

    slot(t, bot, "water_bucket")
    bot.do("look", yaw=0, pitch=90)
    feet = tuple(int(part // 1) for part in bot.position())
    during(t, "PlayerBucketEmptyEvent", "cancel", lambda: bot.do("use"))
    t.equal("a cancelled bucket stays full", True, t.server_block(feet, "minecraft:air"))
    bot.do("use")
    t.like("the water comes", "minecraft:water", bot.wait_block(*feet, "minecraft:water"))
    bot.do("use")
    t.like("and goes back", "minecraft:air", bot.wait_block(*feet, "minecraft:air"))

    cauldron = t.at(-2, 0)
    put(t, cauldron, "cauldron")
    slot(t, bot, "water_bucket")
    during(t, "CauldronLevelChangeEvent", "cancel", lambda: bot.do("use_on", at=cauldron, face=1))
    t.equal("a cancelled cauldron stays empty", True, t.server_block(cauldron, "minecraft:cauldron"))
    bot.do("use_on", at=cauldron, face=1)
    t.like("the cauldron is full", "minecraft:water_cauldron", bot.wait_block(*cauldron, "minecraft:water_cauldron"))

    field = t.at(-3, -3)
    t.console("setblock {} {} {} minecraft:farmland".format(field[0], field[1] - 1, field[2]))
    put(t, field, "wheat")
    slot(t, bot, "bone_meal", 9)
    during(t, "BlockFertilizeEvent", "cancel", lambda: bot.do("use_on", at=field, face=1))
    t.equal("cancelled bone meal lets nothing grow", True, t.server_block(field, "minecraft:wheat[age=0]"))
    during(t, "BlockFertilizeEvent", "event-grow-less", lambda: bot.do("use_on", at=field, face=1))
    t.equal("nor does it where a plugin takes the block out", True, t.server_block(field, "minecraft:wheat[age=0]"))
    bot.do("use_on", at=field, face=1)
    t.equal("bone meal lets it grow", False, t.server_block(field, "minecraft:wheat[age=0]"))

    lava, water = t.at(6, 0), t.at(7, 0)
    put(t, lava, "lava")
    during(t, "BlockFormEvent", "event-form gold_block", lambda: put(t, water, "water"))
    t.equal("the lava becomes what the plugin says", "minecraft:gold_block", bot.wait_block(*lava, "minecraft:gold_block"))
    put(t, water, "air")

    dispenser = t.at(-4, -4)
    put(t, dispenser, "dispenser[facing=up]{Items:[{Slot:0b,id:\"minecraft:cobblestone\",count:3}]}")
    during(t, "BlockDispenseEvent", "event-set setItem diamond", lambda: put(t, t.at(-4, -5), "redstone_block"))
    t.equal("the dispenser throws what the plugin says", [True, False],
            [items_near(t, dispenser, "diamond"), items_near(t, dispenser, "cobblestone")])
    t.equal("and loses its own", {"0": "2 cobblestone"}, ask("container world {} {} {}".format(*dispenser)))

    piston, stone = t.at(-6, 4), t.at(-5, 4)
    put(t, piston, "sticky_piston[facing=east]")
    put(t, stone, "stone")
    power = t.at(-7, 4)
    put(t, power, "redstone_block")
    bot.wait_block(*t.at(-4, 4), "minecraft:stone")
    time.sleep(0.5)
    put(t, power, "air")
    t.equal("the piston brings the stone back", "minecraft:stone", bot.wait_block(*stone, "minecraft:stone"))

    leaves = t.at(8, 8)
    put(t, leaves, "oak_leaves[distance=7]")
    bot.wait_block(*leaves, "minecraft:oak_leaves")
    t.console("gamerule minecraft:random_tick_speed 300")
    t.equal("the leaves decay", "minecraft:air", bot.wait_block(*leaves, "minecraft:air", seconds=10))
    t.console("gamerule minecraft:random_tick_speed 3")

    blast = t.at(12, -12)
    glass, wood = t.at(13, -12), t.at(11, -12)
    put(t, glass, "glass")
    put(t, wood, "oak_planks")
    x, y, z = blast
    spare = t.server.when("EntityExplodeEvent", "event-spare glass")
    during(t, "EntityExplodeEvent", "event-set setYield 0", lambda: (
        t.console(f"summon minecraft:tnt {x}.5 {y} {z}.5 {{fuse:1}}"), time.sleep(1)))
    t.server.probe(f"stop {spare}")
    t.equal("the explosion spares the glass alone", [True, True],
            [t.server_block(glass, "minecraft:glass"), t.server_block(wood, "minecraft:air")])
    t.equal("nothing is left of it", False, items_near(t, blast, "oak_planks"))
    t.equal("a plugin cancels its own explosion", False, during(t, "BlockExplodeEvent", "cancel", lambda: t.facts.update(
        cancelled=ask(f"explode world {x} {y} {z} 3"))) and t.facts["cancelled"])

    lines = [line for line in t.server.journal() if "event" in line]
    counts = ask("counts")
    for event in RECORDED:
        seen = [settled(normal(t, line)) for line in lines if line["event"] == event]
        t.equal(f"{event} comes", True, bool(counts.get(event)))
        t.same_as_paper(f"{event}, all values", seen)


@test(alone=True, broken={"nobody cancels": "a cancelled lever stays off"})
def drops_and_currents(t):
    """What a player gets out of a block, and the redstone current of blocks."""
    bot = t.bot("Builder", op=True)
    slot(t, bot, "diamond_pickaxe")
    spot = t.at(2, 0)
    dig = lambda: bot.do("dig", at=spot, ticks=60)
    put(t, spot, "coal_ore")
    during(t, "BlockDropItemEvent", "cancel", dig)
    t.equal("a cancelled drop doesn't come", [True, False], [t.server_block(spot, "minecraft:air"), items_near(t, spot, "coal")])

    t.chest(spot, mark=2, count=5)
    names = during(t, "BlockDropItemEvent", "event-drops stone", dig)
    t.equal("the chest and what was in it are one event", ["[1 CHEST, 5 STONE]"], names)
    time.sleep(1)
    t.equal("a removed item doesn't come", False, items_near(t, spot, "stone"))
    put(t, spot, "coal_ore")
    during(t, "BlockDropItemEvent", "event-keep-drops", dig)
    time.sleep(0.5)
    t.equal("a plugin still has the item that lies there", [["true true yes 1 COAL"], False],
            [t.server.probe("take-kept-drops"), items_near(t, spot, "coal")])
    put(t, spot, "coal_ore")
    during(t, "BlockDropItemEvent", "event-keep-drops 120", dig)
    t.equal("it has as many as a plugin says", ["true true yes 120 COAL"], t.server.probe("take-kept-drops"))
    put(t, spot, "coal_ore")
    during(t, "BlockDropItemEvent", "event-keep-drops 0", dig)
    time.sleep(0.5)
    t.equal("what a plugin has taken out of the stack doesn't lie there", False, items_near(t, spot, "coal"))
    t.server.probe("take-kept-drops")
    t.console("kill @e[type=minecraft:item]")
    t.chest(spot, mark=2, count=5)
    during(t, "BlockBreakEvent", "event-set setDropItems false", dig)
    t.equal("what is in a chest doesn't drop either", [False, False], [items_near(t, spot, "chest"), items_near(t, spot, "stone")])
    put(t, spot, "ice")
    during(t, "BlockDropItemEvent", "event-standing gold_block", dig)
    t.equal("a block that a plugin puts there stays", True, t.server_block(spot, "minecraft:gold_block"))
    for tool in ("shears", "diamond_pickaxe"):
        slot(t, bot, tool)
        for side, facing in ((-1, "east"), (1, "west")):
            put(t, t.at(2 + 2 * side, 0), "stone")
            put(t, t.at(2 + side, 0), f"tripwire_hook[facing={facing},attached=true]")
        put(t, spot, "tripwire[attached=true,east=true,west=true]")
        drops = during(t, "BlockDropItemEvent", "event-drops string", dig)
        hook = "minecraft:tripwire_hook[attached=false,powered=false]"
        time.sleep(1)
        t.equal(f"a tripwire that {tool} cut is gone for its hooks too", [["[1 STRING]"], True, True, True],
                [drops, t.server_block(spot, "minecraft:air"),
                 t.server_block(t.at(1, 0), hook), t.server_block(t.at(3, 0), hook)])
    for x in (0, 1, 3, 4):
        put(t, t.at(x, 0), "air")
    put(t, spot, "oak_door[half=lower]")
    top = [spot[0], spot[1] + 1, spot[2]]
    put(t, top, "oak_door[half=upper]")
    t.equal("the upper half of a door gives the door", ["[1 OAK_DOOR]"],
            during(t, "BlockDropItemEvent", "event-drops stone", lambda: bot.do("dig", at=top, ticks=120)))
    put(t, spot, "obsidian")
    slot(t, bot, "air")
    slot(t, bot, "netherite_pickaxe")
    t.console("gamemode creative " + bot.name)
    t.equal("no drops are an event, too", ["[]"], during(t, "BlockDropItemEvent", "event-drops stone", lambda: bot.do("dig", at=spot, ticks=1)))
    t.console("gamemode survival " + bot.name)
    slot(t, bot, "air")

    lever, lamp = t.at(0, 2), t.at(1, 2)
    put(t, lever, "lever[face=floor,facing=north]")
    put(t, lamp, "redstone_lamp")
    use = lambda: bot.do("use_on", at=lever, face=1)
    is_lit = lambda lit: t.server_block(lamp, f"minecraft:redstone_lamp[lit={lit}]")
    if t.broken_by("nobody cancels"):
        use()
    else:
        during(t, "BlockRedstoneEvent", "event-set setNewCurrent 0", use)
    t.equal("a cancelled lever stays off", True, t.server_block(lever, "minecraft:lever[powered=false]"))
    t.server.probe("record 200 BlockRedstoneEvent")
    use()
    time.sleep(0.5)
    t.equal("it lights the lamp", True, is_lit("true"))
    use()
    time.sleep(1)
    t.equal("and puts it out", True, is_lit("false"))

    wire = t.at(-1, 3)
    for x in range(-1, 4):
        put(t, t.at(x, 3), "redstone_wire")
    put(t, t.at(4, 3), "repeater[facing=west]")
    put(t, t.at(5, 3), "note_block")
    put(t, t.at(-2, 3), "redstone_block")
    time.sleep(1)
    put(t, t.at(-2, 3), "air")
    time.sleep(1)
    button, watched = t.at(-2, 5), t.at(2, 5)
    put(t, button, "stone_button[face=floor]")
    bot.do("use_on", at=button, face=1)
    put(t, t.at(3, 5), "observer[facing=west]")
    time.sleep(1)
    put(t, watched, "stone")
    time.sleep(2)
    t.equal("the wire is off", True, t.server_block(wire, "minecraft:redstone_wire[power=0]"))
    changes = sorted(
        "{} {} to {}".format(values["getBlock"].split("[")[0], values["getOldCurrent"], values["getNewCurrent"])
        for values in (normal(t, line) for line in t.server.journal() if line.get("event") == "BlockRedstoneEvent")
    )
    t.same_as_paper("which blocks change by how much", changes)
