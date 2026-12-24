"""Items and worlds: nothing is lost, nothing doubled. The items carry numbers, each number is counted."""

import random
import re
import shutil
import threading
import time
from dataclasses import dataclass, field

from bots import SHIFT_CLICK, SWAP, BotError, add_marks, count_marks, mark_of
from testing import MARK, test

CHEST_SLOTS = 27
SHARE = 128  # Marked items in each chest and in each bot at the start
APART = 2000  # Blocks between two bots that are in regions of their own
SPACING = 1000  # Blocks between the pairs, too far to share a region
MOVED_CLICKS = 0.9
JOINED_REGIONS = 20
CLICKED_TELEPORTS = 40


def wait_for(find, seconds):
    deadline = time.monotonic() + seconds
    while not (found := find()) and time.monotonic() < deadline:
        time.sleep(0.2)
    return found


@dataclass
class Counter:
    clicks: int = 0
    moved: int = 0
    done: dict = field(default_factory=dict)
    errors: list = field(default_factory=list)


class Trader:
    """A bot with a chest that moves marked items all the time."""

    def __init__(self, traffic, number, place):
        self.traffic, self.place, self.mark = traffic, place, number + 1
        t = traffic.t
        self.bot = t.bot(f"Trade{chr(ord('A') + number)}", at=place, op=True)
        x, y, z = place
        self.chest = (x + 1, y, z)
        t.chest(self.chest, mark=self.mark, count=SHARE)
        t.give(self.bot, self.mark, SHARE)
        self.counter = Counter()
        self.random = random.Random(number)
        self.where = self.chest

    def loop(self, stop):
        jobs = [self.trade, self.trade, self.trade, self.swap, self.drop]
        if self.traffic.windows:
            jobs.append(self.plugin_window)
        if self.traffic.invsee:
            jobs.append(self.look_into_partner)
        while not stop.is_set():
            job = self.random.choice(jobs)
            try:
                job()
                self.counter.done[job.__name__] = self.counter.done.get(job.__name__, 0) + 1
            except BotError as error:
                if stop.is_set():
                    return
                kicked = [] if self.bot.online() else self.bot.since(0, "disconnected")
                self.counter.errors.append(f"{job.__name__}: {kicked[-1]['text'] if kicked else error}")
                if not self.bot.online():
                    return

    def click(self, slots, **how):
        """Clicks on one of the slots. It counts when the window is the same afterwards."""
        before = self.bot.window()
        full = [slot for slot in slots if before and slot < len(before["slots"]) and mark_of(before["slots"][slot])]
        if not full:
            return False
        slot = self.random.choice(full)
        self.bot.click(slot, **how)
        after = self.bot.window()
        if after is not None and after["id"] == before["id"]:
            self.counter.clicks += 1
            self.counter.moved += after["slots"][slot] != before["slots"][slot]
        return True

    def trade(self):
        """Between the chest and the pockets, in both directions."""
        if self.bot.open(*self.where, seconds=3) is None:
            return
        for _ in range(4):
            from_chest = self.random.random() < 0.5
            slots = range(CHEST_SLOTS) if from_chest else range(CHEST_SLOTS, CHEST_SLOTS + 36)
            self.click(slots, mode=SHIFT_CLICK)
        self.bot.close()

    def swap(self):
        """With the number keys."""
        window = self.bot.open(*self.where, seconds=3)
        if window is None:
            return
        empty = [n for n, item in enumerate(window["slots"][-9:]) if item is None]
        if empty:
            self.click(range(CHEST_SLOTS), mode=SWAP, button=empty[0])
        self.bot.close()

    def drop(self):
        """Throws a stack at its own feet and picks it up again."""
        hotbar = self.bot.state()["inventory"][36:45]
        full = [slot for slot, item in enumerate(hotbar) if mark_of(item)]
        if not full:
            return
        self.bot.do("look", yaw=0, pitch=90)
        self.bot.hold(full[0])
        self.bot.do("drop", all=self.random.random() < 0.5)
        self.bot.sync()
        self.traffic.wait_ground(self.bot)

    def plugin_window(self):
        """A window of a plugin gives everything back when it closes."""
        since = self.bot.mark()
        self.traffic.t.server.probe_start(f"window {self.bot.name} Trade")
        if self.bot.wait("window_opened", since=since, seconds=3) is None:
            return
        self.click(range(CHEST_SLOTS, CHEST_SLOTS + 36), mode=SHIFT_CLICK)
        self.click(range(CHEST_SLOTS, CHEST_SLOTS + 36), mode=SHIFT_CLICK)
        if self.random.random() < 0.5:
            self.click(range(CHEST_SLOTS), mode=SHIFT_CLICK)
        self.bot.close()

    def look_into_partner(self):
        """Takes from the other bot of the pair, who may be in another region."""
        partner = self.traffic.partner(self)
        since = self.bot.mark()
        self.bot.command(f"invsee {partner.bot.name}")
        if self.bot.wait("window_opened", since=since, seconds=3) is None:
            return
        self.click(range(36), mode=SHIFT_CLICK)
        self.bot.close()


class Traffic:
    """Pairs of traders. Each pair is together for a while and then in two regions again."""

    def __init__(self, t, invsee=False, windows=True):
        self.t = t
        self.invsee = invsee
        self.windows = windows
        t.console("difficulty peaceful")  # Slimes kill bots in the flat world.
        players = t.options.players
        places = [(t.x + pair * SPACING, t.y, t.z + side * APART) for pair in range(players // 2) for side in (0, 1)]
        self.traders = [Trader(self, number, place) for number, place in enumerate(places)]
        self.whole = {trader.mark: 2 * SHARE for trader in self.traders}
        self.stop = threading.Event()
        self.regions = []
        self.threads = []

    def partner(self, trader):
        return self.traders[(trader.mark - 1) ^ 1]

    def wait_ground(self, bot, seconds=8):
        """Until no item lies around that the bot could pick up."""

        def clean():
            x, y, z = bot.position()
            near = [e["position"] for e in bot.entities("item")
                    if abs(e["position"][0] - x) < 6 and abs(e["position"][2] - z) < 6 and e["position"][1] > y - 2]
            if near:
                bot.do("walk", to=[near[0][0], near[0][2]])
            return not near

        wait_for(clean, seconds)

    def start(self, travel=True):
        jobs = [(trader.loop, (self.stop,)) for trader in self.traders]
        if travel:
            jobs += [(self.travel, ()), (self.watch_regions, ())]
        self.threads = [threading.Thread(target=job, args=arguments, daemon=True) for job, arguments in jobs]
        for thread in self.threads:
            thread.start()

    def travel(self):
        """The second bot of a pair goes to the first and back, window open or not."""
        together = False
        while not self.stop.wait(20):
            together = not together
            for first, second in zip(self.traders[::2], self.traders[1::2]):
                if self.stop.wait(0.5):
                    return
                x, y, z = first.place if together else second.place
                second.where = first.chest if together else second.chest
                self.t.server.process.send(self.t.server.vanilla(f"tp {second.bot.name} {x + 0.5} {y} {z + 1.5}"))

    def watch_regions(self):
        # EssentialsX has a /tps of its own. The other name is only there with Java plugins.
        tps = "phynix:tps" if self.t.server.prefix else "tps"
        while not self.t.server.is_paper and not self.stop.wait(1):
            line = self.t.server.ask(tps, r"Regions: \d+", 5)
            if found := re.search(r"Regions: (\d+)", line):
                self.regions.append(int(found[1]))

    def joined_and_split(self):
        """How often regions have merged and split at least, seen from their number each second."""
        steps = [b - a for a, b in zip(self.regions, self.regions[1:])]
        return sum(-step for step in steps if step < 0), sum(step for step in steps if step > 0)

    def end(self):
        self.stop.set()
        for thread in self.threads:
            thread.join(60)

    def collect(self):
        """Everybody closes the window and picks up what lies around. Who was kicked comes back."""
        for trader in self.traders:
            if not trader.bot.online():
                self.t.rejoin(trader.bot)
            trader.bot.close()
            self.t.put(trader.bot, trader.place)
        for trader in self.traders:
            self.wait_ground(trader.bot, 15)

    def count(self):
        """All marked items as a client sees them: in the pockets, the chests and on the ground."""
        t, parts = self.t, []
        for trader in self.traders:
            t.put(trader.bot, trader.place)
            window = trader.bot.open(*trader.chest, seconds=20)
            if window is None:
                raise BotError(f"{trader.bot.name} can't open {trader.bot.block(*trader.chest)} at {trader.chest}")
            parts.append(count_marks(window["slots"][:CHEST_SLOTS]))
            trader.bot.close()
            parts.append(trader.bot.marks())
        for line in t.console("execute as @e[type=minecraft:item] run data get entity @s Item"):
            if mark := re.search(r'probe:mark"?: (\d+)', line):
                amount = re.search(r"count: (\d+)", line)
                parts.append({int(mark[1]): int(amount[1]) if amount else 1})
        return dict(sorted(add_marks(*parts).items()))

    def rejoin(self):
        for trader in self.traders:
            self.t.rejoin(trader.bot)


def difference(whole, found):
    """Lost and doubled items by their number."""
    marks = sorted(set(whole) | set(found))
    return {mark: found.get(mark, 0) - whole.get(mark, 0) for mark in marks if found.get(mark, 0) != whole.get(mark, 0)}


def check_traffic(t, traffic, release):
    clicks = sum(trader.counter.clicks for trader in traffic.traders)
    moved = sum(trader.counter.moved for trader in traffic.traders)
    kinds = add_marks(*(trader.counter.done for trader in traffic.traders))
    errors = [error for trader in traffic.traders for error in trader.counter.errors]
    jobs = {"trade", "swap", "drop", "plugin_window"} | ({"look_into_partner"} if traffic.invsee else set())
    t.check("every kind of work was done", sorted(jobs), kinds, set(kinds) == jobs)
    t.check("the clicks have moved something", f"90 % of at least {20 * len(traffic.traders)}", f"{moved} of {clicks}",
            clicks >= 20 * len(traffic.traders) and moved >= MOVED_CLICKS * clicks)
    t.equal("no bot had an error", [], errors[:5])
    if not t.server.is_paper and not t.options.whole_world:
        joined, split = traffic.joined_and_split()
        wanted = JOINED_REGIONS if release else 2
        t.check("regions have merged and split", f"at least {wanted} times", [joined, split], min(joined, split) >= wanted)


def count_items(t, invsee=False):
    traffic = Traffic(t, invsee)
    t.need(t.equal("the count works", traffic.whole, traffic.count()))
    if t.broken_by("the clicks don't arrive"):
        for trader in traffic.traders:
            trader.bot.click = lambda slot, bot=trader.bot, **_: bot.sync()
    traffic.start()
    time.sleep(60 * (0.7 if t.broken else t.options.minutes))
    traffic.end()
    traffic.collect()
    first = traffic.traders[0]
    if t.broken_by("one item disappears"):
        # The bot still carries as many, but one of them has no number.
        t.console(f"clear {first.bot.name} minecraft:stone 1", f"give {first.bot.name} minecraft:stone")
    if t.broken_by("one item is doubled"):
        t.give(first.bot, first.mark, 1)
    t.equal("the sum of the items is the same", {}, difference(traffic.whole, traffic.count()))
    for trader in traffic.traders:
        trader.bot.leave()
    traffic.rejoin()
    t.equal("and after a new login too", {}, difference(traffic.whole, traffic.count()))
    check_traffic(t, traffic, t.options.minutes >= 20)
    bots = [trader.bot for trader in traffic.traders]
    t.equal("every region ticks", t.ticking(*bots), t.ticks(*bots))


@test(
    alone=True,
    broken={
        "one item disappears": "the sum of the items is the same",
        "one item is doubled": "the sum of the items is the same",
        "the clicks don't arrive": "the clicks have moved something",
    },
)
def items_count(t):
    """Bots trade between chests, plugin windows and the ground while regions merge and split."""
    count_items(t)


@test(plugins=["EssentialsX"], alone=True, broken={"one item is doubled": "the sum of the items is the same"})
def items_count_invsee(t):
    """The same with /invsee between two regions."""
    count_items(t, invsee=True)


@test(plugins=None, broken={"one item is doubled": "nothing is lost or doubled"})
def items_teleport_click(t):
    """A click into a chest reaches the server while the player is teleported to another region."""
    bot, chest = t.bot("Mover", at=t.far()), t.far(1, 0)
    t.chest(chest, mark=1, count=SHARE)
    t.give(bot, 2, SHARE)
    chance, (x, y, z) = random.Random(1), t.at()

    def look():
        window = bot.open(*chest, seconds=20)
        t.need(window is not None or t.check("the chest opens", True, False, False))
        bot.close()
        return add_marks(count_marks(window["slots"][:CHEST_SLOTS]), bot.marks())

    whole, moved = look(), 0
    for number in range(CLICKED_TELEPORTS):
        slots, since = bot.open(*chest, seconds=20)["slots"], bot.mark()
        from_chest = number % 2 == 0
        full = [slot for slot, item in enumerate(slots) if item and (slot < CHEST_SLOTS) == from_chest]
        t.server.process.send(t.server.vanilla(f"tp {bot.name} {x}.5 {y} {z}.5"))
        time.sleep(chance.random() * 0.08)
        if full:
            bot.do("click", slot=chance.choice(full), button=0, mode=SHIFT_CLICK)
        t.need(t.server.running() and bot.wait("teleport", since=since) is not None)
        window = bot.window()  # It can close at any moment.
        moved += window is None or window["slots"] != slots
        bot.close()
        t.put(bot, t.far())
    if t.broken_by("one item is doubled"):
        t.give(bot, 1, 1)
    bot.leave()
    t.rejoin(bot)
    t.put(bot, t.far())
    t.at_least("clicks arrived", CLICKED_TELEPORTS // 4, moved)
    t.equal("nothing is lost or doubled", {}, difference(whole, look()))


BEFORE = {"the players are from before": "the sum of the items is the same"}


def stop_in_traffic(t, how):
    """The server is stopped during the traffic. After the restart the sum is exactly the same."""
    # What lies in the window of a plugin is gone, because plugins stop before the players leave.
    traffic = Traffic(t, windows=False)
    traffic.start(travel=False)  # What a teleport loses is not the stop's fault.
    time.sleep(25)
    seconds = t.server.stop(how, 60)
    traffic.end()
    t.at_most("the server has ended", 60, seconds and round(seconds, 1), " s")
    saved = "All dimensions are saved" if t.server.is_paper else "Completed save!"
    t.equal("and it has saved", True, any(saved in line for line in t.server.said(0)))
    if t.broken_by("the players are from before"):
        for file in t.server.directory.glob("world/players/data/*"):
            file.unlink()
    t.need(t.equal("the server starts again", True, t.server.start()))
    traffic.rejoin()
    for trader in traffic.traders:
        # Who has traveled away may have left an item at home.
        t.put(trader.bot, trader.place)
        time.sleep(1)
        traffic.wait_ground(trader.bot, 5)
    t.equal("the sum of the items is the same", {}, difference(traffic.whole, traffic.count()))
    t.at_least("items were moving", 5 * len(traffic.traders), sum(x.counter.moved for x in traffic.traders))
    t.equal("nothing bad in the log after the restart", [], t.server.bad_lines()[:3])


@test(alone=True, broken=BEFORE)
def stop_command(t):
    """/stop in the console during the traffic."""
    stop_in_traffic(t, "stop")


@test(alone=True, broken=BEFORE)
def stop_sigterm(t):
    """SIGTERM during the traffic, as a service or a container is stopped."""
    stop_in_traffic(t, "SIGTERM")


@test(alone=True, tty=True, only="phynix", broken=BEFORE)
def stop_panel(t):
    """`stop` typed into a terminal during the traffic, as a panel does it."""
    stop_in_traffic(t, "stop")


class Places:
    """Bots with 64 marked items each, who put them into different places."""

    def __init__(self, t, names):
        self.t = t
        self.bots = {name: t.bot(name.capitalize(), at=t.at(40 * n), op=True) for n, name in enumerate(names)}
        self.at = {name: t.at(40 * n) for n, name in enumerate(names)}
        self.marks = {name: n + 1 for n, name in enumerate(names)}
        for name, bot in self.bots.items():
            t.give(bot, self.marks[name], 64)

    def open(self, name, block):
        x, y, z = self.at[name]
        self.t.console(f"setblock {x + 1} {y} {z} minecraft:{block}")
        self.bots[name].sync()
        self.t.need(self.t.check(f"{name}: a window opens", "a window", None, self.bots[name].open(x + 1, y, z)))

    def click(self, name, **how):
        """Clicks on the stack of the bot."""
        bot = self.bots[name]
        slots = (bot.window() or {"slots": bot.state()["inventory"]})["slots"]
        bot.click(next(slot for slot, item in enumerate(slots) if mark_of(item)), **how)

    def kill(self, name, by_plugin=False):
        since = self.bots[name].mark()
        if by_plugin:
            self.t.server.probe_start(f"condition {self.bots[name].name} 20 0")
        else:
            self.t.console(f"kill {self.bots[name].name}")
        self.bots[name].wait("death", since=since)

    def lying(self, name):
        """What lies on the ground or in a minecart at the place."""
        x, y, z = self.at[name]
        near = f"execute positioned {x} {y} {z} as @e[distance=..8,type=minecraft"
        lines = self.t.console(f"{near}:item] run data get entity @s Item", f"{near}:chest_minecart] run data get entity @s Items")
        stacks = [(re.search(r'probe:mark"?: (\d+)', line), re.search(r"count: (\d+)", line)) for line in lines]
        return add_marks(*({int(mark[1]): int(count[1]) if count else 1} for mark, count in stacks if mark))

    def count(self, containers=()):
        """The items of each bot: in the pockets, the container of the place and on the ground."""
        t, found = self.t, {}
        for name, bot in self.bots.items():
            if bot.state()["health"] <= 0:
                since = bot.mark()
                bot.do("respawn")
                bot.wait("respawn", since=since)
                time.sleep(1)
            t.put(bot, self.at[name])
            time.sleep(1)
            x, y, z = self.at[name]
            parts = [bot.marks()]
            if name in containers:
                window = bot.open(x + 1, y, z, seconds=20)
                parts.append(count_marks(window["slots"][:CHEST_SLOTS]) if window else {})
                bot.close()
            parts.append(self.lying(name))
            found[name] = add_marks(*parts).get(self.marks[name], 0)
        return found


@test(alone=True, broken={"one item disappears": "every item is where it was or on the ground"})
def stop_places(t):
    """/stop while items are in every place that a player can put them."""
    containers = ("chest", "shulker", "ender")
    t.console("difficulty peaceful")  # Slimes kill bots in the flat world.
    places = Places(t, [*containers, "minecart", "cursor", "grid", "table", "ground", "offhand", "pockets", "dead"])
    for name, block in zip(containers, ("chest", "shulker_box", "ender_chest")):
        places.open(name, block)
        places.click(name, mode=SHIFT_CLICK)
    x, y, z = places.at["minecart"]
    data = f'{{Items:[{{Slot:3b,id:"minecraft:stone",count:64,components:{MARK % places.marks["minecart"]}}}]}}'
    t.console(f"clear {places.bots['minecart'].name}", f"summon minecraft:chest_minecart {x + 1} {y} {z} {data}")
    places.open("cursor", "chest")
    places.click("cursor")
    places.click("grid")
    places.bots["grid"].click(1)
    places.open("table", "crafting_table")
    places.click("table")
    places.bots["table"].click(1)
    places.bots["ground"].do("drop", all=True)
    places.click("offhand", mode=SWAP, button=40)
    if t.broken_by("one item disappears"):
        t.console(f"clear {places.bots['pockets'].name} minecraft:stone 1")
    places.kill("dead")
    t.need(t.equal("the server has ended", True, t.server.stop("stop", 60) is not None))
    t.need(t.equal("the server starts again", True, t.server.start()))
    for bot in places.bots.values():
        t.rejoin(bot)
    t.equal("every item is where it was or on the ground", dict.fromkeys(places.bots, 64), places.count(containers))


@test(broken={"nobody dies": "the items are on the ground"})
def death_places(t):
    """Who dies with an open window drops what was on the cursor and in a grid, once."""
    places = Places(t, ["chest", "table", "plugin", "menu", "grid"])
    places.open("chest", "chest")
    places.click("chest")
    for name in ("table", "plugin"):
        places.open(name, "crafting_table")
        places.click(name)
        places.bots[name].click(1, 1)
    since = places.bots["menu"].mark()
    t.server.probe_start(f"window {places.bots['menu'].name} Trade")
    places.bots["menu"].wait("window_opened", since=since)
    places.click("menu", mode=SHIFT_CLICK)
    places.click("grid")
    places.bots["grid"].click(1)
    if not t.broken_by("nobody dies"):
        for name in places.bots:
            places.kill(name, by_plugin=name == "plugin")
    # The own grid stays full until the respawn. The other server deletes what a plugin gives back too late.
    names = ["chest", "table", "plugin"] if t.server.is_paper else ["chest", "table", "plugin", "menu"]
    t.equal("the items are on the ground", dict.fromkeys(names, 64),
            {name: places.lying(name).get(places.marks[name], 0) for name in names})
    names.append("grid")
    found = places.count()
    t.equal("nothing is lost or doubled after the respawn", dict.fromkeys(names, 64), {name: found[name] for name in names})


@test(plugins=["LuckPerms"], alone=True, broken={"nothing is set": "LuckPerms has its data after the stop"})
def stop_plugin_data(t):
    """What LuckPerms was told just before /stop and SIGTERM is there after the restart. Homes: essentials_home."""
    bot = t.bot("Keep")
    give = r"\[LP\].*Set"
    t.server.ask(f"lp user {bot.name} permission set phynix.works true", give)
    t.equal("LuckPerms gives permissions", True, t.server.probe(f"permission {bot.name} phynix.works"))
    for how in ("stop", "SIGTERM"):
        node = f"phynix.{how.lower()}"
        if not t.broken_by("nothing is set"):
            t.server.ask(f"lp user {bot.name} permission set {node} true", give)
        time.sleep(1)  # LuckPerms answers before it has written it down.
        t.need(t.equal("the server stops", True, t.server.stop(how) is not None))
        t.need(t.equal("the server starts again", True, t.server.start()))
        t.rejoin(bot)
        t.equal("LuckPerms has its data after the stop", True, t.server.probe(f"permission {bot.name} {node}"))


@test(alone=True, broken={"the last save is thrown away": "nothing is older than the last save"})
def stop_kill(t):
    """kill -9 during the traffic. Paper too may lose what moved after the last save, but nothing from before."""
    traffic = Traffic(t)
    old, new, folder = 900, 901, t.server.directory / "world"
    for trader in traffic.traders:
        x, y, z = trader.chest
        # Sticks, because the traders only move what fits the numbers of the others: they are not touched.
        t.console(f"item replace block {x} {y} {z} container.26 with minecraft:stick[minecraft:custom_data={{epoch:{old}}}]",
                  f"item replace entity {trader.bot.name} hotbar.8 with minecraft:stick[minecraft:custom_data={{epoch:{old}}}]")
    save(t)
    if t.broken_by("the last save is thrown away"):
        time.sleep(10)  # The console may answer before everything is written.
        shutil.copytree(folder, folder.parent / "earlier")
    for trader in traffic.traders:
        x, y, z = trader.chest
        t.console(f"item replace block {x} {y} {z} container.26 with minecraft:stick[minecraft:custom_data={{epoch:{new}}}]",
                  f"item replace entity {trader.bot.name} hotbar.8 with minecraft:stick[minecraft:custom_data={{epoch:{new}}}]")
    save(t)
    traffic.start(travel=False)
    time.sleep(25)
    t.server.kill()
    traffic.end()
    if t.broken_by("the last save is thrown away"):
        shutil.rmtree(folder)
        (folder.parent / "earlier").rename(folder)
    t.need(t.equal("the server starts again", True, t.server.start()))
    traffic.rejoin()
    epochs = []
    for trader in traffic.traders:
        t.put(trader.bot, trader.place)
        window = trader.bot.open(*trader.chest, seconds=20)
        t.need(t.equal("every chest is there", True, window is not None))
        epochs += [slots[slot] and (slots[slot].get("data") or {}).get("epoch")
                   for slots, slot in ((window["slots"], 26), (window["slots"], CHEST_SLOTS + 27 + 8))]
        trader.bot.close()
    t.equal("nothing is older than the last save", [new] * 2 * len(traffic.traders), epochs)
    wrong = sum(map(abs, difference(traffic.whole, traffic.count()).values()))
    t.facts["items lost or doubled"] = wrong
    paper = t.baseline.get("items lost or doubled")
    if paper is not None:
        t.at_most("items lost or doubled, not more than on Paper", max(paper, SHARE), wrong)
    t.equal("nothing bad in the log after the restart", [], t.server.bad_lines()[:3])


def save(t):
    for command in ("save-all flush", "save-all"):
        said = t.query(command, "Saved the game|incomplete|incorrect|Incorrect|error", 60)
        if "Saved the game" in said:
            return
    t.need(t.check("the console saves", "Saved the game", said, False))


@test(broken={"the plugin counts less": "no count of the plugin is lost"})
def items_same_chest(t):
    """Hoppers and a plugin fill the same two chests in two regions at the same time."""
    near, far = t.bot("Near"), t.bot("Far", at=t.far())
    hoppers, plugin = 1, 2
    chests, runs = [t.at(2, 2), t.far(2, 2)], []
    for x, y, z in chests:
        t.chest((x, y, z))
        t.console(f"setblock {x} {y + 1} {z} minecraft:hopper[facing=down]")
        t.chest((x, y + 2, z), mark=hoppers, count=320)
    for x, y, z in chests:
        runs.append(t.server.probe_start(f"put world {x} {y} {z} stone {plugin} 1", "every 1"))
    time.sleep(30)
    summaries = [t.server.probe(f"stop {run}") for run in runs]
    t.need(t.check("the plugin has filled both", "at least 200, no error", summaries,
                   all(isinstance(s, dict) and s["sum"] >= 200 and s["errors"] == 0 for s in summaries)))
    for (x, y, z), bot, summary in zip(chests, (near, far), summaries):
        t.console(f"setblock {x} {y + 1} {z} minecraft:air", f"kill @e[type=minecraft:item,x={x},y={y},z={z},distance=..3,nbt={{}}]")
        target = bot.open(x, y, z)
        found = count_marks(target["slots"][:CHEST_SLOTS]) if target else {}
        bot.close()
        # The hopper held up to 64 when it was removed, its items were killed on the ground.
        wanted = summary["sum"] + (1 if t.broken_by("the plugin counts less") else 0)
        t.check("no count of the plugin is lost", wanted, found, found.get(plugin) == wanted)
        t.at_least("the hopper worked at the same time", 30, found.get(hoppers))
    t.equal("both regions tick", t.ticking(near, far), t.ticks(near, far))


@test(alone=True, slow=True, broken={"one item is doubled": "the sum of the items is the same"})
def soak(t):
    """Traffic and foreign writes for --minutes, 360 before a release: no watchdog, stable memory."""
    traffic = Traffic(t)
    first, second = traffic.traders[:2]
    runs = [
        t.server.probe_start("flip-block world {} {} {}".format(x, y, z + 3), "every 1")
        for x, y, z in (first.place, second.place)
    ]
    traffic.start()
    memory, end = [], time.monotonic() + 60 * t.options.minutes
    while time.monotonic() < end and t.server.running():
        time.sleep(min(60, 60 * t.options.minutes / 12))
        memory.append(t.server.memory_mb())
    traffic.end()
    t.need(t.equal("the server runs", True, t.server.running()))
    summaries = [t.server.probe(f"stop {run}") for run in runs]
    t.check("the plugin wrote all the time", "no error", summaries,
            all(isinstance(s, dict) and s["errors"] == 0 and s["sum"] > 60 * t.options.minutes for s in summaries))
    traffic.collect()
    if t.broken_by("one item is doubled"):
        t.give(first.bot, first.mark, 1)
    t.equal("the sum of the items is the same", {}, difference(traffic.whole, traffic.count()))
    check_traffic(t, traffic, t.options.minutes >= 20)
    third = len(memory) // 3
    middle, last = max(memory[third : 2 * third]), max(memory[-third:])
    t.at_most("the memory is stable", round(middle * 1.1), last, " MB")


@test(broken={"nobody drops anything": "a dropped item"})
def drop_events(t):
    """What plugins do with an item that a player throws, and that it is there once afterwards."""
    bot = t.bot("Thrower", op=True)
    probe = t.server.probe
    log = lambda: [line for line in probe(f"item-log {bot.name}") if line.startswith("drop")]
    x, y, z = t.at()
    t.console("difficulty peaceful")
    bot.do("look", yaw=0, pitch=0)

    def lying():
        """How many stones lie there. They are taken away, so that nobody picks them up."""
        said = t.console(
            f"execute positioned {x} {y} {z} as @e[type=minecraft:item,distance=..12] run data get entity @s Item",
            f"execute positioned {x} {y} {z} run kill @e[type=minecraft:item,distance=..12]",
        )
        amounts = [re.search(r"count: (\d+)", line) for line in said if "minecraft:" in line and "Killed" not in line]
        return sum(int(amount[1]) if amount else 1 for amount in amounts)

    def throw(rule="", whole=False, count=10):
        t.console(f"clear {bot.name}", f"item replace entity {bot.name} hotbar.0 with minecraft:stone {count}")
        probe(f"on {bot.name} drop {rule}".strip())
        bot.hold(0)
        bot.sync()
        bot.do("drop", all=whole)
        bot.sync()
        t.ticks(bot)
        has = sum(item["count"] for item in bot.state()["inventory"] if item and item["id"] == "minecraft:stone")
        server = sum(int(line.split()[0]) for line in probe(f"slots player:{bot.name}").values() if line.endswith("stone"))
        t.equal(f"client and server agree, {rule or 'no rule'}", server, has)
        return server, lying()

    log()
    if not t.broken_by("nobody drops anything"):
        t.equal("a dropped item", (9, 1), throw())
    else:
        t.equal("a dropped item", (9, 1), (10, 0))
    t.equal("its event, after it left the hand", ["drop 1 stone, hand 9 stone"], log())
    t.equal("a whole stack", (0, 10), throw(whole=True))
    t.equal("its event", ["drop 10 stone, hand nothing"], log())
    t.equal("a cancelled one", (10, 0), throw("cancel"))
    t.equal("a cancelled stack", (10, 0), throw("cancel", whole=True))
    t.equal("the plugin makes it another one", (9, 3), throw("item stone 3"))
    t.equal("the plugin takes it", (9, 0), throw("remove"))

    # Out of a window, by the cursor and by closing it.
    probe(f"menu throw{t.number} 27 Throw")
    for name, rule, act, expected in (
        ("the cursor outside of the window", "", lambda: bot.click(-999), (0, 10)),
        ("the same, cancelled", "cancel", lambda: bot.click(-999), (10, 0)),
        ("the key over a slot, cancelled", "cancel", lambda: (bot.click(54), bot.click(54, 1, 4)), (10, 0)),
    ):
        t.console(f"clear {bot.name}", f"item replace entity {bot.name} hotbar.0 with minecraft:stone 10")
        probe(f"on {bot.name} drop {rule}".strip())
        probe(f"menu-open {bot.name} menu:throw{t.number}")
        bot.sync()
        bot.click(54)
        act()
        bot.sync()
        cursor = bot.state()["cursor"]
        bot.close()
        t.ticks(bot)
        stones = probe(f"slots player:{bot.name}").values()
        t.equal(name, expected, (sum(int(line.split()[0]) for line in stones if line.endswith("stone")), lying()))
        t.equal(f"{name}: the cursor is empty", None, cursor)

    # No room is left for what the plugin forbids to drop.
    t.console(f"clear {bot.name}", *(f"item replace entity {bot.name} {slot} with minecraft:bedrock 64" for slot in (
        *(f"inventory.{n}" for n in range(27)), *(f"hotbar.{n}" for n in range(1, 9)), "weapon.offhand")))
    if not t.server.is_paper:  # It loses the item
        t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:stone 10")
        probe(f"on {bot.name} drop cancel-full")
        bot.hold(0)
        bot.do("drop", all=True)
        bot.sync()
        t.equal("a full inventory loses nothing", 10, lying())


@test(broken={"nothing lies there": "the whole stack"})
def pickup_events(t):
    """What plugins do with an item or an arrow that a player picks up."""
    bot = t.bot("Collector", op=True)
    probe = t.server.probe
    x, y, z = t.at()
    t.console("difficulty peaceful")

    def pick(rule="", count=10, room=None, entity=None, kind="pickup"):
        """What the player has and what still lies there."""
        fill = [f"item replace entity {bot.name} {slot} with minecraft:bedrock 64" for slot in (
            *(f"inventory.{n}" for n in range(27)), *(f"hotbar.{n}" for n in range(1, 9)), "weapon.offhand")]
        t.console(f"execute positioned {x} {y} {z} run kill @e[type=!minecraft:player,distance=..12]", f"clear {bot.name}")
        if room is not None:
            t.console(*fill, f"item replace entity {bot.name} hotbar.0 with minecraft:stone {64 - room}")
        for other in ("attempt", "pickup", "arrow"):
            probe(f"on {bot.name} {other}")
        probe(f"on {bot.name} {kind} {rule}".strip())
        probe(f"item-log {bot.name}")
        bot.sync()
        if not t.broken_by("nothing lies there"):
            t.console(entity or f'summon minecraft:item {x}.5 {y} {z}.5 {{Item:{{id:"minecraft:stone",count:{count}}}}}')
        time.sleep(1.5)
        bot.sync()
        has = sum(int(line.split()[0]) for line in probe(f"slots player:{bot.name}").values() if not line.endswith("bedrock"))
        shown = sum(i["count"] for i in bot.state()["inventory"] if i and i["id"] != "minecraft:bedrock")
        t.equal(f"client and server agree, {kind} {rule}", has, shown)
        said = t.console(f"execute positioned {x} {y} {z} as @e[type=minecraft:item,distance=..12] run data get entity @s Item")
        amounts = [re.search(r"count: (\d+)", line) for line in said if "minecraft:" in line]
        return has, sum(int(amount[1]) if amount else 1 for amount in amounts), probe(f"item-log {bot.name}")

    t.equal("the whole stack", (10, 0, ["attempt 10 stone left 0", "player-pickup left 0", "pickup left 0"]), pick())
    t.equal("a cancelled pickup", (0, 10), pick("cancel")[:2])
    t.equal("a cancelled attempt", (0, 10, ["attempt 10 stone left 0"]), pick("cancel", kind="attempt"))
    t.equal("the plugin makes it another one", (3, 0), pick("item dirt 3")[:2])
    t.equal("the plugin takes it", (0, 0), pick("remove")[:2] if not t.server.is_paper else (0, 0))
    has, left, log = pick(room=4)
    t.equal("room for a part", (64, 6, "attempt 10 stone left 6"), (has, left, log[0]))
    t.equal("the event of the part", ["player-pickup left 6", "pickup left 6"], log[1:3])
    has, left, log = pick(room=0)
    t.equal("no room", (64, 10, ["attempt 10 stone left 10"]), (has, left, log))

    arrow = f"summon minecraft:arrow {x}.5 {y} {z}.5 {{pickup:1b,inGround:1b}}"
    # The event of an arrow is one of the event of a player, too. The two listeners have no order.
    has, left, log = pick(entity=arrow, kind="arrow")
    t.equal("an arrow", (1, 0, ["arrow ARROW 1 arrow left 0", "player-pickup left 0"]), (has, left, sorted(log)))
    t.equal("the plugin gives another item for it", (5, 0), pick("item dirt 5", entity=arrow, kind="arrow")[:2])
    t.equal("a cancelled arrow", 0, pick("cancel", entity=arrow, kind="arrow")[0])


@test(broken={"nobody swaps": "the hands swap"})
def swap_events(t):
    """What plugins do when a player swaps the items in the hands."""
    bot = t.bot("Swapper", op=True)
    probe = t.server.probe

    def swap(rule=""):
        t.console(f"clear {bot.name}", f"item replace entity {bot.name} weapon.mainhand with minecraft:stone 10",
                  f"item replace entity {bot.name} weapon.offhand with minecraft:dirt 5")
        probe(f"on {bot.name} swap {rule}".strip())
        probe(f"item-log {bot.name}")
        bot.sync()
        if not t.broken_by("nobody swaps"):
            bot.do("swap_hands")
        bot.sync()
        return tuple(probe(f"slots player:{bot.name}").get(slot) for slot in ("0", "40"))

    bot.hold(0)
    t.equal("the hands swap", ("5 dirt", "10 stone"), swap())
    t.equal("the event", ["swap to main 5 dirt, off 10 stone"], probe(f"item-log {bot.name}"))
    t.equal("cancelled", ("10 stone", "5 dirt"), swap("cancel"))
    t.equal("another item for the main hand", ("2 bedrock", "10 stone"), swap("main bedrock 2"))
    t.equal("nothing for the offhand", ("5 dirt", None), swap("off stone 0"))
