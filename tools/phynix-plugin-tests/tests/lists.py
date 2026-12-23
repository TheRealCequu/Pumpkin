"""Lists and settings of the server, the server list, and the events before somebody plays."""

import json
import socket
import struct

from bots import BotError
from testing import test


def var_int(value):
    out = b""
    while True:
        out += bytes([value & 127 | (128 if value > 127 else 0)])
        value >>= 7
        if not value:
            return out


def read_var_int(stream):
    value = shift = 0
    while True:
        byte = stream.read(1)[0]
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return value


def ping(t, host):
    """What the server list shows."""
    name = host.encode()
    hello = b"\0" + var_int(4242) + var_int(len(name)) + name + struct.pack(">H", 1234) + b"\1"
    with socket.create_connection(("127.0.0.1", t.server.port), 10) as client:
        client.sendall(var_int(len(hello)) + hello + b"\1\0")
        stream = client.makefile("rb")
        read_var_int(stream), read_var_int(stream)
        return json.loads(stream.read(read_var_int(stream)))


def text(component):
    """The words of a text."""
    if isinstance(component, str):
        return component
    if isinstance(component, list):
        return "".join(map(text, component))
    return component.get("text", "") + "".join(map(text, component.get("extra", [])))


@test(broken={"another name": "the plugin sees the lists of the server"})
def server_lists(t):
    """Operators, whitelist and bans are the same for the server and for plugins, in both directions."""
    ann, bob = t.name_of("Ann"), t.name_of("Bob")
    there = t.bot("Ann")
    address = f"10.0.{t.number}.1"
    by_plugin = f"10.0.{t.number}.2"
    who = "Somebody" if t.broken_by("another name") else ann

    def mine():
        lists = t.server.probe("lists")
        return {name: [e for e in found if e.split(":")[0] in (ann, bob, address, by_plugin)] for name, found in lists.items()}

    t.console(f"op {who}", f"whitelist add {who}", f"ban-ip {address} no reason")
    t.equal("the plugin sees the lists of the server",
            {"operators": [ann], "whitelist": [ann], "bans": [], "addresses": [f"{address}: no reason"]}, mine())
    for name in ("operators", "whitelist"):
        t.server.probe(f"change-list {name} {ann} false")
    t.server.probe(f"change-list bans {bob} true")
    t.server.probe(f"change-list addresses {by_plugin} true")
    t.server.probe(f"change-list addresses {address} false")
    lists = mine()
    t.equal("the plugin changes them", ([], [], [f"{bob}: of the probe"]),
            (lists["operators"], lists["whitelist"], lists["bans"]))
    t.like("the server has the address", rf"{by_plugin}", " ".join(t.console("banlist ips")))
    t.like("and not the other", rf"^(?!.*{address})", " ".join(t.console("banlist ips")))
    t.like("the server refuses the banned", "of the probe", refused(t, "Bob"))
    t.server.probe(f"change-list bans {bob} false")
    t.like("and lets them in again", "joined", refused(t, "Bob"))
    t.equal("the right player", there.online(), True)


def refused(t, label):
    """Why this player can't join."""
    try:
        t.bot(label)
        return "joined"
    except BotError as error:
        return str(error)


@test(alone=True, broken={"nothing is set": "the plugin reads what it set"})
def server_settings(t):
    """Settings that a plugin changes count for the server."""
    set_all = "settings" if t.broken_by("nothing is set") else "change-settings Hello 2 true CREATIVE 9 30 true"
    t.equal("the plugin reads what it set", {
        "motd": "Hello", "max": 2, "whitelist": True, "game mode": "CREATIVE", "idle": 9, "tick rate": 30, "frozen": True,
    }, t.server.probe(set_all))
    seen = ping(t, "localhost")
    t.equal("the server list shows them", ("Hello", 2), (text(seen["description"]), seen["players"]["max"]))
    t.like("the whitelist holds", "white", refused(t, "Out"))
    t.console("whitelist off", "tick unfreeze", "tick rate 20")
    t.equal("and the other way round", (False, False, 20), tuple(
        t.server.probe("settings")[name] for name in ("whitelist", "frozen", "tick rate")))
    letting = t.server.when("PlayerServerFullCheckEvent", "let-in Vip")
    t.like("a plugin may refuse", "not you", refused(t, "Plain"))
    t.equal("a free place", [True], [line["answer"].endswith("true") for line in t.server.probe_answers(letting)][-1:])
    t.bot("VipA"), t.bot("VipB")
    t.like("a full server lets in whom the plugin wants", "joined", refused(t, "VipC"))
    t.equal("the plugin knows that it was full", f"{t.name_of('VipC')} false", t.server.probe_answers(letting)[-1]["answer"])
    t.server.probe(f"stop {letting}")
    t.like("and nobody else", "full", refused(t, "Late"))


@test(broken={"nobody answers": "the answer of the plugin"})
def server_ping(t):
    """The server list, as a plugin wants it."""
    answering = None if t.broken_by("nobody answers") else t.server.when("PaperServerListPingEvent", f"answer-ping Motd{t.number}")
    seen = ping(t, "play.example.org")
    t.equal("the answer of the plugin", (f"Motd{t.number}", 77, "probe"), (
        text(seen["description"]), seen["players"]["max"], seen["version"]["name"]))
    if answering:
        t.equal("one more player", ["Nobody"], [p["name"] for p in seen["players"].get("sample", []) if p["name"] == "Nobody"])
        asked = t.server.probe_answers(answering)[0]["answer"]
        t.like("the plugin knows the host", r"play\.example\.org.*1234", asked["host"])
        t.equal("and the client", ("127.0.0.1", 4242, 100), (asked["address"], asked["protocol"], asked["max"]))
        t.server.probe(f"stop {answering}")


@test(broken={"nobody is sent away": "a plugin sends somebody away"})
def server_configure(t):
    """The event before a player enters the game."""
    word = "Nobody" if t.broken_by("nobody is sent away") else "Bad"
    watching = t.server.when("AsyncPlayerConnectionConfigureEvent", f"configure {word}")
    t.like("a plugin sends somebody away", "no entry", refused(t, "Bad"))
    good = t.bot("Good")
    t.equal("the others play", True, good.online())
    seen = t.server.probe_answers(watching)[-1]["answer"]
    t.equal("what the event knows", {"name": good.name, "locale": "en_us", "address": "127.0.0.1", "main thread": False}, seen)
    t.server.probe(f"stop {watching}")
