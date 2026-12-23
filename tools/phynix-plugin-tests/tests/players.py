"""Joining, leaving, chatting, messages and teleports: what the clients see of it and what plugins find."""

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
