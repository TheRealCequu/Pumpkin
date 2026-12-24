"""Crafting tables, anvils, enchanting tables, furnaces and brewing stands: what plugins hear and change."""

import re
import time

from testing import test

from tests.menus import SHIFT, THROW, held, shown, text


def place(at):
    return ":".join(map(str, at))


def slot_of(bot, item):
    """Where the player has it in the open window. The slots of the station come first."""
    slots = shown(bot.window()["slots"])
    return max(slot for slot, found in slots.items() if found.endswith(f" {item}"))


@test(broken={"nobody puts anything in": "the planks of a log"})
def station_crafting(t):
    """A plugin changes and takes away what a crafting grid makes."""
    bot = t.bot("Crafter", op=True)
    probe = t.server.probe
    log = lambda: probe(f"station-log {bot.name}")

    def grid():
        slots = bot.window()["slots"]
        return text(slots[0]), text(slots[1])

    t.console(f"give {bot.name} minecraft:oak_log 9")
    probe(f"table {bot.name} workbench")
    bot.sync()
    log()
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "oak_log"))
    bot.click(1)
    t.equal("the planks of a log", ("4 oak_planks", "9 oak_log"), grid())
    t.equal("the event", "craft 4 oak_planks, result 4 oak_planks", (log() or [None])[-1])

    probe(f"station-on {bot.name} craft diamond 2")
    bot.click(0)
    t.equal("one is taken, the next one is of the plugin", ("4 oak_planks", "2 diamond", "8 oak_log"),
            (text(bot.state()["cursor"]), *grid()))
    probe(f"station-on {bot.name} craft nothing")
    bot.click(37)
    bot.click(0, 0, SHIFT)
    t.equal("the plugin allows no more", (None, "7 oak_log"), grid())
    logs = held(bot)
    bot.click(0)
    bot.click(0, 0, SHIFT)
    bot.click(0, 1, THROW)
    t.equal("nothing comes out where the plugin allows nothing", logs, held(bot))
    probe(f"station-on {bot.name} craft")
    bot.click(1, 0, SHIFT)
    probe(f"station-put {bot.name} 0 diamond 1")
    bot.sync()
    for _ in range(3):
        bot.click(0)
    t.equal("what a plugin puts there is taken once", ("1 diamond", (None, None)), (text(bot.state()["cursor"]), grid()))
    bot.close()
    bot.sync()
    t.equal("the grid and the cursor come back", {**logs, "diamond": logs["diamond"] + 1}, held(bot))


@test(broken={"nobody puts anything in": "the whole stack is crafted"})
def station_crafting_all(t):
    """Shift click takes as much as a plugin allows, and never more than the grid pays for."""
    bot = t.bot("Bulk", op=True)
    probe = t.server.probe
    t.console(f"give {bot.name} minecraft:oak_log 5")
    probe(f"table {bot.name} workbench")
    bot.sync()
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "oak_log"))
        bot.click(1)
    bot.click(0, 0, SHIFT)
    t.equal("the whole stack is crafted", {"oak_planks": 20}, held(bot))
    probe(f"station-on {bot.name} craft diamond 1")
    t.console(f"clear {bot.name}", f"give {bot.name} minecraft:oak_log 5")
    bot.sync()
    bot.click(slot_of(bot, "oak_log"))
    bot.click(1)
    bot.click(0, 0, SHIFT)
    t.equal("each log pays for one thing of the plugin", {"diamond": 5}, held(bot))
    probe(f"station-on {bot.name} craft")
    bot.close()


@test(broken={"nobody puts anything in": "the new name"})
def station_anvil(t):
    """A plugin changes the price and the result of an anvil."""
    bot = t.bot("Forger", op=True)
    probe = t.server.probe
    log = lambda: probe(f"station-log {bot.name}")
    result = lambda: text(bot.window()["slots"][2])
    t.console(f"gamemode survival {bot.name}", f"give {bot.name} minecraft:iron_sword 1",
              f"experience add {bot.name} 10 levels")
    probe(f"table {bot.name} anvil")
    bot.sync()
    log()
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "iron_sword"), 0, SHIFT)
    bot.do("rename", name="Excalibur")
    bot.sync()
    t.equal("the new name", "1 iron_sword", result())
    t.equal("the event", "anvil 1 iron_sword called Excalibur for 1", (log() or [None])[-1])
    probe(f"station-on {bot.name} anvil cost 30")
    bot.do("rename", name="Sting")
    bot.sync()
    bot.click(2)
    t.equal("too expensive", (None, "1 iron_sword"), (text(bot.state()["cursor"]), text(bot.window()["slots"][0])))
    probe(f"station-on {bot.name} anvil nothing")
    bot.do("rename", name="Orcrist")
    bot.sync()
    t.equal("the plugin allows nothing", None, result())
    bot.click(2, 0, SHIFT)
    t.equal("the sword stays", {"iron_sword": 1}, held(bot))
    probe(f"station-on {bot.name} anvil diamond 3")
    bot.do("rename", name="Glamdring")
    bot.sync()
    t.equal("something else", "3 diamond", result())
    bot.click(2)
    t.equal("the player gets it for the sword", {"diamond": 3}, held(bot))
    t.console(f"clear {bot.name}", f"give {bot.name} minecraft:iron_axe 1")
    probe(f"station-on {bot.name} anvil cost 0")
    bot.sync()
    bot.click(slot_of(bot, "iron_axe"), 0, SHIFT)
    bot.do("rename", name="Gift")
    bot.sync()
    bot.click(2, 0, SHIFT)
    t.equal("it can be free", (None, None), tuple(text(i) for i in (bot.window()["slots"][0], bot.window()["slots"][2])))
    probe(f"station-on {bot.name} anvil")
    bot.close()


@test(broken={"nobody puts anything in": "the grindstone"})
def station_grindstone_and_smithing(t):
    """Results of a grindstone and a smithing table."""
    bot = t.bot("Grinder", op=True)
    probe = t.server.probe
    log = lambda: probe(f"station-log {bot.name}")
    stone, table = t.at(2, 0), t.at(2, 1)
    t.console(f"setblock {' '.join(map(str, stone))} minecraft:grindstone[face=floor]",
              f"setblock {' '.join(map(str, table))} minecraft:smithing_table",
              f"give {bot.name} minecraft:iron_sword[enchantments={{sharpness:2}}]",
              f"give {bot.name} minecraft:netherite_upgrade_smithing_template",
              f"give {bot.name} minecraft:diamond_axe", f"give {bot.name} minecraft:netherite_ingot")
    bot.sync()
    t.need(t.equal("the grindstone opens", True, bot.open(*stone) is not None))
    log()
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "iron_sword"), 0, SHIFT)
    t.equal("the grindstone", ("1 iron_sword", "grindstone 1 iron_sword"),
            (text(bot.window()["slots"][2]), (log() or [None])[-1]))
    bot.click(0, 0, SHIFT)
    probe(f"station-on {bot.name} grindstone emerald 1")
    bot.click(slot_of(bot, "iron_sword"), 0, SHIFT)
    bot.click(2, 0, SHIFT)
    probe(f"station-on {bot.name} grindstone")
    probe(f"station-put {bot.name} 0 golden_axe 1 2 apple 7")
    bot.sync()
    t.equal("a plugin puts in both", ["1 golden_axe", None, "7 apple"], [text(i) for i in bot.window()["slots"][:3]])
    bot.click(2, 1)
    t.equal("a right click takes all of a result", ("7 apple", [None] * 3),
            (text(bot.state()["cursor"]), [text(i) for i in bot.window()["slots"][:3]]))
    bot.close()
    t.console(f"clear {bot.name} minecraft:apple")
    bot.sync()
    rest = {"netherite_upgrade_smithing_template": 1, "diamond_axe": 1, "netherite_ingot": 1}
    t.equal("the emerald of the plugin for the sword", {"emerald": 1, **rest}, held(bot))

    t.need(t.equal("the smithing table opens", True, bot.open(*table) is not None))
    for item in rest:
        bot.click(slot_of(bot, item), 0, SHIFT)
    t.equal("the smithing table", ("1 netherite_axe", ["smithing nothing", "smithing 1 netherite_axe"]),
            (text(bot.window()["slots"][3]), sorted({line for line in log() if line.startswith("smithing")}, key=len)))
    bot.click(3, 0, SHIFT)
    bot.close()
    t.equal("the axe for the three items", {"emerald": 1, "netherite_axe": 1}, held(bot))


@test(broken={"nobody puts anything in": "the stonecutter"})
def station_results(t):
    """Results of a stonecutter, a loom and a cartography table."""
    bot = t.bot("Mason", op=True)
    probe = t.server.probe
    log = lambda: probe(f"station-log {bot.name}")
    slots = lambda count: [text(item) for item in bot.window()["slots"][:count]]
    cutter, loom, maps = t.at(2, 0), t.at(2, 1), t.at(2, 2)
    t.console(f"setblock {' '.join(map(str, cutter))} minecraft:stonecutter",
              f"setblock {' '.join(map(str, loom))} minecraft:loom",
              f"setblock {' '.join(map(str, maps))} minecraft:cartography_table",
              f"give {bot.name} minecraft:stone 4", f"give {bot.name} minecraft:white_banner 3",
              f"give {bot.name} minecraft:red_dye 3", f"give {bot.name} minecraft:map 2")
    bot.sync()
    bot.hold(3)
    bot.do("use")
    bot.sync()

    t.need(t.equal("the stonecutter opens", True, bot.open(*cutter) is not None))
    log()
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "stone"), 0, SHIFT)
    t.equal("the stonecutter", (["4 stone", None], "stonecutter nothing"), (slots(2), (log() or [None])[-1]))
    bot.do("button", button=0)
    bot.sync()
    made = slots(2)[1]
    t.check("a chosen recipe", "a result", made, made is not None)
    probe(f"station-on {bot.name} stonecutter emerald 2")
    bot.click(1)
    t.equal("the next one is worked out after the plugin", (made, ["3 stone", made]), (text(bot.state()["cursor"]), slots(2)))
    bot.click(2)
    probe(f"station-on {bot.name} stonecutter")
    bot.close()

    t.need(t.equal("the loom opens", True, bot.open(*loom) is not None))
    log()
    bot.click(slot_of(bot, "white_banner"), 0, SHIFT)
    bot.click(slot_of(bot, "red_dye"), 0, SHIFT)
    t.equal("the loom", (["3 white_banner", "3 red_dye", None, None], {"loom nothing"}), (slots(4), set(log())))
    bot.do("button", button=3)
    bot.sync()
    t.equal("a chosen pattern", "1 white_banner", slots(4)[3])
    probe(f"station-on {bot.name} loom double")
    for _ in range(2):
        bot.click(1, 1)
        bot.click(1)
    t.equal("a plugin doubles it only once", "2 white_banner", slots(4)[3])
    probe(f"station-on {bot.name} loom")
    bot.click(1, 1)
    bot.click(1)
    log()
    bot.click(3)
    t.equal("the next one is asked about", ("1 white_banner", ["2 white_banner", "2 red_dye", None, "1 white_banner"], "loom 1 white_banner"),
            (text(bot.state()["cursor"]), slots(4), (log() or [None])[-1]))
    probe(f"station-on {bot.name} loom emerald 1")
    bot.click(5)
    bot.click(3)
    t.equal("the banner before the plugin is still one", "1 white_banner", text(bot.state()["cursor"]))
    t.equal("the plugin makes an emerald of the last", ["1 white_banner", "1 red_dye", None, "1 emerald"], slots(4))
    bot.click(6)
    bot.click(3)
    t.equal("the emerald for the last banner", ("1 emerald", [None] * 4), (text(bot.state()["cursor"]), slots(4)))
    probe(f"station-on {bot.name} loom")
    bot.close()

    t.need(t.equal("the cartography table opens", True, bot.open(*maps) is not None))
    log()
    bot.click(slot_of(bot, "filled_map"), 0, SHIFT)
    probe(f"station-on {bot.name} cartography nothing")
    bot.click(slot_of(bot, "map"), 0, SHIFT)
    t.equal("a plugin forbids to copy a map", (["1 filled_map", "1 map", None], True),
            (slots(3), "cartography 2 filled_map" in log()))
    bot.click(2, 0, SHIFT)
    t.equal("nothing is taken", ["1 filled_map", "1 map", None], slots(3))
    probe(f"station-on {bot.name} cartography")
    bot.close()


@test(broken={"nobody cancels": "the trade stays"})
def station_choices(t):
    """A plugin forbids a trade, a click in the recipe book, and to take the book of a lectern."""
    bot = t.bot("Chooser", op=True)
    probe = t.server.probe
    log = lambda: probe(f"station-log {bot.name}")
    slots = lambda count: [text(item) for item in bot.window()["slots"][:count]]

    def cancel(kind):
        if not t.broken_by("nobody cancels"):
            probe(f"station-on {bot.name} {kind} cancel")

    x, y, z = t.at(2, 0)
    offer = 'buy:{id:"minecraft:%s",count:2},sell:{id:"minecraft:diamond",count:1},maxUses:9'
    offers = ",".join("{" + offer % item + "}" for item in ("emerald", "coal"))
    t.console(f'summon minecraft:villager {x}.5 {y} {z}.5 {{NoAI:1b,VillagerData:{{profession:"minecraft:farmer",'
              f'level:5,type:"minecraft:plains"}},Offers:{{Recipes:[{offers}]}}}}',
              f"give {bot.name} minecraft:emerald 5", f"give {bot.name} minecraft:coal 5")
    bot.sync()
    mark = bot.mark()
    bot.do("interact", entity=bot.entities("villager")[0]["id"])
    t.need(t.check("the villager trades", "a window", None, bot.wait("window_opened", since=mark)))
    log()
    cancel("trade")
    bot.do("select_trade", index=1)
    bot.sync()
    t.equal("the trade stays", ([None] * 3, ["trade 1 of 2, MERCHANT"]), (slots(3), log()))
    probe(f"station-on {bot.name} trade")
    bot.do("select_trade", index=1)
    bot.sync()
    t.equal("the coal goes in", ["5 coal", None, "1 diamond"], slots(3))
    bot.close()
    t.equal("the player has everything again", {"emerald": 5, "coal": 5}, held(bot))

    t.console(f"clear {bot.name}", f"give {bot.name} minecraft:acacia_planks 12", f"recipe take {bot.name} *",
              f"recipe give {bot.name} minecraft:acacia_boat")
    bot.sync()
    recipe = bot.state()["recipe"]
    probe(f"table {bot.name} workbench")
    bot.sync()
    log()
    cancel("recipe")
    bot.do("place_recipe", recipe=recipe, all=True)
    bot.sync()
    t.equal("the grid stays empty", ([None] * 10, ["recipe minecraft:acacia_boat, all"]), (slots(10), log()))
    probe(f"station-on {bot.name} recipe one")
    bot.do("place_recipe", recipe=recipe, all=True)
    bot.sync()
    events = log()
    t.equal("the plugin wants only one", (["1 acacia_boat", "1 acacia_planks"], ["recipe minecraft:acacia_boat, all", "old-recipe 1 acacia_boat"]),
            (slots(2), events[:2]))
    probe(f"station-on {bot.name} recipe")
    bot.close()
    t.equal("all planks are back", {"acacia_planks": 12}, held(bot))

    lectern = t.at(-2, 0)
    t.console(f"clear {bot.name}", f"setblock {' '.join(map(str, lectern))} minecraft:lectern[has_book=true]"
              '{Book:{id:"minecraft:writable_book",count:1,components:{"minecraft:writable_book_content":{pages:["a"]}}}}')
    bot.sync()
    t.need(t.equal("the lectern opens", True, bot.open(*lectern) is not None))
    log()
    cancel("book")
    bot.do("button", button=3)
    bot.sync()
    t.equal("the book stays", ([f"book 1 writable_book at {place(lectern)}"], "1 writable_book"), (log(), *slots(1)))
    probe(f"station-on {bot.name} book")
    bot.do("button", button=3)
    bot.close()
    t.equal("the player takes it", {"writable_book": 1}, held(bot))


@test(broken={"nobody cancels": "the logs stay"})
def station_crafter(t):
    """A plugin forbids and changes what a crafter makes."""
    bot = t.bot("Automat", op=True)
    probe = t.server.probe
    crafter, power, chest = t.at(2, 0), t.at(3, 0), t.at(2, 0, 1)
    log = lambda: probe(f"station-log {place(crafter)}")

    def pulse():
        at = " ".join(map(str, power))
        t.console(f"setblock {at} minecraft:redstone_block")
        time.sleep(0.6)
        t.console(f"setblock {at} minecraft:air")
        time.sleep(0.3)

    def inside(at, count):
        t.need(t.check(f"{at} opens", "a window", None, bot.open(*at) is not None))
        slots = [text(item) for item in bot.window()["slots"][:count]]
        bot.close()
        return slots

    t.console(f"setblock {' '.join(map(str, chest))} minecraft:chest",
              f"setblock {' '.join(map(str, crafter))} minecraft:crafter[orientation=up_north]"
              '{Items:[{Slot:0b,id:"minecraft:birch_log",count:3}]}')
    if not t.broken_by("nobody cancels"):
        probe(f"station-on {place(crafter)} crafter cancel")
    pulse()
    t.equal("the logs stay", (["3 birch_log"], [None], ["crafter 4 birch_planks with minecraft:birch_planks"]),
            (inside(crafter, 1), inside(chest, 1), log()))
    probe(f"station-on {place(crafter)} crafter emerald 2")
    pulse()
    probe(f"station-on {place(crafter)} crafter")
    pulse()
    t.equal("two of the plugin, then planks", (["1 birch_log"], ["2 emerald", "4 birch_planks"]), (inside(crafter, 1), inside(chest, 2)))


@test(broken={"nobody puts anything in": "the offers"})
def station_enchanting(t):
    """A plugin changes the offers and the enchantments of a table."""
    bot = t.bot("Mage", op=True)
    probe = t.server.probe
    log = lambda: [line for line in probe(f"station-log {bot.name}") if not line.startswith("offers 0")]
    table = t.at(2, 0)
    t.console(f"setblock {' '.join(map(str, table))} minecraft:enchanting_table", f"gamemode survival {bot.name}",
              f"give {bot.name} minecraft:diamond_sword", f"give {bot.name} minecraft:lapis_lazuli 16",
              f"experience add {bot.name} 30 levels")
    bot.sync()
    t.need(t.equal("the table opens", True, bot.open(*table) is not None))
    if not t.broken_by("nobody puts anything in"):
        bot.click(slot_of(bot, "diamond_sword"), 0, SHIFT)
    bot.click(slot_of(bot, "lapis_lazuli"), 0, SHIFT)
    offers = log()
    # Without shelves the second and the third are sometimes too cheap to be offered.
    t.check("the offers", "offers 1 to 3", offers,
            offers and re.match("offers [1-3] for 1 diamond_sword, 0 shelves", offers[-1]))

    probe(f"station-on {bot.name} enchant cancel")
    bot.do("button", button=0)
    bot.sync()
    t.equal("cancelled", ("1 diamond_sword", "16 lapis_lazuli", {}), (
        *(text(item) for item in bot.window()["slots"][:2]), probe(f"station-enchantments {bot.name} 0")))
    lines = log()
    t.check("the event", "button 0, and the hint is among them", lines,
            lines and "1 diamond_sword, button 0" in lines[0] and lines[0].endswith("has it true"))

    probe(f"station-on {bot.name} enchant cost 40")
    bot.do("button", button=0)
    bot.sync()
    t.equal("the player can't pay", "16 lapis_lazuli", text(bot.window()["slots"][1]))

    probe(f"station-on {bot.name} enchant")
    probe(f"station-on {bot.name} offers offer 25")
    bot.click(0, 0, SHIFT)
    bot.click(slot_of(bot, "diamond_sword"), 0, SHIFT)
    log()
    probe(f"station-on {bot.name} enchant looting")
    bot.do("button", button=0)
    bot.sync()
    lines = log()
    t.check("the offer of the plugin", "needs 25, shows looting 3", lines,
            any("needs 25, shows looting 3" in line for line in lines))
    t.equal("the enchantment of the plugin", {"looting": 7}, probe(f"station-enchantments {bot.name} 0"))
    t.equal("the lapis is paid", "15 lapis_lazuli", text(bot.window()["slots"][1]))
    probe(f"station-on {bot.name} enchant")
    probe(f"station-on {bot.name} offers")
    probe(f"station-put {bot.name} 0 golden_axe 1")
    bot.sync()
    lines = log()
    t.check("offers for what a plugin puts in", "offers 1 to 3 for 1 golden_axe", lines,
            any(re.match("offers [1-3] for 1 golden_axe", line) for line in lines))
    bot.close()


@test(broken={"nothing burns": "the furnace is done"})
def station_furnace(t):
    """A plugin hears and changes how a furnace burns, cooks and pays."""
    bot = t.bot("Cook", op=True)
    probe = t.server.probe

    def furnace(at, fuel, **rules):
        name = place(at)
        probe(f"station-log {name}")
        for kind, rule in rules.items():
            probe(f"station-on {name} {kind} {rule}")
        t.console(f"setblock {' '.join(map(str, at))} minecraft:furnace",
                  f"item replace block {' '.join(map(str, at))} container.0 with minecraft:beef 2",
                  *([f"item replace block {' '.join(map(str, at))} container.1 with minecraft:{fuel} 3"] if fuel else []))
        return lambda: probe(f"slots block:world:{name}"), lambda: probe(f"station-log {name}")

    fuel = None if t.broken_by("nothing burns") else "coal"
    at = t.at(2, 0)
    slots, log = furnace(at, fuel, start="5")
    changed, changed_log = furnace(t.at(2, 1), "stick", start="5", burn="time 300", smelt="diamond 2")
    still, still_log = furnace(t.at(2, 2), "coal", start="5", smelt="cancel")
    cold, _ = furnace(t.at(3, 2), "coal", burn="cancel")
    time.sleep(2)
    t.equal("the furnace is done", {"1": "2 coal", "2": "2 cooked_beef"}, slots())
    t.equal("its events", [
        "burn 3 coal for 1600", "start 2 beef with minecraft:cooked_beef in 200",
        "smelt 2 beef to 1 cooked_beef with minecraft:cooked_beef",
        "start 1 beef with minecraft:cooked_beef in 200",
        "smelt 1 beef to 1 cooked_beef with minecraft:cooked_beef",
    ], log())
    t.equal("the plugin keeps the fuel and changes the result", {"1": "3 stick", "0": "1 beef", "2": "2 diamond"}, changed())
    t.equal("cancelled smelting", {"0": "2 beef", "1": "2 coal"}, still())
    t.equal("cancelled burning", {"0": "2 beef", "1": "3 coal"}, cold())

    probe(f"station-on {bot.name} extract 7")
    probe(f"station-log {bot.name}")
    t.console(f"gamemode survival {bot.name}")
    t.need(t.equal("the furnace opens", True, bot.open(*at) is not None))
    bot.click(2, 0, SHIFT)
    bot.close()
    t.equal("the items are taken", ([f"extract 2 cooked_beef at {place(at)}"], {"cooked_beef": 2}),
            (probe(f"station-log {bot.name}"), held(bot)))


@test(broken={"nothing is in it": "the stand is done"})
def station_brewing(t):
    """A plugin hears and changes what a brewing stand makes."""
    t.bot("Alchemist")  # keeps the chunk loaded
    probe = t.server.probe
    water = "{id:\"minecraft:potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:water\"}}"

    def stand(at, **rules):
        name = place(at)
        probe(f"station-log {name}")
        for kind, rule in rules.items():
            probe(f"station-on {name} {kind} {rule}")
        bottles = ",".join(f"{water},Slot:{slot}b}}" for slot in (0, 2))
        wart = "" if t.broken_by("nothing is in it") else ",{id:\"minecraft:nether_wart\",count:2,Slot:3b}"
        powder = ",{id:\"minecraft:blaze_powder\",count:4,Slot:4b}"
        t.console(f"setblock {' '.join(map(str, at))} minecraft:brewing_stand"
                  f"{{BrewTime:20s,Fuel:0b,Items:[{bottles}{wart}{powder}]}}")
        return lambda: probe(f"slots block:world:{name}"), lambda: probe(f"station-log {name}")

    slots, log = stand(t.at(2, 0))
    changed, _ = stand(t.at(2, 1), fuel="power 5", brew="diamond 1")
    still, _ = stand(t.at(2, 2), brew="cancel")
    time.sleep(2.5)
    t.equal("the stand is done", {"0": "1 potion", "2": "1 potion", "3": "1 nether_wart", "4": "3 blaze_powder"}, slots())
    t.equal("its events", ["fuel 4 blaze_powder for 20", "brew [1 potion, nothing, 1 potion] of 2 nether_wart, fuel 20"], log())
    t.equal("the plugin keeps the fuel and changes a bottle",
            {"0": "1 diamond", "2": "1 potion", "3": "1 nether_wart", "4": "4 blaze_powder"}, changed())
    t.equal("cancelled", "2 nether_wart", still().get("3"))


@test(broken={"nothing is in the chest": "the hopper moves everything"})
def station_hoppers(t):
    """A plugin hears, forbids and changes what hoppers and droppers move and pick up."""
    t.bot("Porter")  # keeps the chunk loaded
    probe = t.server.probe
    slots = lambda at: probe(f"slots block:world:{place(at)}")

    def item(at, slot, what):
        t.console(f"item replace block {' '.join(map(str, at))} container.{slot} with minecraft:{what}")

    def tower(dx, dz, what="stone 2", **rules):
        """A chest over a hopper over a chest. The rules are for the source of the event."""
        top, hopper, below = (t.at(dx, dz, dy) for dy in (2, 1, 0))
        for at, kind in ((below, "chest"), (hopper, "hopper"), (top, "chest")):
            probe(f"station-log {place(at)}")
            t.console(f"setblock {' '.join(map(str, at))} minecraft:{kind}")
        for at, rule in rules.items():
            probe(f"station-on {place({'top': top, 'hopper': hopper}[at])} move {rule}")
        if what:
            item(top, 0, what)
        return top, hopper, below

    first = tower(2, 0, None if t.broken_by("nothing is in the chest") else "stone 2")
    forbidden = tower(4, 0, top="cancel")
    kept = tower(6, 0, hopper="cancel")
    changed = tower(2, 4, top="diamond 3")
    gone = tower(4, 4, hopper="nothing")
    time.sleep(3)
    t.equal("the hopper moves everything", ({}, {}, {"0": "2 stone"}), tuple(map(slots, first)))
    t.equal("the events", (["move 1 stone from CHEST 27 to HOPPER 5, by HOPPER"] * 2, ["move 1 stone from HOPPER 5 to CHEST 27, by HOPPER"] * 2),
            tuple(probe(f"station-log {place(at)}") for at in first[:2]))
    t.equal("a cancelled pull", ({"0": "2 stone"}, {}, {}), tuple(map(slots, forbidden)))
    probe(f"station-log {place(forbidden[0])}")
    time.sleep(2)
    tries = len(probe(f"station-log {place(forbidden[0])}"))
    t.check("the hopper waits after it", "3 to 8 tries", tries, 3 <= tries <= 8)
    t.equal("a cancelled push", ({}, {"0": "2 stone"}, {}), tuple(map(slots, kept)))
    t.equal("something else for it", {"0": "6 diamond"}, slots(changed[2]))
    t.equal("nothing for it", ({}, {}, {}), tuple(map(slots, gone)))

    def drop(dx, dz, rule=""):
        x, y, z = at = t.at(dx, dz)
        t.console(f"setblock {x} {y} {z} minecraft:hopper")
        probe(f"station-on {place(at)} suck {rule}".strip())
        t.console(f'summon minecraft:item {x}.5 {y + 1} {z}.5 {{Item:{{id:"minecraft:stone",count:5}}}}')
        return at

    whole, refused, other = drop(8, 0), drop(8, 3, "cancel"), drop(8, 6, "diamond 2")
    time.sleep(2)
    t.equal("a dropped item", ({"0": "5 stone"}, ["suck 5 stone into HOPPER"]), (slots(whole), probe(f"station-log {place(whole)}")))
    t.equal("a cancelled one stays", {}, slots(refused))
    t.equal("the plugin changes it before", {"0": "2 diamond"}, slots(other))

    def dropper(dx, dz, rule=""):
        x, y, z = at = t.at(dx, dz)
        t.console(f"setblock {x} {y} {z} minecraft:dropper[facing=east]", f"setblock {x + 1} {y} {z} minecraft:barrel")
        probe(f"station-on {place(at)} move {rule}".strip())
        item(at, 0, "stone 3")
        t.console(f"setblock {x} {y} {z + 1} minecraft:redstone_block")
        time.sleep(0.5)
        return slots(at), slots((x + 1, y, z)), probe(f"station-log {place(at)}")

    said = "move 1 stone from DROPPER 9 to BARREL 27, by DROPPER"
    t.equal("a dropper", ({"0": "2 stone"}, {"0": "1 stone"}, [said]), dropper(-3, 0))
    t.equal("a cancelled dropper", ({"0": "3 stone"}, {}, [said]), dropper(-3, 3, "cancel"))

    x, y, z = t.at(-3, 6)
    t.console(f"setblock {x} {y} {z} minecraft:rail", f"setblock {x} {y + 1} {z} minecraft:chest",
              f"summon minecraft:hopper_minecart {x}.5 {y} {z}.5")
    probe("station-log cart")
    item((x, y + 1, z), 0, "stone 3")
    time.sleep(1.5)
    t.equal("a minecart takes it", ({}, ["move 1 stone from CHEST 27 to HOPPER 5, by HOPPER"] * 3),
            (slots((x, y + 1, z)), probe(f"station-log {place((x, y + 1, z))}")))
