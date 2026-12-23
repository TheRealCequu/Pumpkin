"""Plugins that hang. The server still stops within a minute, and the worlds are saved."""

import threading
import time

from testing import test

LIMIT = 60
MARKER = "minecraft:gold_block"
KEPT = "the world was saved"


def stop_and_look(t, position):
    """Stops the server, starts it again without the hanging plugin and looks for a block of just before."""
    seconds = t.server.stop("stop", LIMIT)
    t.at_most("the server stops", LIMIT, seconds and round(seconds, 1), " s")
    t.need(t.equal("the server starts again", True, t.server.start()))
    bot = t.bot("Later", at=(position[0], position[1] + 1, position[2]))
    t.equal(KEPT, MARKER, bot.wait_block(*position, MARKER))


def mark_world(t, position, broken="nothing is changed"):
    if not t.broken_by(broken):
        x, y, z = position
        t.console(f"setblock {x} {y} {z} {MARKER}")


@test(alone=True, only="phynix", broken={"nothing is changed": KEPT})
def hang_listener(t):
    """A listener in an endless loop. On Paper this ends with the watchdog, so there is nothing to compare."""
    victim, other = t.bot("Victim"), t.bot("Other", at=t.far())
    t.server.when("BlockBreakEvent", "hang")
    mark_world(t, t.far(2, 2))
    victim.bots.request(victim.name, "dig", at=t.at(1, 0, -1), ticks=30)
    t.need(t.equal("the listener hangs", True, t.server.probe_answer("hanging", 20)))
    t.equal("the other region ticks", True, other.alive())
    stop_and_look(t, t.far(2, 2))


@test(alone=True, broken={"nothing is changed": KEPT})
def hang_disable(t):
    """onDisable sleeps for ten minutes."""
    t.bot("Witness")
    mark_world(t, t.at(2, 2))
    t.equal("onDisable will sleep", "set", t.server.probe("sleep-at-disable 600000"))
    stop_and_look(t, t.at(2, 2))
    states = [line["state"] for line in t.server.journal() if "state" in line]
    t.equal("the server did call onDisable", ["enabled", "disabling"], states[:2])


@test(alone=True, broken={"nothing is changed": KEPT})
def hang_login(t):
    """A pre-login listener sleeps for ten minutes."""
    bot = t.bot("Witness")
    mark_world(t, t.at(2, 2))
    run = t.server.when("AsyncPlayerPreLoginEvent", "sleep 600000")
    bot.bots.request(t.name_of("Stuck"), "join", address=f"127.0.0.1:{t.server.port}")
    time.sleep(3)
    t.need(t.equal("the login hangs", {"runs": 1, "errors": 0, "sum": 0}, t.server.probe(f"runs {run}")))
    t.equal("the others are ticked", t.ticking(bot), t.ticks(bot))
    stop_and_look(t, t.at(2, 2))


@test(alone=True, only="phynix", broken={"nothing is changed": KEPT})
def hang_command(t):
    """A command of the console never ends, and panels stop the server with another one."""
    t.bot("Witness")
    mark_world(t, t.at(2, 2))
    t.server.probe_start("hang")
    t.need(t.equal("the command hangs", True, t.server.probe_answer("hanging", 20)))
    stop_and_look(t, t.at(2, 2))


@test(alone=True, only="phynix", broken={"nothing is changed": KEPT})
def hang_after_last_tick(t):
    """A command waits for the next tick when the server stops, and would hang."""
    t.bot("Witness")
    mark_world(t, t.at(2, 2))
    t.server.probe_start("sleep 8000", "later 1")
    time.sleep(1)
    t.server.probe_start("hang")
    time.sleep(1)
    seconds = t.server.stop("SIGTERM", LIMIT)
    t.at_most("the server stops", LIMIT, seconds and round(seconds, 1), " s")
    t.need(t.equal("the server starts again", True, t.server.start()))
    bot = t.bot("Later", at=t.at(2, 2, 1))
    t.equal(KEPT, MARKER, bot.wait_block(*t.at(2, 2), MARKER))


@test(alone=True, only="phynix", broken={"nothing hangs": "enable: the plugin hangs"})
def hang_start(t):
    """A plugin hangs before the server is open. `stop` and signals still end it."""
    t.server.stop()
    for where, how in (("enable", "stop"), ("load", "stop"), ("load", "SIGTERM")):
        if not t.broken_by("nothing hangs"):
            (t.server.directory / "hang-at-start").write_text(where)
        journal = len(t.server.journal())
        starting = threading.Thread(target=t.server.start, args=(90,))
        starting.start()
        end = time.monotonic() + 80
        hangs = False
        while not hangs and time.monotonic() < end:
            hangs = any(line.get("id") == "hanging" for line in t.server.journal()[journal:])
            time.sleep(0.2)
        t.need(t.equal(f"{where}: the plugin hangs", True, hangs))
        seconds = t.server.stop(how, LIMIT)
        t.at_most(f"{where}: {how} ends the server", LIMIT, seconds and round(seconds, 1), " s")
        starting.join()
    t.equal("the server starts again", True, t.server.start())
