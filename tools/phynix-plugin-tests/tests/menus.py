"""Menus of plugins: what a click says and does, and that no item is lost or doubled."""

import struct
import uuid
from collections import Counter

from testing import test

PICKUP, SHIFT, SWAP, CLONE, THROW, DRAG, DOUBLE = range(7)
LEFT, RIGHT = 0, 1
OUTSIDE = -999
MAIN = 27  # The first slot of the player in a window of three rows
HOTBAR = MAIN + 27


def text(item):
    return f"{item['count']} {item['id'].removeprefix('minecraft:')}" if item else None


def shown(slots):
    return {slot: text(item) for slot, item in enumerate(slots) if item}


def held(bot):
    """All items that the client has, with the cursor."""
    state = bot.state()
    slots = state["window"]["slots"] if state["window"] else state["inventory"]
    sums = Counter()
    for item in [*slots, state["cursor"]]:
        if item:
            sums[item["id"].removeprefix("minecraft:")] += item["count"]
    return dict(sums)


def total(t, inventory):
    """All items that the server has in an inventory."""
    sums = Counter()
    for stack in t.server.probe(f"slots {inventory}").values():
        count, name = stack.split()
        sums[name] += int(count)
    return dict(sums)


def drag(bot, slots, button=LEFT):
    bot.click(OUTSIDE, button << 2, DRAG)
    for slot in slots:
        bot.click(slot, button << 2 | 1, DRAG)
    bot.click(OUTSIDE, button << 2 | 2, DRAG)


def menu(t, bot, name, kind="27", title="Menu", **items):
    """Opens a menu of the plugin with these items, slot=(item, count)."""
    probe = t.server.probe
    probe(f"menu {name} {kind} {title}")
    for slot, (item, count) in items.items():
        probe(f"menu-set {name} {slot[1:]} {item} {count}")
    probe(f"menu-log {bot.name}")
    opened = probe(f"menu-open {bot.name} menu:{name}")
    bot.sync()
    return opened


@test(broken={"nobody clicks": "a click takes the item"})
def menu_clicks(t):
    """Every kind of click in a menu of a plugin."""
    bot = t.bot("Clicker", op=True)
    probe = t.server.probe
    name = f"clicks{t.number}"
    log = lambda: probe(f"menu-log {bot.name}")
    slots = lambda: probe(f"menu-slots {name}")
    t.equal("the view of the plugin", "CHEST 27 Menu", menu(t, bot, name, s0=("stone", 10), s13=("dirt", 5)))
    t.equal("the open event", ["open CHEST 27 Menu"], log())
    window = bot.window()
    t.need(t.check("the client has the window", "a window", window, window))
    t.equal("its title", "Menu", window["title"])
    t.equal("the client sees the items", {0: "10 stone", 13: "5 dirt"}, shown(window["slots"]))

    if not t.broken_by("nobody clicks"):
        bot.click(0)
    t.equal("a click takes the item", ({"13": "5 dirt"}, "10 stone"), (slots(), text(bot.state()["cursor"])))
    bot.click(1, RIGHT)
    drag(bot, [2, 3, 4])
    drag(bot, [5])
    bot.click(HOTBAR)
    bot.click(HOTBAR, 0, SHIFT)
    bot.click(13, 3, SWAP)
    bot.click(13, 40, SWAP)
    bot.click(2)
    bot.click(9, 0, DOUBLE)
    bot.click(OUTSIDE, RIGHT)
    bot.click(9)
    bot.click(9, 1, THROW)
    t.equal("what the events say", [
        "InventoryClick LEFT PICKUP_ALL CONTAINER raw 0 slot 0 in CHEST: 10 stone, cursor nothing",
        "InventoryClick RIGHT PLACE_ONE CONTAINER raw 1 slot 1 in CHEST: nothing, cursor 10 stone",
        "drag EVEN 9 stone to {2=3 stone, 3=3 stone, 4=3 stone}, cursor nothing",
        "InventoryClick SHIFT_LEFT NOTHING CONTAINER raw 54 slot 0 in PLAYER: nothing, cursor nothing",
        "InventoryClick NUMBER_KEY HOTBAR_SWAP CONTAINER raw 13 slot 13 in CHEST: 5 dirt, cursor nothing, key 3",
        "InventoryClick SWAP_OFFHAND NOTHING CONTAINER raw 13 slot 13 in CHEST: nothing, cursor nothing",
        "InventoryClick LEFT PICKUP_ALL CONTAINER raw 2 slot 2 in CHEST: 3 stone, cursor nothing",
        "InventoryClick DOUBLE_CLICK COLLECT_TO_CURSOR CONTAINER raw 9 slot 9 in CHEST: nothing, cursor 3 stone",
        "InventoryClick RIGHT DROP_ONE_CURSOR OUTSIDE raw -999 slot -999 in nothing: nothing, cursor 10 stone",
        "InventoryClick LEFT PLACE_ALL CONTAINER raw 9 slot 9 in CHEST: nothing, cursor 9 stone",
        "InventoryClick CONTROL_DROP DROP_ALL_SLOT CONTAINER raw 9 slot 9 in CHEST: 9 stone, cursor nothing",
    ], [line for line in log() if "raw 54 slot 0 in PLAYER: nothing, cursor nothing" not in line or "SHIFT" in line])
    t.equal("everything went where it belongs", ({}, {"dirt": 5}), (slots(), held(bot)))
    bot.close()
    t.equal("the close event", ["close CHEST 27 Menu PLAYER"], log())
    t.equal("nobody looks into the menu", [], probe(f"menu-viewers {name}"))


@test(broken={"the plugin cancels nothing": "a cancelled click"})
def menu_cancelled(t):
    """A plugin forbids clicks. Nothing may move, on the server and for the client."""
    bot = t.bot("Forbidden", op=True)
    probe = t.server.probe
    name = f"cancel{t.number}"
    t.console(f"give {bot.name} minecraft:bread 7")
    if not t.broken_by("the plugin cancels nothing"):
        probe(f"on {bot.name} click cancel")
        probe(f"on {bot.name} drag cancel")
    menu(t, bot, name, s0=("stone", 10), s1=("stone", 3))
    start = shown(bot.window()["slots"])
    t.equal("what is there", {0: "10 stone", 1: "3 stone", HOTBAR: "7 bread"}, start)
    for slot, button, mode in ((0, 0, PICKUP), (0, 1, PICKUP), (0, 0, SHIFT), (HOTBAR, 0, SHIFT), (0, 5, SWAP), (0, 0, SWAP),
                               (0, 40, SWAP), (0, 0, THROW), (0, 1, THROW), (HOTBAR, 0, PICKUP)):
        bot.click(slot, button, mode)
        t.equal("a cancelled click", (start, None), (shown(bot.window()["slots"]), text(bot.state()["cursor"])))
    probe(f"on {bot.name} click")
    bot.click(0)
    drag(bot, [5, 6])
    t.equal("a cancelled drag", ("10 stone", {1: "3 stone", HOTBAR: "7 bread"}),
            (text(bot.state()["cursor"]), shown(bot.window()["slots"])))
    drag(bot, [5])
    t.equal("a drag over one slot is a click", ({"1": "3 stone", "5": "10 stone"}, None),
            (probe(f"menu-slots {name}"), text(bot.state()["cursor"])))
    probe(f"on {bot.name} drag")
    bot.close()
    t.equal("only the own items", {"bread": 7}, held(bot))


@test(broken={"the plugin changes nothing": "a changed item is what the player gets"})
def menu_changed(t):
    """A plugin changes the items of a click while it happens."""
    bot = t.bot("Changer", op=True)
    probe = t.server.probe
    name = f"change{t.number}"
    menu(t, bot, name, s0=("stone", 10), s1=("stone", 3))
    if not t.broken_by("the plugin changes nothing"):
        probe(f"on {bot.name} click current gold_ingot 4")
    bot.click(0)
    t.equal("a changed item is what the player gets", ("4 gold_ingot", {"1": "3 stone"}),
            (text(bot.state()["cursor"]), probe(f"menu-slots {name}")))
    probe(f"on {bot.name} click cursor emerald 2")
    bot.click(5)
    t.equal("a changed cursor is what is put down", (None, {"1": "3 stone", "5": "2 emerald"}),
            (text(bot.state()["cursor"]), probe(f"menu-slots {name}")))
    probe(f"on {bot.name} click")
    bot.click(1)
    probe(f"on {bot.name} drag cursor apple 1")
    drag(bot, [7, 8], RIGHT)
    t.equal("a changed cursor of a drag", ("1 apple", {"5": "2 emerald", "7": "1 stone", "8": "1 stone"}),
            (text(bot.state()["cursor"]), probe(f"menu-slots {name}")))
    probe(f"on {bot.name} drag")
    t.equal("the plugin puts something on the cursor", "6 bread", probe(f"view-cursor {bot.name} bread 6"))
    bot.sync()
    t.equal("the client has it there", "6 bread", text(bot.state()["cursor"]))
    t.equal("the view of the plugin", "CHEST 27 Menu, cursor 6 bread", probe(f"view {bot.name}"))
    bot.close()
    t.equal("it comes back when the menu closes", {"bread": 6}, held(bot))


@test(broken={"the plugin does nothing": "a click that closes the menu"})
def menu_closed_in_event(t):
    """A plugin closes or opens menus while the player clicks, and in the other events."""
    bot = t.bot("Closer", op=True)
    probe = t.server.probe
    first, second = f"first{t.number}", f"second{t.number}"
    log = lambda: probe(f"menu-log {bot.name}")
    probe(f"menu {second} 9 Second")
    probe(f"menu-set {second} 0 dirt 4")
    t.console(f"give {bot.name} minecraft:bread 7")

    menu(t, bot, first, s0=("stone", 10))
    if not t.broken_by("the plugin does nothing"):
        probe(f"on {bot.name} click close")
    log()
    bot.click(0)
    t.equal("a click that closes the menu", (None, {"bread": 7}, {"0": "10 stone"}),
            (bot.window(), held(bot), probe(f"menu-slots {first}")))
    t.equal("its events", [
        "InventoryClick LEFT PICKUP_ALL CONTAINER raw 0 slot 0 in CHEST: 10 stone, cursor nothing",
        "close CHEST 27 Menu PLUGIN",
    ], log())

    menu(t, bot, first, s0=("stone", 10))
    bot.do("click", slot=HOTBAR, button=0, mode=PICKUP)
    probe(f"on {bot.name} click open {second}")
    menu(t, bot, first, s0=("stone", 10))
    log()
    bot.click(0)
    window = bot.window()
    t.equal("a click that opens another menu", ("Second", {0: "4 dirt", 9 + 27: "7 bread"}, None),
            (window and window["title"], shown(window["slots"]) if window else None, text(bot.state()["cursor"])))
    t.equal("nothing left the first menu", {"0": "10 stone"}, probe(f"menu-slots {first}"))
    t.equal("the events in order", [
        "InventoryClick LEFT PICKUP_ALL CONTAINER raw 0 slot 0 in CHEST: 10 stone, cursor nothing",
        "close CHEST 27 Menu OPEN_NEW",
        "open CHEST 9 Second",
    ], log())
    probe(f"on {bot.name} click")
    bot.click(36)
    t.equal("the cursor before the close", "7 bread", text(bot.state()["cursor"]))
    log()
    t.equal("the plugin closes it", "CRAFTING 5 Crafting", probe(f"menu-close {bot.name}"))
    bot.sync()
    t.equal("the client closes too", None, bot.window())
    t.equal("the cursor comes back", {"bread": 7}, held(bot))

    probe(f"on {bot.name} open cancel")
    t.equal("a cancelled open event", "no view", menu(t, bot, first, s0=("stone", 10)))
    t.equal("no window", None, bot.window())
    t.equal("nobody looks", [], probe(f"menu-viewers {first}"))
    probe(f"on {bot.name} open title Other title")
    menu(t, bot, first, s0=("stone", 10))
    t.equal("a title of the open event", "Other title", (bot.window() or {}).get("title"))
    probe(f"on {bot.name} open")
    probe(f"on {bot.name} close fill {first} 3 gold_ingot 1")
    bot.click(0)
    bot.close()
    t.equal("the plugin fills the menu as it closes", {"3": "1 gold_ingot"}, probe(f"menu-slots {first}"))
    t.equal("the player keeps the cursor", {"bread": 7, "stone": 10}, held(bot))
    probe(f"on {bot.name} close")


@test(broken={"nobody opens it": "the other player's items"})
def menu_invsee(t):
    """One player looks into the inventory of another one."""
    owner, guard = t.bot("Owner", op=True), t.bot("Guard", at=t.at(3, 3), op=True)
    probe = t.server.probe
    t.console(f"give {owner.name} minecraft:stone 10", f"give {owner.name} minecraft:dirt 5")
    if t.broken_by("nobody opens it"):
        return t.equal("the other player's items", 1, 0)
    probe(f"menu-open {guard.name} player:{owner.name}")
    guard.sync()
    window = t.need(t.check("a window", "a window", w := guard.window(), w)) or w
    t.equal("the other player's items", {0: "10 stone", 1: "5 dirt"}, shown(window["slots"][:36]))
    guard.click(0, 0, SHIFT)
    guard.click(1)
    guard.click(20)
    owner.sync()
    t.equal("the owner sees it", ({"dirt": 5}, "5 dirt"), (held(owner), text(owner.state()["inventory"][20])))
    t.equal("the guard has it", {"stone": 10}, dict(Counter(held(guard)) - Counter({"dirt": 5})))
    guard.click(20)
    owner.leave()
    guard.sync()
    t.ticks(guard)
    t.equal("the window goes with the owner", None, guard.window())
    t.equal("the cursor stays with the guard", {"stone": 10, "dirt": 5}, held(guard))

    if t.server.is_paper:
        return None  # It doubles items here
    probe(f"menu-open {guard.name} player:{guard.name}")
    guard.sync()
    for slot in (0, 1, 36 + 27, 36 + 28, 0, 1):
        guard.click(slot, 0, SHIFT)
    guard.close()
    t.equal("nobody doubles their own items", {"stone": 10, "dirt": 5}, total(t, f"player:{guard.name}"))
    t.equal("the client agrees", {"stone": 10, "dirt": 5}, held(guard))


@test(broken={"nobody cancels": "a cancelled click"})
def menu_mount(t):
    """The bags of a donkey that a player rides: plugins hear of each click and can forbid it."""
    bot = t.bot("Rider", op=True)
    probe = t.server.probe
    log = lambda: probe(f"menu-log {bot.name}")
    x, y, z = t.at(2)
    donkey = uuid.uuid4()
    number = [part - (part >> 31 << 32) for part in struct.unpack(">4I", donkey.bytes)]
    t.console(f"summon minecraft:donkey {x} {y} {z} {{Tame:1b,ChestedHorse:1b,NoAI:1b,UUID:[I;{','.join(map(str, number))}],"
              "Items:[{Slot:0b,id:'minecraft:stone',count:10},{Slot:1b,id:'minecraft:dirt',count:5}],"
              "equipment:{saddle:{id:'minecraft:saddle',count:1}}}")
    bags = f"entity:{donkey}"
    t.console(f"ride {bot.name} mount {donkey}")
    bot.sync()
    log()

    probe(f"on {bot.name} open cancel")
    bot.do("open_mount")
    bot.sync()
    t.equal("a plugin forbids it", None, bot.window())
    probe(f"on {bot.name} open")
    log()
    bot.do("open_mount")
    bot.sync()
    window = t.need(t.check("a window", "a window", w := bot.window(), w)) or w
    t.equal("the bags", {0: "1 saddle", 2: "10 stone", 3: "5 dirt"}, shown(window["slots"][:17]))
    t.equal("the open event", ["open CHEST 17 Donkey"], log())

    if not t.broken_by("nobody cancels"):
        probe(f"on {bot.name} click cancel")
    bot.click(2)
    bot.click(2, 0, SHIFT)
    t.equal("a cancelled click", ({"saddle": 1, "stone": 10, "dirt": 5}, None),
            (held(bot), text(bot.state()["cursor"])))
    log()
    probe(f"on {bot.name} click rename Bags")
    bot.click(2)
    t.equal("a plugin renames it in the event", ("10 stone", {"dirt": 5, "saddle": 1}),
            (text(bot.state()["cursor"]), total(t, bags)))
    probe(f"on {bot.name} click")
    bot.click(4)
    t.equal("the click events", [
        "InventoryClick LEFT PICKUP_ALL CONTAINER raw 2 slot 2 in CHEST: 10 stone, cursor nothing",
        "InventoryClick LEFT PLACE_ALL CONTAINER raw 4 slot 4 in CHEST: nothing, cursor 10 stone",
    ], log())
    probe(f"view-slot {bot.name} 3 emerald 7")
    bot.sync()
    t.equal("the plugin puts something in", "7 emerald", text(bot.window()["slots"][3]))
    bot.click(4)
    drag(bot, [5, 6])
    t.equal("the drag event", ["drag EVEN 10 stone to {5=5 stone, 6=5 stone}, cursor nothing"], log()[-1:])
    bot.click(5, 0, SHIFT)
    t.equal("nothing is lost", ({"stone": 5}, {"saddle": 1, "emerald": 7, "stone": 5}),
            (total(t, f"player:{bot.name}"), total(t, bags)))
    log()
    t.console(f"kill {donkey}")
    t.ticks(bot)
    t.equal("the window goes with the donkey", None, bot.window())
    t.like("the close event", "close CHEST 17 .*CANT_USE", " ".join(log()))


@test(broken={"nobody puts anything in": "the result of the crafting table"})
def menu_tables(t):
    """Crafting table and anvil that a plugin opens."""
    bot = t.bot("Smith", op=True)
    probe = t.server.probe
    log = lambda: probe(f"menu-log {bot.name}")
    t.console(f"give {bot.name} minecraft:oak_log 2", f"give {bot.name} minecraft:iron_sword 1")
    log()
    t.equal("a crafting table", "WORKBENCH 10 Crafting", probe(f"table {bot.name} workbench"))
    bot.sync()
    if not t.broken_by("nobody puts anything in"):
        bot.click(37)
        bot.click(1)
    t.equal("the result of the crafting table", {0: "4 oak_planks", 1: "2 oak_log", 38: "1 iron_sword"},
            shown(bot.window()["slots"]))
    t.equal("the plugin sees the grid and the result", ["2 oak_log", "4 oak_planks"],
            [probe(f"view-slot {bot.name} {slot}") for slot in (1, 0)])
    log()
    bot.click(0)
    t.equal("the craft event",
            ["CraftItem LEFT PICKUP_ALL RESULT raw 0 slot 0 in WORKBENCH: 4 oak_planks, cursor nothing"], log())
    t.equal("one log is used", (1, "4 oak_planks"),
            (held(bot).get("oak_log"), text(bot.state()["cursor"])))
    probe(f"on {bot.name} click cancel")
    bot.click(0)
    probe(f"on {bot.name} click")
    t.equal("a cancelled craft", ("4 oak_planks", "1 oak_log"),
            (text(bot.state()["cursor"]), text(bot.window()["slots"][1])))
    t.equal("the plugin fills the grid", "3 oak_log", probe(f"view-slot {bot.name} 1 oak_log 3"))
    bot.sync()
    t.equal("the client sees it", ["4 oak_planks", "3 oak_log"], [text(bot.window()["slots"][slot]) for slot in (0, 1)])
    bot.close()
    t.equal("the grid comes back", {"oak_log": 3, "oak_planks": 4, "iron_sword": 1}, held(bot))

    t.equal("an anvil", "ANVIL 3 Repair & Name", probe(f"table {bot.name} anvil"))
    bot.sync()
    sword = next(slot for slot, item in shown(bot.window()["slots"]).items() if "sword" in item)
    bot.click(sword, 0, SHIFT)
    t.equal("the plugin sees the sword", "1 iron_sword", probe(f"view-slot {bot.name} 0"))
    probe(f"menu-close {bot.name}")
    bot.sync()
    t.equal("the sword comes back", {"oak_log": 3, "oak_planks": 4, "iron_sword": 1}, held(bot))
