"""Login, combat log and vanish plugins. LoginProbe.java does what they do."""

import re
import time

from testing import test


def carried(bot):
    bot.sync()
    return sum((item or {}).get("count", 0) for item in bot.state()["inventory"] if "stone" in str(item))


def distance(bot, place):
    x, _, z = bot.position()
    return max(abs(x - place[0] - 0.5), abs(z - place[2] - 0.5))


def near(t, step, bot, place):
    deadline = time.monotonic() + 5
    while distance(bot, place) > 0.8 and time.monotonic() < deadline:
        time.sleep(0.2)
    t.at_most(step, 0.8, distance(bot, place), " blocks away")


def left(t, bot):
    """The plugins have heard that the player left."""
    since = t.server.mark()
    bot.leave()
    t.server.process.wait_line(f"{bot.name} left the game", 10, since)


@test(alone=True, broken={"nobody guards": "taken to the spawn"})
def frozen_until_login(t):
    """Whoever joins stands still without items until /login, and then has everything back."""
    home, spawn, chest = t.at(12), t.at(), t.at(2)
    bot, other = t.bot("Member", at=home), t.bot("Other", at=t.at(0, 2))
    t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:stone 8", f"xp set {bot.name} 3 levels",
              "setblock {} {} {} minecraft:chest".format(*chest))
    t.need(t.equal("the items", 8, carried(bot)))
    bot.leave()
    if not t.broken_by("nobody guards"):
        t.server.probe("login-guard world {} {} {}".format(*spawn))

    def comes():
        bot.join()
        time.sleep(1.5)

    comes()
    near(t, "taken to the spawn", bot, spawn)
    t.need(t.equal("no items", 0, carried(bot)))
    bot.do("walk", to=[spawn[0] + 4.5, spawn[2] + 0.5])
    time.sleep(1)
    near(t, "can't walk", bot, spawn)
    mark, heard = bot.mark(), other.mark()
    bot.do("chat", text="let me in")
    bot.do("command", text="me is here")
    x, y, z = t.at(1)
    bot.do("dig", at=[x, y - 1, z], ticks=30)
    bot.do("use_on", at=list(chest), face=1)
    bot.do("sync")
    time.sleep(1)
    t.equal("nobody hears it", [], other.since(heard, "chat", "let me in|is here"))
    t.equal("the ground is whole", True, t.server_block((x, y - 1, z), "grass_block"))
    t.equal("the chest stays shut", None, bot.wait("window_opened", since=mark, seconds=1))
    other.do("attack", entity=bot.do("state")["entity"])
    time.sleep(0.5)
    t.equal("not hurt", 20, bot.state()["health"])
    t.equal("a wrong password", "Wrong password", bot.command("login guess", "password|Logged in"))
    near(t, "still there", bot, spawn)

    # What the plugin gives back in the quit event is in the file of the player.
    left(t, bot)
    t.server.probe("guard-off login")
    comes()
    near(t, "home without the plugin", bot, home)
    t.equal("the items without the plugin", (8, 3), (carried(bot), bot.state()["level"]))
    bot.leave()

    t.server.probe("login-guard world {} {} {}".format(*spawn))
    comes()
    t.equal("the right password", "Logged in", bot.command("login secret", "password|Logged in"))
    near(t, "home again", bot, home)
    t.equal("the items again", 8, carried(bot))
    bot.do("walk", to=[home[0] + 3.5, home[2] + 0.5])
    time.sleep(1)
    near(t, "walks again", bot, (home[0] + 3, home[1], home[2]))
    mark = other.mark()
    bot.do("chat", text="hello")
    t.like("speaks again", "hello", other.heard("hello", mark))


@test(alone=True)
def home_in_another_world(t):
    """Whoever leaves before the login comes back where they were, also in another world."""
    bot = t.bot("Traveller")

    def world(expected):
        deadline = time.monotonic() + 20
        while not bot.state()["dimension"].endswith(expected) and time.monotonic() < deadline:
            time.sleep(0.2)
        return bot.state()["dimension"]

    t.console(f"execute in minecraft:the_nether run tp {bot.name} 2.5 101 2.5")
    t.need(t.like("in the nether", "nether", world("nether")))
    t.console("execute in minecraft:the_nether run fill 0 100 0 4 100 4 minecraft:stone",
              f"execute in minecraft:the_nether run tp {bot.name} 2.5 101 2.5")
    time.sleep(1)
    bot.leave()
    t.server.probe("login-guard world {} {} {}".format(*t.at()))
    bot.join()
    t.like("taken to the spawn", "overworld", world("overworld"))
    left(t, bot)
    t.server.probe("guard-off login")
    bot.join()
    t.like("back in the nether", "nether", world("nether"))
    near(t, "at the old place", bot, (2, 101, 2))


@test(alone=True, broken={"nobody fights": "dead after coming back"})
def killed_for_leaving(t):
    """A plugin kills who leaves a fight: the items lie there once, and are gone from the player."""
    leave_a_fight(t, "kill")


@test(alone=True)
def hit_for_leaving(t):
    """The same with a hit that kills."""
    leave_a_fight(t, "hit")


@test(alone=True)
def killed_by_command_for_leaving(t):
    """The same with the command of the server."""
    leave_a_fight(t, "command")


def leave_a_fight(t, how):
    coward, winner = t.bot("Coward"), t.bot("Winner", at=t.at(2))
    t.console("gamerule minecraft:pvp true", f"item replace entity {coward.name} hotbar.0 with minecraft:stone 8")
    t.need(t.equal("the items", 8, carried(coward)))
    t.server.probe(f"combat-log {how}")
    if not t.broken_by("nobody fights"):
        winner.do("attack", entity=coward.state()["entity"])
        time.sleep(1)
        t.like("no commands", "Not in a fight", coward.command("list", "Not in a fight|online"))
    # Far enough to pick nothing up.
    t.put(winner, t.at(12))
    mark = winner.mark()
    coward.leave()
    if not t.broken_by("nobody fights"):
        t.like("the others are told", "ran away", winner.heard("ran away|left", mark))
    time.sleep(1.5)
    t.equal("one stack lies there", 1, len(winner.entities("item")))
    t.rejoin(coward)
    time.sleep(1)
    t.equal("dead after coming back", 0, coward.state()["health"])
    coward.do("respawn")
    time.sleep(2)
    t.equal("alive, without the items", (20, 0), (coward.state()["health"], carried(coward)))


@test(alone=True, broken={"nobody vanishes": "not in the world"})
def vanished_from_the_start(t):
    """A player who is hidden in the join event is never seen, also not by those who come later."""
    watcher = t.bot("Watcher")
    ghost = t.bot("Ghost", at=t.at(3))
    mark = watcher.mark()
    ghost.leave()
    watcher.wait("chat", "left the game", mark)
    if not t.broken_by("nobody vanishes"):
        t.server.probe(f"vanish {ghost.name}")
    mark = watcher.mark()
    ghost.join()
    time.sleep(1.5)
    late = t.bot("Late", at=t.at(0, 3))
    for bot in (watcher, late):
        t.equal("not in the world", (False, False), (bot.sees(ghost.name), bot.lists(ghost.name)))
    t.equal("no message", [], watcher.since(mark, "chat", ghost.name))
    t.console("summon minecraft:item {} {} {} {{Item:{{id:\"minecraft:stone\",count:5}}}}".format(*t.at(3)))
    time.sleep(2)
    t.equal("picks nothing up", 0, carried(ghost))
    t.put(ghost, t.far())
    t.put(ghost, t.at(1))
    ghost.do("sneak", on=True)
    time.sleep(1)
    t.equal("not in the world after a teleport", (False, False), (watcher.sees(ghost.name), late.sees(ghost.name)))
    ghost.leave()
    time.sleep(1)
    t.equal("no message at the end", [], watcher.since(mark, "chat", ghost.name))


def server_x(t, bot):
    answer = t.query(f"data get entity {bot.name} Pos[0]", "entity data: ")
    return float(re.search(r"data: (-?[0-9.]+)d", answer)[1])


@test(alone=True, broken={"nobody forbids": "not a step further"})
def small_steps_forbidden(t):
    """A plugin cancels every move. Steps too small to be told of one by one lead nowhere either."""
    bot = t.bot("Sneaker")
    before = bot.position()[0]
    if not t.broken_by("nobody forbids"):
        t.server.when("PlayerMoveEvent", "cancel")
    bot.bots.request(bot.name, "walk", to=[before + 4, bot.position()[2]], speed=0.03)
    time.sleep(4)
    t.at_most("not a step further", 0.07, abs(server_x(t, bot) - before), " blocks")


@test(alone=True, broken={"no border": "back: not over the border"})
def ridden_to_a_border(t):
    """Plugins that keep players out with the move event also stop who comes with a boat."""
    bot = t.bot("Rider")
    # The original server only puts the player back after a cancel, and the boat takes them on.
    for how in ("back", "teleport") if t.server.is_paper else ("cancel", "back", "teleport"):
        x, y, z = t.at()
        t.put(bot, t.at())
        t.console("kill @e[type=oak_boat]", f"summon minecraft:oak_boat {x + 0.5} {y} {z + 0.5}",
                  f"ride {bot.name} mount @e[type=oak_boat,limit=1]")
        time.sleep(0.5)
        if not t.broken_by("no border"):
            t.server.probe(f"border {x + 3} {how}")
        for step in range(1, 30):
            bot.do("steer", at=[x + 0.5 + step * 0.2, y, z + 0.5])
            time.sleep(0.05)
        time.sleep(0.5)
        if not t.broken_by("no border"):
            t.server.probe("guard-off border")
        got = server_x(t, bot)
        t.at_least(f"{how}: rode towards it" if how != "teleport" else "teleport: is there", x - 1.5, got)
        t.at_most(f"{how}: not over the border", x + 3, got)
        bot.do("sneak", on=True)
        time.sleep(0.3)
        bot.do("sneak", on=False)


@test(alone=True)
def teleported_out_of_a_boat(t):
    """A teleport takes a player off the vehicle, by a plugin and by a command."""
    bot = t.bot("Sailor")
    for step, go in (("a plugin", lambda x, y, z: t.server.probe(f"teleport {bot.name} world {x} {y} {z}")),
                     ("a command", lambda x, y, z: t.console(f"tp {bot.name} {x + 0.5} {y} {z + 0.5}"))):
        x, y, z = t.at()
        t.put(bot, t.at())
        t.console("kill @e[type=oak_boat]", f"summon minecraft:oak_boat {x + 0.5} {y} {z + 0.5}",
                  f"ride {bot.name} mount @e[type=oak_boat,limit=1]")
        time.sleep(0.5)
        go(*t.at(8))
        time.sleep(1)
        t.at_least(f"{step} takes the player away", t.at(8)[0], server_x(t, bot))


@test(alone=True)
def left_in_a_fight(t):
    """Nobody but a plugin hits a player whose quit event runs, and the last of two teleports counts."""
    bot = t.bot("Runner")
    fighters = [t.bot(f"Fighter{letter}", at=t.at(1, dz)) for letter, dz in (("a", 0), ("b", 1))]
    t.console("gamerule minecraft:pvp true", f"item replace entity {bot.name} hotbar.0 with minecraft:stone 8",
              *(f"attribute {fighter.name} minecraft:attack_damage base set 100" for fighter in fighters),
              "execute in minecraft:the_nether run forceload add 0 0")
    entity = bot.state()["entity"]
    t.server.probe("move-out world_nether world {} {} {}".format(*t.at(6)))
    bot.leave()
    # The quit event runs by now, it takes 0.7 seconds.
    time.sleep(0.3)
    for _ in range(20):
        for fighter in fighters:
            fighter.do("attack", entity=entity)
        time.sleep(0.05)
    time.sleep(1.5)
    bot.join()
    time.sleep(1)
    t.equal("alive with the items", (20, 8), (bot.state()["health"], carried(bot)))
    t.equal("where the last teleport went", ["true true", "minecraft:overworld"],
            [t.server.probe("moved-out"), bot.state()["dimension"]])
    near(t, "at that place", bot, t.at(6))


@test(alone=True)
def sent_on_for_an_advancement(t):
    """A plugin sends whoever enters the nether elsewhere when it hears of the advancement."""
    bot = t.bot("Visitor")
    t.console("execute in minecraft:the_nether run forceload add 0 0")
    x, y, z = t.at(5)
    listener = t.server.when("PlayerAdvancementDoneEvent", f"advanced-to story/enter_the_nether world {x} {y} {z}")
    t.server.process.send(f"execute in minecraft:the_nether run tp {bot.name} 0.5 100 0.5")
    slowest, answers = 0, []
    since = time.monotonic()
    while time.monotonic() - since < 20 and not any("enter_the_nether" in answer for answer in answers):
        before = time.monotonic()
        t.query("time query daytime", "[Tt]ime")
        slowest = max(slowest, time.monotonic() - before)
        answers = [str(line.get("answer")) for line in t.server.probe_answers(listener)]
        time.sleep(0.1)
    t.equal("the teleport works", True, "story/enter_the_nether true" in answers)
    t.at_most("the server goes on meanwhile", 3, slowest, " seconds")
    # The original server finishes the first teleport after the second one.
    if not t.server.is_paper:
        time.sleep(1)
        near(t, "at the place of the plugin", bot, t.at(5))


@test(alone=True, broken={"no border": "from: not over the border"})
def jumped_over_a_border(t):
    """One long step over a border. The teleport back to where the player still is counts, and so does a death."""
    bot = t.bot("Jumper")
    for how in ("from", "kill"):
        t.put(bot, t.at())
        x = t.at()[0]
        if not t.broken_by("no border"):
            t.server.probe(f"border {x + 1} {how}")
        since = bot.mark()
        bot.bots.request(bot.name, "walk", to=[x + 7.5, bot.position()[2]], speed=7 if how == "from" else 0.2)
        got = server_x(t, bot)
        for _ in range(10):
            time.sleep(0.05)
            got = max(got, server_x(t, bot))
        time.sleep(1)
        got = max(got, server_x(t, bot))
        t.at_most(f"{how}: not over the border", x + 1.3, got)
        if t.broken_by("no border"):
            return
        t.server.probe("guard-off border")
        if how == "from":
            bot.do("walk", to=[x + 0.5, bot.position()[2]])
        else:
            t.equal("dies", True, bot.wait("death", since=since) is not None)


@test(alone=True)
def seat_removed_for_leaving(t):
    """A plugin that makes chairs takes the chair away when its player leaves."""
    bot = t.bot("Seated")
    x, y, z = t.at()
    t.console(f"summon minecraft:oak_boat {x + 0.5} {y} {z + 0.5}",
              f"ride {bot.name} mount @e[type=oak_boat,limit=1]")
    time.sleep(0.5)
    t.server.probe("remove-seat")
    bot.leave()
    time.sleep(1)
    t.server.probe("guard-off seat")
    t.like("the seat is gone", "No entity", t.query("kill @e[type=oak_boat]", "No entity|Killed"))
    t.rejoin(bot)
    time.sleep(1)
    t.like("sits on nothing", "Found no", t.query(f"data get entity {bot.name} RootVehicle", "Found no|entity data"))
