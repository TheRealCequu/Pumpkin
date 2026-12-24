"""Players on the server, from the bot program in `src`."""

import json
import re
import threading
import time

from process import Process

CHEST_FACE = 1  # up
SHIFT_CLICK, SWAP, DROP_CLICK = 1, 2, 4


class BotError(Exception):
    pass


class Bots(Process):
    """One bot program for all bots of a server."""

    def __init__(self, binary, port, log_path):
        self.port = port
        self.answers = {}
        self.events = {}
        self.number = 0
        self.numbers = threading.Lock()
        super().__init__([str(binary)], log_path)

    def received(self, line):
        with self.changed:
            message = json.loads(line)
            if "event" in message:
                self.events.setdefault(message.get("bot"), []).append(message)
            else:
                self.answers[message["id"]] = message
            self.changed.notify_all()

    def request(self, bot, do, **arguments):
        with self.numbers:
            self.number += 1
            number = self.number
        self.send(json.dumps({"id": number, "bot": bot, "do": do, **arguments}))
        return number

    def answer(self, number, seconds):
        message = self.wait_until(lambda: self.answers.pop(number, None), seconds)
        if message is None:
            raise BotError(f"no answer within {seconds} s")
        if "error" in message:
            raise BotError(message["error"])
        return message["ok"]


class Bot:
    def __init__(self, bots, name):
        self.bots = bots
        self.name = name
        self.x = self.z = 0

    def do(self, action, seconds=30, **arguments):
        return self.bots.answer(self.bots.request(self.name, action, **arguments), seconds)

    def join(self, seconds=60, view_distance=5):
        address = f"127.0.0.1:{self.bots.port}"
        return self.do("join", seconds, address=address, view_distance=view_distance)

    def leave(self):
        self.do("leave")
        self.wait("disconnected", since=0)

    def alive(self, seconds=10):
        """Whether the player is ticked: it confirms what was sent to it."""
        try:
            self.do("sync", seconds + 5, within=seconds)
            return True
        except BotError:
            return False

    def online(self):
        try:
            return bool(self.state())
        except BotError:
            return False

    def sync(self):
        """Everything sent before has been handled, and its results have arrived."""
        self.do("sync")

    # --- what has happened ---

    def mark(self):
        return len(self.bots.events.get(self.name, []))

    def since(self, mark, event, pattern=""):
        events = self.bots.events.get(self.name, [])[mark:]
        return [e for e in events if e["event"] == event and re.search(pattern, str(e.get("text", "")))]

    def wait(self, event, pattern="", since=None, seconds=8):
        """The first such event after a mark, None when it does not come."""
        since = self.mark() if since is None else since
        found = self.bots.wait_until(lambda: self.since(since, event, pattern), seconds)
        return found[0] if found else None

    def heard(self, pattern, since, seconds=8):
        """The text of a chat message that fits, or all the messages that came instead."""
        if found := self.wait("chat", pattern, since, seconds):
            return found["text"]
        return "only: " + " | ".join(e["text"] for e in self.since(since, "chat"))

    # --- what it does ---

    def command(self, text, pattern=None, seconds=8):
        """Sends a command without its first slash. With a pattern returns `heard`."""
        mark = self.mark()
        self.do("command", text=text)
        if pattern is None:
            return self.sync()
        return self.heard(pattern, mark, seconds)

    def state(self):
        return self.do("state")

    def knows(self, *commands):
        """Which of these commands the client completes by itself."""
        self.sync()
        return [command for command in commands if command in self.state()["commands"]]

    def complete(self, text):
        return self.do("complete", text=text)

    def position(self):
        return self.state()["position"]

    def block(self, x, y, z):
        return self.do("blocks", at=[[x, y, z]])[0]

    def blocks(self, positions):
        return self.do("blocks", at=[list(position) for position in positions])

    def wait_block(self, x, y, z, block, seconds=5):
        """The block at this place, at the latest when it has begun with this name."""
        deadline = time.monotonic() + seconds
        while True:
            seen = self.block(x, y, z)
            if (seen or "").startswith(block) or time.monotonic() > deadline:
                return seen
            time.sleep(0.1)

    def entities(self, kind=None):
        return [e for e in self.do("entities") if kind is None or e["type"] == kind]

    def sees(self, name):
        return any(e["name"] == name for e in self.entities("player"))

    def lists(self, name):
        return any(p["name"] == name and p["listed"] for p in self.do("players"))

    def hold(self, slot):
        self.do("hold", slot=slot)

    def open(self, x, y, z, seconds=5):
        """Uses the block and returns the window that opens, or None."""
        mark = self.mark()
        self.do("use_on", at=[x, y, z], face=CHEST_FACE)
        if self.wait("window_opened", since=mark, seconds=seconds) is None:
            return None
        return self.window()

    def window(self):
        self.sync()
        return self.state()["window"]

    def click(self, slot, button=0, mode=0):
        self.do("click", slot=slot, button=button, mode=mode)
        self.sync()

    def close(self):
        self.do("close")
        self.sync()

    def marks(self):
        """How many items of each mark the bot carries."""
        return count_marks(self.state()["inventory"])


def mark_of(item):
    data = (item or {}).get("data") or {}
    return data.get("PublicBukkitValues", {}).get("probe:mark", 0)


def count_marks(slots):
    marks = {}
    for item in slots:
        if mark := mark_of(item):
            marks[mark] = marks.get(mark, 0) + item["count"]
    return marks


def add_marks(*parts):
    total = {}
    for part in parts:
        for mark, count in part.items():
            total[mark] = total.get(mark, 0) + count
    return total
