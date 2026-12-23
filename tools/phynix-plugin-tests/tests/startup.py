"""The start and the end of the server with plugins, also when something is missing."""

import re

from testing import test

LIMIT = 60
MARKER = "minecraft:gold_block"
KEPT = "the world was saved"
STATES = ["enabled", "disabling"]


def ends_itself(t, start):
    """`start` makes a plugin stop the server, which has to end as if somebody had typed `stop`."""
    bot = t.bot("Witness")
    x, y, z = t.at(2, 2)
    if not t.broken_by("nothing is changed"):
        t.console(f"setblock {x} {y} {z} {MARKER}")
    if not t.broken_by("nobody stops it"):
        start(bot)
    t.need(t.equal("the server ends by itself", 0, t.server.wait(LIMIT)))
    states = [line["state"] for line in t.server.journal() if "state" in line]
    t.equal("the plugins were disabled", STATES, states[:2])
    t.need(t.equal("the server starts again", True, t.server.start()))
    later = t.bot("Later", at=(x, y + 1, z))
    t.equal(KEPT, MARKER, later.wait_block(x, y, z, MARKER))


BROKEN = {"nothing is changed": KEPT, "nobody stops it": "the server ends by itself"}


@test(alone=True, only="phynix", broken=BROKEN)
def stop_exit_in_event(t):
    """System.exit on the main thread, inside of an event of a region. Paper ends with the plugin's exit code."""

    def start(bot):
        t.server.when("BlockBreakEvent", "exit")
        bot.bots.request(bot.name, "dig", at=t.at(1, 0, -1), ticks=30)

    ends_itself(t, start)


@test(alone=True, only="phynix", broken=BROKEN)
def stop_exit_in_background(t):
    """System.exit on another thread."""
    ends_itself(t, lambda _: t.server.probe_start("exit", "async"))


@test(alone=True, broken=BROKEN)
def stop_shutdown(t):
    """Bukkit.shutdown() in a command."""
    ends_itself(t, lambda _: t.server.probe_start("shutdown"))


def refuses(t, step, words, seconds=60):
    """The server must not run without the plugins that may protect it."""
    t.equal(f"{step}: does not start", False, t.server.start(seconds))
    code = t.server.wait(LIMIT)
    t.equal(f"{step}: ends with an error", True, code not in (0, None))
    t.equal(f"{step}: says why", True, any(words in line for line in t.server.said(0)))


@test(alone=True, only="phynix", broken={"the license is accepted": "no eula.txt: does not start"})
def start_refused(t):
    """Something that the plugins need is missing."""
    folder = t.server.directory
    t.server.stop()
    eula = folder / "eula.txt"
    text = eula.read_text()
    if not t.broken_by("the license is accepted"):
        eula.unlink()
    refuses(t, "no eula.txt", "eula.txt")
    t.server.kill()
    eula.write_text(text)
    config = folder / "phynix.toml"
    settings = config.read_text()

    def java(name, value):
        """The server has written the section with all its defaults."""
        others = re.sub(rf"(?m)^{name} = .*\n", "", settings.split("[plugins.java]\n")[1])
        config.write_text(f"{settings.split('[plugins.java]')[0]}[plugins.java]\n{name} = {value}\n{others}")

    java("java_home", '"/nowhere"')
    refuses(t, "no Java", "/nowhere")
    config.write_text(settings)
    wasm = folder / "plugins/other.wasm"
    wasm.write_bytes(b"")
    refuses(t, "two kinds of plugins", "other.wasm")
    wasm.unlink()
    installed = folder / "cache/java/paper/versions"
    installed.rename(folder / "versions")
    java("download", "false")
    refuses(t, "no Paper", "plugins.java.download")
    java("enabled", "false")
    t.equal("starts without Java plugins if the owner wants that", True, t.server.start())
    t.server.stop()
    config.write_text(settings)
    (folder / "versions").rename(installed)
    java("arguments", '["-Xmx1"]')
    refuses(t, "bad arguments", "Java does not start with these options")
    config.write_text(settings)
    t.equal("and with them again", True, t.server.start())
