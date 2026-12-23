"""Inventories: plugins and players see and change the same slots."""

from testing import test

HELD = 36  # Slots of the player's own window: crafting, armor from 5, storage from 9, hotbar from 36, off hand 45
HELMET = 5
OFF_HAND = 45
TICKS = 5


def seen(slots):
    """The filled slots as the probe writes them."""
    return {str(slot): f"{item['count']} {item['id'].removeprefix('minecraft:')}" for slot, item in enumerate(slots) if item}


def until(t, step, expected, look):
    """The client hears of a change with the next tick."""
    for _ in range(20):
        got = look()
        if got == expected:
            break
    return t.equal(step, expected, got)


@test(broken={"the plugin does nothing": "the client sees what the plugin put in"})
def inventory_player(t):
    """The inventory of a player, written by a plugin and by the player."""
    bot = t.bot("Pocket", op=True)
    name = f"player:{bot.name}"
    probe = t.server.probe
    pockets = lambda: seen(bot.state()["inventory"])
    if not t.broken_by("the plugin does nothing"):
        for slot, item, count in ((0, "stone", 5), (20, "dirt", 3), (39, "diamond_helmet", 1), (40, "shield", 1)):
            probe(f"slot-set {name} {slot} {item} {count}")
    until(t, "the client sees what the plugin put in",
          {str(HELMET): "1 diamond_helmet", "20": "3 dirt", str(HELD): "5 stone", str(OFF_HAND): "1 shield"}, pockets)

    probe(f"slot-amount {name} 0 4")
    until(t, "an item that is changed itself", "4 stone", lambda: pockets().get(str(HELD)))
    probe(f"slot-amount {name} 0 7 {TICKS}")
    until(t, "an item that is changed ticks later", "7 stone", lambda: (bot.sync(), pockets())[1].get(str(HELD)))

    t.console(f"item replace entity {bot.name} hotbar.1 with minecraft:bread 9")
    until(t, "the client sees what the server put in",
          {str(HELMET): "1 diamond_helmet", "20": "3 dirt", str(HELD): "7 stone", str(HELD + 1): "9 bread",
           str(OFF_HAND): "1 shield"}, lambda: (bot.sync(), pockets())[1])
    t.equal("the plugin sees what the server put in", "9 bread", probe(f"slots {name}").get("1"))
    bot.click(HELD + 1)
    bot.click(HELD + 2)
    t.equal("the plugin sees what the player moved", [None, "9 bread"],
            [probe(f"slots {name}").get(slot) for slot in ("1", "2")])

    t.equal("everything fits", 0, probe(f"slot-add {name} stone 70"))
    t.equal("added items fill up the stack first", ["64 stone", "13 stone"],
            [probe(f"slots {name}").get(slot) for slot in ("0", "1")])
    t.equal("everything is there to take", 0, probe(f"slot-remove {name} stone 65"))
    until(t, "the client sees what is left", {str(HELMET): "1 diamond_helmet", "20": "3 dirt",
          str(HELD + 1): "12 stone", str(HELD + 2): "9 bread", str(OFF_HAND): "1 shield"}, pockets)

    bot.hold(2)
    bot.sync()
    t.equal("the plugin sees the held slot", "2 BREAD", probe(f"held {bot.name}"))
    probe(f"held {bot.name} 1")
    until(t, "the client holds what the plugin chose", 1, lambda: (bot.sync(), bot.state())[1]["held"])
    t.equal("the server holds it too", "1 STONE", probe(f"held {bot.name}"))


@test(broken={"the plugin does nothing": "the client sees it in the chest"})
def inventory_containers(t):
    """Chests, a hopper and an ender chest, and an item that goes from one to the other."""
    bot = t.bot("Boxes", op=True)
    probe = t.server.probe
    x, y, z = t.at(2, 1)
    t.console(f"setblock {x} {y} {z} minecraft:chest[type=right]", f"setblock {x - 1} {y} {z} minecraft:chest[type=left]",
              f"setblock {x} {y} {z + 2} minecraft:hopper[enabled=false]", f"setblock {x - 2} {y} {z + 2} minecraft:ender_chest")
    chest, hopper, ender = f"block:world:{x}:{y}:{z}", f"block:world:{x}:{y}:{z + 2}", f"ender:{bot.name}"
    if not t.broken_by("the plugin does nothing"):
        probe(f"slot-set {chest} 3 stone 10")
        probe(f"slot-set {chest} 30 dirt 11")
    for at in (x, x - 1):
        window = t.need(t.check("the chest opens", "a window", window := bot.open(at, y, z), window)) or window
        t.equal("the client sees it in the chest", {"3": "10 stone", "30": "11 dirt"}, seen(window["slots"][:54]))
        if at == x:
            bot.close()
    probe(f"slot-amount {chest} 30 5")
    until(t, "an open window follows", "5 dirt", lambda: seen(bot.window()["slots"][:54]).get("30"))
    bot.click(3)
    t.equal("the plugin sees what the player took", {"30": "5 dirt"}, probe(f"slots {chest}"))
    bot.click(5)
    bot.close()
    t.equal("the plugin moves an item", {"1": "10 stone"}, probe(f"slot-move {chest} 5 {hopper} 1"))
    t.equal("it is only in one place", [{"30": "5 dirt"}, {"1": "10 stone"}],
            [probe(f"slots {place}") for place in (chest, hopper)])
    t.equal("the plugin moves it on", {"26": "10 stone"}, probe(f"slot-move {hopper} 1 {ender} 26"))
    window = bot.open(x - 2, y, z + 2)
    t.need(t.check("the ender chest opens", "a window", window, window))
    t.equal("the client sees it there", {"26": "10 stone"}, seen(window["slots"][:27]))
    bot.close()
    t.equal("the hopper is empty", {}, probe(f"slots {hopper}"))


@test(broken={"the plugin does nothing": "the mob wears it"})
def inventory_equipment(t):
    """What a mob wears."""
    t.bot("Tailor")
    probe = t.server.probe
    x, y, z = t.at(3, 3)
    t.console(f"summon minecraft:zombie {x + 0.5} {y} {z + 0.5} {{NoAI:1b,PersistenceRequired:1b,Tags:[worn{t.number}],"
              "equipment:{mainhand:{id:\"minecraft:iron_sword\",count:1}}}")
    where = f"world {x} {y} {z}"
    t.equal("the plugin sees what it holds", "IRON_SWORD", probe(f"worn {where} HAND"))
    if not t.broken_by("the plugin does nothing"):
        probe(f"wear {where} HEAD golden_helmet")
    data = t.query(f"data get entity @e[tag=worn{t.number},limit=1] equipment", "entity data|No entity")
    t.like("the mob wears it", "golden_helmet", data)
    t.like("it still holds the sword", "iron_sword", data)
