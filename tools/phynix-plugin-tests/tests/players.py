"""Joining, leaving, chatting, messages and teleports: what the clients see of it and what plugins find."""

import json
import time

from bots import Bot, BotError
from testing import test

SHOWN = {
    "chat": "a message",
    "action_bar": "an action bar",
    "title": "a title",
    "subtitle": "a subtitle",
    "tab_list": "a header",
}


def stranger(t, label):
    """A bot that has not joined yet."""
    bot = Bot(t.program(), t.name_of(label))
    t.players.append(bot)
    return bot


def try_to_join(bot):
    """What the client is told if it has to go, "stays" if not."""
    mark = bot.mark()
    try:
        bot.join(30)
    except BotError as error:
        return str(error)
    gone = bot.wait("disconnected", since=mark, seconds=3)
    return gone["text"] if gone else "stays"


def journal_of(t, bot, name):
    return [
        {key: value for key, value in line["answer"].items() if key != "name"}
        for line in t.server.probe_answers(name)
        if isinstance(line.get("answer"), dict) and line["answer"].get("name") == bot.name
    ]


@test(broken={"nothing changes": "a selector knows the new game mode"})
def player_selectors(t):
    """Selectors read the players themselves. Nobody has asked for the values before."""
    bot = t.bot("Chosen")
    find = lambda what: bot.name in t.server.probe(f"select @a[{what}]")
    t.equal("a selector knows the game mode", False, find("gamemode=adventure"))
    if not t.broken_by("nothing changes"):
        t.console(f"gamemode adventure {bot.name}", f"tag {bot.name} add chosen", f"xp set {bot.name} 7 levels")
        time.sleep(0.5)
    t.equal("a selector knows the new game mode", True, find("gamemode=adventure"))
    t.equal("the new level", True, find("level=7"))
    t.equal("and the new tag", True, find("tag=chosen"))


@test(broken={"nothing exhausts": "a plugin sees what happens while it runs"})
def player_changes_meanwhile(t):
    """A slow task gets the values of now, or it writes back what is out of date."""
    bot = t.bot("Hungry")
    if not t.broken_by("nothing exhausts"):
        t.console(f"effect give {bot.name} minecraft:hunger 30 50")
    before, after = t.server.probe(f"exhaustionWhileBusy {bot.name} 500", "later 5")
    t.equal("a plugin sees what happens while it runs", True, after != before)


@test(broken={"no shield": "the plugin sees the shield"})
def player_shield(t):
    """Nothing else asks for the hand of the player."""
    bot = t.bot("Guard")
    raised = lambda: t.server.probe(f"hand-raised {bot.name}")
    bot.hold(0)
    t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:" + ("stone" if t.broken_by("no shield") else "shield"))
    bot.sync()
    t.equal("nothing is raised", [False, False], raised())
    bot.do("use")
    bot.sync()
    # A shield protects a quarter of a second after it was raised.
    time.sleep(0.5)
    t.equal("the plugin sees the shield", [True, True], raised())
    bot.hold(1)
    bot.sync()
    time.sleep(0.2)
    t.equal("and that it is gone", [False, False], raised())


@test(alone=True, broken={"nobody changes the texts": "the changed join message"})
def join_and_leave(t):
    """The events of a visit come in order, find the right player and decide what the others read."""
    events = ("PlayerLoginEvent", "PlayerJoinEvent", "PlayerQuitEvent")
    asked = {event: t.server.when(event, "presence") for event in events}
    watcher = t.bot("Watcher")
    guest = stranger(t, "Guest")
    texts = []
    if not t.broken_by("nobody changes the texts"):
        texts = [t.server.when("PlayerJoinEvent", "join-message hello there"),
                 t.server.when("PlayerQuitEvent", "quit-message bye bye")]

    mark = watcher.mark()
    guest.join()
    t.equal("the changed join message", "hello there", watcher.heard("hello|joined", mark))
    t.equal("the changed join message for the player itself", "hello there", guest.heard("hello|joined", 0))
    mark = watcher.mark()
    guest.leave()
    t.equal("the changed quit message", "bye bye", watcher.heard("bye|left", mark))

    states = {event: journal_of(t, guest, name) for event, name in asked.items()}
    here = {"online": True, "found": True, "listed": True, "playedBefore": False}
    away = {"online": False, "found": False, "listed": False, "playedBefore": False}
    t.equal("the player at the login", [{"event": events[0], **away}], states[events[0]])
    t.equal("the player at the join", [{"event": events[1], **here}], states[events[1]])
    quit_state = [{**state, "playedBefore": None} for state in states[events[2]]]
    t.equal("the player at the quit", [{"event": events[2], **here, "playedBefore": None}], quit_state)
    order = [line["answer"]["event"] for line in t.server.journal()
             if isinstance(line.get("answer"), dict) and line["answer"].get("name") == guest.name]
    t.equal("the order", list(events), order)
    t.equal("nobody is left behind", [watcher.name], t.server.probe("players"))

    for name in texts:
        t.server.probe(f"stop {name}")
    silent = t.server.when("PlayerJoinEvent", "join-message")
    mark = watcher.mark()
    guest.join()
    guest.sync()
    time.sleep(1)
    t.equal("no message at all", [], [e["text"] for e in watcher.since(mark, "chat")])
    t.equal("known after the first visit", True, journal_of(t, guest, asked["PlayerJoinEvent"])[-1]["playedBefore"])
    t.server.probe(f"stop {silent}")


@test(alone=True, broken={"nobody refuses": "refused at the login"})
def refused_and_kicked(t):
    """A plugin refuses a player at the login, and kicks one in the middle of the join event."""
    t.server.probe("record 5 PlayerJoinEvent PlayerQuitEvent PlayerKickEvent")
    watcher = t.bot("Watcher")
    if not t.broken_by("nobody refuses"):
        name = t.server.when("PlayerLoginEvent", "refuse not today")
        t.like("refused at the login", "not today", try_to_join(stranger(t, "Refused")))
        t.server.probe(f"stop {name}")
        t.equal("no join and no quit", (1, 0), counts(t, "PlayerJoinEvent", "PlayerQuitEvent"))
    else:
        t.like("refused at the login", "not today", try_to_join(stranger(t, "Refused")))

    before = counts(t, "PlayerJoinEvent", "PlayerQuitEvent", "PlayerKickEvent")
    name = t.server.when("PlayerJoinEvent", "kick self out with you")
    kicked = stranger(t, "Kicked")
    # A bot that is still joining may write to the closed connection before it reads why.
    t.like("kicked in the join event", "out with you|Broken pipe", try_to_join(kicked))
    t.server.probe(f"stop {name}")
    time.sleep(1)
    after = counts(t, "PlayerJoinEvent", "PlayerQuitEvent", "PlayerKickEvent")
    t.equal("one join, one quit, one kick", (1, 1, 1), tuple(b - a for a, b in zip(before, after)))
    t.equal("only the watcher is there", [watcher.name], t.server.probe("players"))

    name = t.server.when("PlayerKickEvent", "cancel")
    guest = t.bot("Guest")
    t.server.probe(f"kick {guest.name} go")
    t.equal("a cancelled kick", True, guest.alive())
    t.server.probe(f"stop {name}")
    mark = guest.mark()
    t.server.probe(f"kick {guest.name} go")
    gone = guest.wait("disconnected", since=mark)
    t.like("a kick", "go", gone and gone["text"])
    t.equal("the server goes on", True, watcher.alive())


def counts(t, *events):
    found = t.server.probe("counts")
    return tuple(found.get(event, 0) for event in events)


@test(alone=True, broken={"nobody changes the format": "the changed format"})
def chat_through_plugins(t):
    """Plugins change the format, take a reader away, cancel, and let players speak."""
    speaker, reader = t.bot("Speaker"), t.bot("Reader")

    def say(text):
        marks = {bot: bot.mark() for bot in (speaker, reader)}
        speaker.do("chat", text=text)
        speaker.sync()
        time.sleep(1)
        return [[e["text"] for e in bot.since(marks[bot], "chat")] for bot in (speaker, reader)]

    plain = f"<{speaker.name}> one"
    t.equal("without a plugin", [[plain], [plain]], say("one"))
    name = t.server.when("AsyncPlayerChatEvent", "presence" if t.broken_by("nobody changes the format") else "chat-format")
    changed = f"[probe] {speaker.name}: TWO"
    t.equal("the changed format", [[changed], [changed]], say("two"))
    t.server.probe(f"stop {name}")
    name = t.server.when("AsyncPlayerChatEvent", f"chat-without {reader.name}")
    plain = f"<{speaker.name}> three"
    t.equal("one reader less", [[plain], []], say("three"))
    t.server.probe(f"stop {name}")
    name = t.server.when("AsyncPlayerChatEvent", "cancel")
    t.equal("cancelled", [[], []], say("four"))
    t.server.probe(f"stop {name}")
    mark = reader.mark()
    t.server.probe(f"say {speaker.name} by a plugin")
    t.equal("a plugin speaks for the player", f"<{speaker.name}> by a plugin", reader.heard("plugin", mark))


@test(broken={"nobody shows anything": "the client sees chat"})
def messages_arrive(t):
    bot, other = t.bot("Bot"), t.bot("Other")
    for how in ("now", "async"):
        marks = bot.mark(), other.mark()
        if not t.broken_by("nobody shows anything"):
            t.server.probe(f"show {bot.name}", how)
        for event, text in SHOWN.items():
            got = bot.wait(event, since=marks[0], seconds=3)
            t.like(f"the client sees {event}" + ("" if how == "now" else ", async"), text, got and got.get("text", got.get("header")))
        t.equal(f"nobody else sees it, {how}", [], [e for event in SHOWN for e in other.since(marks[1], event)])


@test(alone=True, broken={"the target stays": "a plugin changes the target"})
def teleports(t):
    """Teleports of plugins: near, far, into another world, changed, cancelled, and one inside another."""
    bot = t.bot("Bot")

    def go(position, world="world"):
        x, y, z = position
        mark = bot.mark()
        answer = t.server.probe(f"teleport {bot.name} {world} {x} {y} {z}", seconds=30)
        bot.wait("teleport", since=mark, seconds=5)
        return answer

    def where():
        """What the client and the API say, they have to agree."""
        bot.sync()
        time.sleep(0.5)
        return bot.position()

    def spot(position):
        x, y, z = position
        return [x + 0.5, y, z + 0.5]

    t.equal("the answer of a near one", True, go(t.at(5)))
    t.near("near", spot(t.at(5)), where())
    t.equal("the answer of a far one", True, go(t.far()))
    t.near("into another region", spot(t.far()), where(), 1)

    name = t.server.when("PlayerTeleportEvent", "cancel")
    t.equal("the answer of a cancelled one", False, go(t.at()))
    t.server.probe(f"stop {name}")
    t.near("cancelled", spot(t.far()), where(), 1)

    x, y, z = t.at(9)
    words = "presence" if t.broken_by("the target stays") else f"teleport-to world {x} {y} {z}"
    name = t.server.when("PlayerTeleportEvent", words)
    go(t.at())
    t.server.probe(f"stop {name}")
    t.near("a plugin changes the target", spot(t.at(9)), where())

    t.server.probe("record 5 PlayerChangedWorldEvent")
    t.equal("the answer into another world", True, go((8, 100, 8), "world_nether"))
    t.equal("the API is in the other world at once", "world_nether", t.server.probe(f"player {bot.name}")["at"].split()[0])
    t.equal("the client changed the world", "minecraft:the_nether", bot.state()["dimension"])
    t.equal("one world change", (1,), counts(t, "PlayerChangedWorldEvent"))
    t.equal("the answer back", True, go(t.at()))
    t.near("back", spot(t.at()), where())
    t.equal("the player is still ticked", True, bot.alive())

    # Whoever teleports in the event of a teleport asks for one more event, so only once.
    x, y, z = t.at(3)
    t.server.when("PlayerTeleportEvent", f"once teleport self world {x} {y} {z}")
    go(t.at(6))
    t.equal("a teleport inside another one", True, bot.alive())
    t.near("the outer one wins", spot(t.at(6)), where())


def seen(viewer, other, expected):
    """Whether a client has the other player in its world and in its tab list, after a while."""
    deadline = time.monotonic() + 5
    while True:
        now = {"world": viewer.sees(other.name), "tab list": viewer.lists(other.name)}
        if now == expected or time.monotonic() > deadline:
            return now
        time.sleep(0.2)


HERE, HIDDEN = {"world": True, "tab list": True}, {"world": False, "tab list": False}


@test(broken={"nobody hides": "hidden from one"})
def hidden_players(t):
    """A plugin hides a player from one client. The others go on seeing them."""
    ghost, viewer, other = t.bot("Ghost"), t.bot("Viewer", at=t.at(4)), t.bot("Other", at=t.at(0, 4))
    t.need(t.equal("seen first", HERE, seen(viewer, ghost, HERE)))
    if not t.broken_by("nobody hides"):
        t.equal("the plugin knows", False, t.server.probe(f"hide {viewer.name} {ghost.name}"))
    t.equal("hidden from one", HIDDEN, seen(viewer, ghost, HIDDEN))
    t.equal("the other one sees them", HERE, seen(other, ghost, HERE))
    for bot, expected in ((viewer, False), (other, True)):
        matches = str(bot.do("complete", text="/msg "))
        t.equal(f"completed for {bot.name[:3]}", (True, expected), (bot.name in matches, ghost.name in matches))
    # Whoever comes back into sight is sent again.
    t.put(ghost, t.far())
    t.put(ghost, t.at(2))
    time.sleep(1)
    t.equal("still hidden after a teleport", HIDDEN, seen(viewer, ghost, HIDDEN))
    t.equal("the plugin shows them", True, t.server.probe(f"show-again {viewer.name} {ghost.name}"))
    t.equal("seen again", HERE, seen(viewer, ghost, HERE))
    t.server.probe(f"hide {viewer.name} {ghost.name}")
    ghost.leave()
    t.rejoin(ghost)
    t.equal("seen after coming back", HERE, seen(viewer, ghost, HERE))


@test(broken={"nobody stores": "the data after coming back"})
def kept_for_players(t):
    """What a plugin stores on a player is there on the next visit."""
    bot, other = t.bot("Keeper"), t.bot("Reader", at=t.at(4))
    first = t.server.probe(f"played {bot.name}")
    t.check("the first visit was just now", "less than a minute ago", first, abs(time.time() * 1000 - first["first"]) < 60_000)
    if not t.broken_by("nobody stores"):
        t.server.probe(f"store {bot.name} hello")
    t.equal("the name in the list", "a star", t.server.probe(f"list-name {bot.name} a star"))
    late = t.bot("Late", at=t.at(0, 4))

    def names(viewer):
        return [player["display_name"] for player in viewer.do("players") if player["name"] == bot.name]

    for viewer in (other, late):
        viewer.sync()
        t.equal(f"the name in the list of {viewer.name[:4]}", ["a star"], names(viewer))
    bot.leave()
    t.rejoin(bot)
    bot.sync()
    t.equal("the data after coming back", "hello", t.server.probe(f"stored {bot.name}"))
    again = t.server.probe(f"played {bot.name}")
    t.equal("the first visit stays", first["first"], again["first"])
    if not t.broken_by("nobody stores"):
        t.equal("all points", 500, t.server.probe(f"total-experience {bot.name} 500"))
    t.check("the last visit", "after the first one", again, again["last"] >= first["first"])


@test(broken={"they never came": "one who left"})
def players_who_left(t):
    """What plugins find about a player who is not here."""
    bot = t.bot("Gone", at=t.at(2, 3))
    name, place = bot.name, [int(value) for value in t.at(2, 3)]
    t.server.probe(f"mark-player {name} 12")
    bot.sync()
    bot.leave()
    time.sleep(1)
    if t.broken_by("they never came"):
        name = f"{name}x"
    left = t.server.probe(f"gone-player {name}")
    t.equal("one who left", {"online": False, "name": name, "playedBefore": True, "listed": True, "place": ["world", *place],
                             "mark": 12, "times": True}, left)
    nobody = t.server.probe("gone-player Nobody_was_here")
    t.equal("one who was never here", [False, False], [nobody["playedBefore"], nobody["listed"]])


@test(broken={"nobody changes anything": "the food of the client"})
def changed_by_plugins(t):
    """Food, experience, flight and the place to respawn, changed by a plugin."""
    t.console("difficulty easy")  # In peace the food fills up by itself.
    bot = t.bot("Changed")
    # A peaceful world of another test would feed the bot.
    t.console("difficulty easy")
    if not t.broken_by("nobody changes anything"):
        t.server.probe(f"game-mode {bot.name} ADVENTURE")
        for change in ("food 7", "level 5", "exp 0.5", "flight true", "flying true"):
            answer = t.server.probe(f"set {bot.name} {change}")
        t.equal("the plugin reads it back", [7, 5, 0.5, True, True], answer)
    bot.sync()
    state = bot.state()
    t.equal("the food of the client", 7, state["food"])
    t.equal("the level of the client", 5, state["level"])
    t.equal("the client flies", True, state["flying"])
    t.equal("the game mode of the client", 2, state["game_mode"])
    place = t.at(12, 8)
    x, y, z = place
    t.server.probe(f"respawn-at {bot.name} world {x} {y} {z}")
    since = bot.mark()
    t.console(f"kill {bot.name}")
    t.need(t.equal("the bot dies", True, bot.wait("death", since=since) is not None))
    since = bot.mark()
    bot.do("respawn")
    teleport = bot.wait("teleport", since=since)
    t.near("respawns at the place of the plugin", place, teleport and teleport["position"], 1.5)


@test(alone=True, broken={"nobody interferes": "the block may not react"})
def plugins_interfere(t):
    """A plugin forbids clicks and moves, changes a meal and a death."""
    bot = t.bot("Meddled")
    running = []

    def when(event, words):
        if not t.broken_by("nobody interferes"):
            running.append(t.server.when(event, words))

    def stop():
        while running:
            t.server.probe(f"stop {running.pop()}")

    def answers(name):
        return [line["answer"] for line in t.server.probe_answers(name) if line["answer"] != "listening"]

    def stones():
        return (bot.state()["inventory"][36] or {}).get("count")

    # Clicks: a chest that stays shut, and a stone that stays in the hand.
    t.chest(t.at(2, 0))
    t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:stone 8")
    bot.hold(0)
    clicks = t.server.when("PlayerInteractEvent", "clicked")
    when("PlayerInteractEvent", "deny-block")
    t.equal("the block may not react", None, bot.open(*t.at(2, 0), seconds=1.5))
    stop()
    when("PlayerInteractEvent", "deny-item")
    bot.do("use_on", at=t.at(0, 2, -1), face=1)
    t.equal("the item may not be used", "minecraft:air", bot.wait_block(*t.at(0, 2), "minecraft:stone", seconds=1.5))
    bot.sync()
    t.equal("the stones are all there", 8, stones())
    stop()
    # The arm of the bot swings after each click, and there is nothing in front of it.
    swing = "LEFT_CLICK_AIR HAND SOUTH null STONE"
    t.equal("what was clicked", ["RIGHT_CLICK_BLOCK HAND UP CHEST STONE", swing, "RIGHT_CLICK_BLOCK HAND UP GRASS_BLOCK STONE", swing],
            answers(clicks))
    t.server.probe(f"stop {clicks}")

    # Moves: nobody gets away, and then they end somewhere else.
    x, y, z = t.at()
    when("PlayerMoveEvent", "cancel")
    bot.do("walk", to=[x + 3.5, z + 0.5])
    bot.sync()
    t.near("a forbidden move", [x + 0.5, y, z + 0.5], bot.position(), 0.6)
    stop()
    place = t.at(6, 6)
    when("PlayerMoveEvent", "once move-to world {} {} {}".format(*place))
    bot.do("walk", to=[x + 1.5, z + 0.5])
    bot.sync()
    t.near("a move with another end", [place[0] + 0.5, place[1], place[2] + 0.5], bot.position(), 1.2)
    stop()

    # A meal that leaves something and fills less.
    t.console(f"effect give {bot.name} minecraft:hunger 5 255")
    time.sleep(6)
    t.console(f"item replace entity {bot.name} hotbar.3 with minecraft:bread")
    bot.hold(3)
    bot.sync()
    when("PlayerItemConsumeEvent", "leave-behind DIAMOND 2")
    when("FoodLevelChangeEvent", "food-to 3")
    bot.do("use", ticks=45)
    bot.sync()
    state = bot.state()
    t.equal("the changed food level", 3, state["food"])
    t.like("what the meal left", "diamond", str([item for item in state["inventory"] if item and "diamond" in str(item)]))
    stop()

    # A death without a loss.
    t.server.probe(f"set {bot.name} level 9")
    death = t.server.when("PlayerDeathEvent", "die-with 4") if not t.broken_by("nobody interferes") else None
    mark = bot.mark()
    t.console(f"kill {bot.name}")
    t.equal("the message", "what a pity", bot.heard("pity|killed", mark))
    bot.do("respawn")
    bot.wait("teleport", since=mark)
    time.sleep(1)
    t.equal("the stones are still there", 8, stones())
    t.equal("the new level", 4, bot.state()["level"])
    if death:
        first = answers(death)[0]
        t.equal("the drops", ["2 DIAMOND", "8 STONE"], sorted(first["drops"]))
        t.equal("the cause", "minecraft:generic_kill", first["cause"])


@test(broken={"nobody listens to the channel": "the answer in the channel"})
def what_plugins_send(t):
    """Messages of mods, a resource pack, a scoreboard of one's own, and statistics."""
    bot = t.bot("Modded")
    channel, other = f"probe:{bot.name.lower()}", "probe:other"
    if not t.broken_by("nobody listens to the channel"):
        t.server.probe(f"echo-channel {channel}")
    bot.do("payload", channel="minecraft:register", text=f"{channel}\0{other}")
    bot.sync()
    t.equal("the channels of the client", [channel, other], t.server.probe(f"channels {bot.name}"))
    since = bot.mark()
    bot.do("payload", channel=channel, text="hello")
    answer = bot.wait("payload", "echo", since=since, seconds=4)
    t.equal("the answer in the channel", [channel, "echo hello"], answer and [answer["channel"], answer["text"]])

    pack = "0f7f0c4e-8f0e-4f0f-9b7a-1c2d3e4f5a6b"
    answers = t.server.when("PlayerResourcePackStatusEvent", "pack-status")
    since = bot.mark()
    t.server.probe(f"pack {bot.name} {pack}")
    sent = bot.wait("pack", since=since)
    t.equal("the pack comes", pack, sent and sent["pack"])
    for result in (3, 0):
        bot.do("pack", pack=pack, result=result)
    bot.sync()
    t.equal("what became of the pack", ["ACCEPTED", "SUCCESSFULLY_LOADED"],
            [line.get("answer") for line in t.server.probe_answers(answers)])
    t.server.probe(f"stop {answers}")

    since = bot.mark()
    t.server.probe(f"board {bot.name} mine")
    board = bot.wait("objective", since=since)
    t.equal("the scoreboard", "mine", board and board["name"])

    before = t.server.probe(f"statistic {bot.name} 1")
    t.equal("the statistics", [before[0] + 4, 5, 0], t.server.probe(f"statistic {bot.name} 4"))


@test(broken={"nobody changes the condition": "the health of the client"})
def condition_of_players(t):
    """Health, more hearts and effects, given by a plugin."""
    bot = t.bot("Patient")
    if not t.broken_by("nobody changes the condition"):
        t.equal("the plugin reads it back", [30, 26, ["speed 1 600"], 1.5],
                t.server.probe(f"condition {bot.name} 30 26 speed 600 1 1.5"))
    bot.sync()
    t.equal("the health of the client", 26, bot.state()["health"])
    t.like("the effect on the server", "speed", t.query(f"data get entity {bot.name} active_effects", "entity data|no elements"))
    t.equal("without the effect", [20, 20, [], 0], t.server.probe(f"condition {bot.name} 20 20"))
    t.like("no effect on the server", "no elements|: \\[\\]", t.query(f"data get entity {bot.name} active_effects", "entity data|no elements"))


@test(alone=True, broken={"nobody interferes": "the changed announcement"})
def advancements_and_beds(t):
    """A plugin changes what everybody reads, and keeps a player awake."""
    bot = t.bot("Sleeper")

    def answers(name):
        return [line["answer"] for line in t.server.probe_answers(name) if line["answer"] != "listening"]

    done = [] if t.broken_by("nobody interferes") else [t.server.when("PlayerAdvancementDoneEvent", "advancement hooray")]
    since = bot.mark()
    t.console(f"advancement grant {bot.name} only minecraft:story/mine_stone")
    t.equal("the changed announcement", "hooray", bot.heard("hooray|Stone Age", since))
    for name in done:
        t.equal("the advancement", ["minecraft:story/mine_stone"], answers(name))
        t.server.probe(f"stop {name}")

    x, y, z = t.at(1, 0)
    t.console(f"setblock {x} {y} {z + 1} minecraft:red_bed[facing=south,part=head]",
              f"setblock {x} {y} {z} minecraft:red_bed[facing=south,part=foot]", "time set midnight")
    time.sleep(1)
    asked = t.server.when("PlayerBedEnterEvent", "bed")
    bot.do("use_on", at=[x, y, z], face=1)
    bot.sync()
    t.equal("the bed", ["OK RED_BED"], answers(asked))
    t.equal("kept awake", False, t.server.probe(f"asleep {bot.name}"))
    t.server.probe(f"stop {asked}")
    bot.do("use_on", at=[x, y, z], face=1)
    # Who sleeps does not answer a sync.
    time.sleep(1)
    t.equal("asleep", True, t.server.probe(f"asleep {bot.name}"))

    kicked = t.server.when("PlayerKickEvent", f"asleep {bot.name}")
    left = t.server.when("PlayerQuitEvent", f"asleep {bot.name}")
    again = t.server.when("PlayerQuitEvent", f"kick {bot.name} again")
    t.console(f"kick {bot.name} once")
    time.sleep(1)
    t.equal("awake when it leaves", [False], answers(left))
    t.equal("one kick is enough", [True], answers(kicked))
    for name in (kicked, left, again):
        t.server.probe(f"stop {name}")


@test(broken={"nobody interferes": "kept through the rejoin"})
def deaths_and_hunger_of_plugins(t):
    """What a plugin kept is still there after a rejoin on the death screen."""
    def carried(bot):
        return sum((item or {}).get("count", 0) for item in bot.state()["inventory"] if "stone" in str(item))

    bot = t.bot("Reborn")
    t.console(f"item replace entity {bot.name} hotbar.0 with minecraft:stone 8")
    if not t.broken_by("nobody interferes"):
        run = t.server.when("PlayerDeathEvent", "die-with 4")
    mark = bot.mark()
    t.console(f"kill {bot.name}")
    bot.heard("pity|killed", mark)
    if not t.broken_by("nobody interferes"):
        t.server.probe(f"stop {run}")
    bot.leave()
    bot.join()
    for _ in range(3):
        bot.do("respawn")
    time.sleep(2)
    t.equal("kept through the rejoin", (8, 4), (carried(bot), bot.state()["level"]))

    # A stack that can't be saved does not undo the rest of the answer.
    if not t.broken_by("nobody interferes"):
        run = t.server.when("PlayerDeathEvent", "too-many")
    mark = bot.mark()
    t.console(f"kill {bot.name}")
    t.equal("the message", "so much gold", bot.heard("gold|killed", mark))
    bot.do("respawn")
    time.sleep(2)

    # Listeners who feed the player, the answer of the event does not undo it.
    if not t.broken_by("nobody interferes"):
        t.server.when("FoodLevelChangeEvent", "feed")
    t.console(f"effect give {bot.name} minecraft:hunger 4 255")
    time.sleep(3)
    t.equal("fed while hungry", 20, bot.state()["food"])


@test(alone=True, broken={"nobody saves": "saved by a plugin"})
def saved_at_once(t):
    """What a plugin saves survives the sudden end of the server."""
    bot = t.bot("Keeper")
    t.server.probe(f"store {bot.name} precious")
    if not t.broken_by("nobody saves"):
        t.server.probe(f"save {bot.name}")
    t.server.kill()
    t.need(t.equal("starts again", True, t.server.start()))
    t.rejoin(bot)
    time.sleep(1)
    t.equal("saved by a plugin", "precious", t.server.probe(f"stored {bot.name}"))


@test(alone=True, broken={"only one brand": "thrown out"})
def second_brand(t):
    """A client that names another brand is thrown out, and nothing stays of it."""
    bot, other = t.bot("Brand"), t.bot("Other", at=t.at(4))
    for text in ["\x05other"] if t.broken_by("only one brand") else ["\x05other", "\x05third"]:
        if bot.online():
            bot.do("payload", channel="minecraft:brand", text=text)
            time.sleep(0.5)
    t.equal("thrown out", False, bot.online())
    time.sleep(1)
    t.equal("gone for plugins", [other.name], t.server.probe("players"))


@test(alone=True, broken={"nobody naps": "it took a while"})
def chat_in_order(t):
    """Slow listeners don't mix up the messages of a player."""
    speaker, reader = t.bot("Speaker"), t.bot("Reader")
    if not t.broken_by("nobody naps"):
        t.server.when("AsyncPlayerChatEvent", "nap 200")
    mark, start = reader.mark(), time.monotonic()
    texts = [f"m{number}" for number in range(6)]
    for text in texts:
        speaker.do("chat", text=text)
    reader.wait("chat", texts[-1], mark, 5)
    t.check("it took a while", "a second", time.monotonic() - start, time.monotonic() - start > 1)
    t.equal("in order", texts, [e["text"].split("> ")[-1] for e in reader.since(mark, "chat")])


@test(alone=True, broken={"nobody listens": "it went round"})
def events_inside_themselves(t):
    """A listener that always causes its own event does not end the server."""
    bot = t.bot("Round")
    run = t.server.when("PlayerGameModeChangeEvent", "presence" if t.broken_by("nobody listens") else "other-mode self")
    t.server.probe(f"other-mode {bot.name}", seconds=60)
    rounds = t.server.probe(f"stop {run}", seconds=30)["runs"]
    t.check("it went round", "many times", rounds, rounds > 5)
    t.equal("the server runs", True, t.server.running())
    t.equal("the player is there", [bot.name], t.server.probe("players"))


@test(alone=True, broken={"nobody asks": "alive again"})
def respawned_by_plugins(t):
    """A plugin brings a dead player back. Nothing of a cancelled death reaches the client."""
    bot = t.bot("Reborn")
    mark = bot.mark()
    t.console(f"kill {bot.name}")
    t.need(t.equal("the client shows the death", True, bot.wait("death", since=mark, seconds=2) is not None))
    if not t.broken_by("nobody asks"):
        t.server.probe(f"respawn {bot.name}")
    time.sleep(2)
    t.equal("alive again", True, bot.alive())
    t.server.when("PlayerDeathEvent", "cancel")
    mark = bot.mark()
    t.console(f"kill {bot.name}")
    time.sleep(1)
    t.equal("a cancelled death is not shown", None, bot.wait("death", since=mark, seconds=1))


@test(alone=True)
def asked_by_packet_plugins(t):
    """A plugin asks the player something for every packet, while threads send and the main thread changes the player."""
    bot = t.bot("Asked")
    t.equal("nobody waits for ever", "through", t.server.probe(f"packet-plugin {bot.name}", seconds=40))


@test(alone=True, files={"Probe/channel-listener": ""})
def packet_library_installed(t):
    """The server starts with a plugin that wants every connection, and players are known."""
    bot = t.bot("Known")
    t.equal("plugins know the player", bot.name, t.server.probe(f"gone-player {bot.name}")["name"])


@test(alone=True, broken={"nobody protects": "the block of the hooked player stays"})
def protected_next_to_hooked_players(t):
    """A plugin hooks into the connection of one player. Protection still counts for that one and those who join later."""
    first = t.bot("Hooked")
    t.equal("the hook", "hooked", t.server.probe(f"hook-packets {first.name}"))
    if not t.broken_by("nobody protects"):
        t.server.when("BlockBreakEvent", "cancel")
    later = t.bot("Later", at=t.at(4), game_mode="creative")
    t.console(f"gamemode creative {first.name}")
    for who, bot, place in ("the hooked player", first, t.at(0, 2)), ("who joined later", later, t.at(4, 2)):
        t.console("setblock {} {} {} minecraft:stone".format(*place))
        bot.wait_block(*place, "minecraft:stone")
        bot.do("dig", at=list(place), ticks=1)
        bot.sync()
        time.sleep(0.5)
        t.equal(f"the block of {who} stays", True, t.server_block(place, "minecraft:stone"))
    online = lambda: t.server.probe(f"gone-player {first.name}")["online"]
    first.leave()
    time.sleep(1)
    t.equal("the hooked player is gone", False, online())
    t.rejoin(first)
    t.equal("and back", True, online())


@test(alone=True, broken={"nobody is refused": "a plugin refuses a name with an umlaut"})
def strange_names(t):
    """Without accounts the server allows more names than Bukkit. A plugin can still refuse them."""
    if not t.broken_by("nobody is refused"):
        t.server.when("AsyncPlayerPreLoginEvent", "refuse-login")
    t.like("a plugin refuses a name with an umlaut", "Refused", try_to_join(stranger(t, "Jürgen")))


@test(alone=True, only="phynix", broken={"no proxy": "a plugin finds the account behind a proxy"})
def names_behind_a_proxy(t):
    """The proxy checks the accounts, so a name stands for the account and not for an id made of the name."""
    account = "069a79f4-44e9-4726-a5be-fca90e38aaf5"
    t.server.stop()
    folder = t.server.directory
    if not t.broken_by("no proxy"):
        config = folder / "phynix.toml"
        settings = config.read_text().replace("[networking.proxy]\nenabled = false", "[networking.proxy]\nenabled = true")
        config.write_text(settings.replace('[networking.proxy.velocity]\nenabled = false\nsecret = ""',
                                           '[networking.proxy.velocity]\nenabled = true\nsecret = "of-the-test"'))
    (folder / "data/usercache.json").write_text(json.dumps(
        [{"name": "Somebody", "uuid": account, "expiresOn": "2099-01-01T00:00:00Z"}]))
    t.server.start()
    t.equal("a plugin finds the account behind a proxy", account, t.server.probe("offline-id Somebody"))
