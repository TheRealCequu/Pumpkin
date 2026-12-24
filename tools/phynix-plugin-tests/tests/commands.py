"""Commands of plugins and of the server: who runs them, with which name and right."""

import re
import socket
import struct
import time

from testing import test


def knows_soon(bot, command, expected):
    """The client learns of a change a little later, with LuckPerms even from a thread of its own."""
    deadline = time.monotonic() + 5
    while bool(bot.knows(command)) != expected and time.monotonic() < deadline:
        time.sleep(0.1)
    return bool(bot.knows(command))


@test(broken={"nothing is registered": "a player runs the command"})
def commands_run(t):
    """A new command with an alias, for a player, the console and a command block."""
    bot = t.bot("Run", op=True)
    name, alias = f"greet{t.number}", f"hi{t.number}"
    if not t.broken_by("nothing is registered"):
        t.server.probe(f"register-command {name} {alias}")
        if t.server.is_paper:
            # The other server tells the clients only then.
            t.console(f"deop {bot.name}", f"op {bot.name}")
    t.like("a player runs the command", rf"Hello {bot.name} from {name}\[a, b\]$", bot.command(f"{name} a b", "Hello|nknown"))
    t.like("by its alias", rf"from {alias}\[\]$", bot.command(alias, "Hello|nknown"))
    t.like("by the plugin's name", rf"from probe:{name}\[\]$", bot.command(f"probe:{name}", "Hello|nknown"))
    t.equal("the client knows them", [name, alias, f"probe:{name}"], bot.knows(name, alias, f"probe:{name}"))
    t.equal("the client completes them", ["first", "second"], bot.complete(f"/{name} "))
    t.like("the console runs it", rf"Hello CONSOLE from {name}", t.server.ask(name, "Hello|nknown"))
    t.like("Brigadier with a number", "Twice is 42", bot.command("probe-double 21", "Twice|nknown|ncorrect"))
    t.like("and with a wrong one", "must not be more than 100", bot.command("probe-double 101", "more than|Twice|nknown"))
    x, y, z = t.at(3, 3)
    block = f"minecraft:command_block{{auto:1b,Command:\"{name} block\"}}"
    t.query(f"setblock {x} {y} {z} {block}", "Changed the block")
    bot.sync()
    output = t.query(f"data get block {x} {y} {z} LastOutput", "block data|not")
    # Phynix gives every letter a colour.
    letters = "".join(re.findall(r'text: "([^"]*)"', output))
    t.like("a command block runs it", rf"Hello @ from {name}\[block\]", output + letters)
    t.server.probe(f"unregister-command {name}")
    t.like("it is gone", "nknown", bot.command(name, "Hello|nknown"))


@test(broken={"nobody takes the name": "the plugin has the name"})
def commands_replace(t):
    """A plugin takes the name of a command of the server, and gives it back."""
    bot = t.bot("Take", op=True)
    if not t.broken_by("nobody takes the name"):
        t.server.probe("register-command difficulty")
    t.like("the plugin has the name", "Hello", bot.command("difficulty", "Hello|difficulty is"))
    t.like("the server's command stays", "difficulty is", bot.command("minecraft:difficulty", "Hello|difficulty is"))
    t.server.probe("unregister-command difficulty")
    t.like("the name is given back", "nknown" if t.server.is_paper else "difficulty is", bot.command("difficulty", "Hello|difficulty is|nknown"))


@test(only="phynix", broken={"the player is an operator": "a player may not"})
def commands_protected(t):
    """Nobody but an operator gets /phynix, whatever plugins do."""
    names = ["phynix", "phynix:phynix", "version", "ver"]
    t.server.probe("register-command phynix ver")
    since = t.server.mark()
    t.server.probe("register-command stop")
    bot = t.bot("Guest", op=t.broken_by("the player is an operator"))
    t.server.probe(f"grant {bot.name} * minecraft.command.seed minecraft.command.phynix phynix.command.phynix bukkit.command.version")
    t.equal("the right is there", True, t.server.probe(f"permission {bot.name} minecraft.command.seed"))
    t.like("which opens other commands", "Seed", bot.command("seed", "Seed|nknown"))
    for name in names:
        t.like("a player may not" if name == "phynix" else f"nor /{name}", "nknown", bot.command(name, "nknown|Phynix"))
    t.equal("the client does not know them", [], bot.knows(*names))
    t.equal("nor completes them", [], bot.complete("/phynix "))
    mark = bot.mark()
    t.server.probe(f"command-as {bot.name} phynix")
    bot.sync()
    seen = [event["text"] for event in bot.since(mark, "chat")]
    t.check("not through a plugin either", "no answer of Phynix", seen, not any("Pumpkin" in line for line in seen))
    t.equal("which opens no menu", [], bot.since(mark, "dialog"))
    admin = t.bot("Admin", op=True)
    hiding = t.server.when("PlayerCommandSendEvent", "hide-command phynix seed")
    t.console(f"deop {admin.name}", f"op {admin.name}")
    t.equal("a plugin hides others", False, knows_soon(admin, "seed", False))
    t.equal("but not this one", True, knows_soon(admin, "phynix", True))
    t.server.probe(f"stop {hiding}")
    mark = admin.mark()
    admin.command("phynix")
    admin.wait("dialog", since=mark)
    t.equal("the operator gets the server's menu", 1, len(admin.since(mark, "dialog")))
    completed = admin.complete("/phynix ")
    t.check("and completes it", "config and more", completed, "config" in completed)
    t.server.probe(f"deny {admin.name} phynix.command.phynix")
    t.like("a permission can only take it away", "nknown", admin.command("phynix", "nknown|Phynix"))
    t.console("list")
    t.equal("nobody else answers", [], [line for line in t.server.said(since) if "Hello" in line])


@test(broken={"no event changes it": "the changed command runs"})
def commands_events(t):
    """The events of commands come once, and what they change counts."""
    bot = t.bot("Event", op=True)
    word = f"word{t.number}"
    t.server.probe(f"register-command {word}")
    if not t.broken_by("no event changes it"):
        changing = t.server.when("PlayerCommandPreprocessEvent", f"change-command before{t.number} /{word} after")
        t.like("the changed command runs", r"\[after\]", bot.command(f"{word} before{t.number}", "Hello|nknown"))
        t.equal("once", [f"/{word} before{t.number}"], [
            line["answer"] for line in t.server.probe_answers(changing) if word in line.get("answer", "")
        ])
    else:
        t.like("the changed command runs", r"\[after\]", bot.command(f"{word} before{t.number}", "Hello|nknown"))
    t.server.when("ServerCommandEvent", f"change-command early{t.number} {word} late")
    t.like("the console too", r"\[late\]", t.server.ask(f"{word} early{t.number}", "Hello|nknown"))
    t.server.when("AsyncTabCompleteEvent", f"complete-with tab{t.number} async")
    t.equal("completions of the event", ["async"], bot.complete(f"/{word} tab{t.number}"))
    hiding = t.server.when("PlayerCommandSendEvent", f"hide-command {word}")
    t.console(f"deop {bot.name}", f"op {bot.name}")
    t.equal("a hidden command", False, knows_soon(bot, word, False))
    t.server.probe(f"stop {hiding}")
    mark = bot.mark()
    t.server.probe(f"broadcast to all {word}")
    bot.sync()
    t.equal("a broadcast comes once", 1, len(bot.since(mark, "chat", f"to all {word}")))


@test(
    only="phynix",
    functions={"who_tick": ["probe-who tick"], "#tick": ["who_tick"], "who": ["probe-who function"]},
    broken={"the console runs it itself": "nor one that the console starts"},
)
def commands_functions(t):
    """Plugins trust the console with everything, so no function may look like it."""
    bot = t.bot("Who", op=True)
    x, y, z = t.at(3, 3)

    def who(word, command, run=t.console):
        run(command)
        bot.sync()
        return t.server.probe("senders").get(word)

    t.equal("the console", "console with rights", who("console", "probe-who console", t.server.run))
    t.equal("a player", "player with rights", who("player", "probe-who player", bot.command))
    block = "minecraft:command_block{auto:1b,Command:\"probe-who block\"}"
    t.check("a command block", "block", got := who("block", f"setblock {x} {y} {z} {block}"), str(got).startswith("block"))
    # The same rights as a command block.
    t.equal("a function of the tick is not the console", "other with rights", who("tick", "list"))
    starts = "probe-who function" if t.broken_by("the console runs it itself") else t.server.vanilla("function probe:who")
    t.equal("nor one that the console starts", "other with rights", who("function", starts, t.server.run))
    t.equal("one of a player is the player", "player with rights", who("function", "function probe:who", bot.command))


@test(broken={"no permission is taken": "without the right"})
def commands_rights(t):
    """The permissions of plugins decide about the commands of the server."""
    bot = t.bot("Right")
    t.like("no right, no command", "nknown", bot.command("seed", "Seed|nknown"))
    t.server.probe(f"grant {bot.name} minecraft.command.seed")
    t.like("with the right", "Seed", bot.command("seed", "Seed|nknown"))
    t.equal("the client learns it", ["seed"], bot.knows("seed"))
    if not t.broken_by("no permission is taken"):
        t.server.probe(f"ungrant {bot.name}")
    t.like("without the right", "nknown", bot.command("seed", "Seed|nknown"))
    t.like("everybody has this one", "waves$", bot.command("me waves", "waves$|nknown"))
    t.server.probe(f"deny {bot.name} minecraft.command.me")
    t.like("until a plugin takes it away", "nknown", bot.command("me waves", "waves$|nknown"))
    t.server.probe(f"ungrant {bot.name}")
    t.console(f"op {bot.name}")
    t.equal("the operator", True, t.server.probe(f"permission {bot.name} minecraft.command.seed"))
    t.like("may run it", "Seed", bot.command("seed", "Seed|nknown"))
    t.server.probe(f"op {bot.name} false")
    t.equal("not any more, by a plugin", False, t.server.probe(f"permission {bot.name} minecraft.command.seed"))
    t.like("the server says the same", "nknown", bot.command("seed", "Seed|nknown"))
    t.check("no line of an error", [], t.server.bad_lines(), not t.server.bad_lines())


@test(
    plugins=["LuckPerms"],
    broken={
        "nobody gives the right": "LuckPerms opens other commands",
        "nothing is denied": "LuckPerms takes a part of /phynix away",
    },
)
def commands_luckperms(t):
    """Every right from LuckPerms opens the commands of the server, but never /phynix."""
    bot = t.bot("Star")
    t.like("no right, no command", "nknown", bot.command("seed", "Seed|nknown"))
    if not t.broken_by("nobody gives the right"):
        t.like("LuckPerms gives all", "Set \\* to true", t.server.ask(f"lp user {bot.name} permission set * true", r"\[LP\].*Set"))
        t.equal("the client learns it", True, knows_soon(bot, "seed", True))
    t.like("LuckPerms opens other commands", "Seed", bot.command("seed", "Seed|nknown"))
    completed = bot.complete("/lp ")
    t.check("/lp completes", "user and more", completed, "user" in completed)
    if not t.server.is_paper:
        t.like("not /phynix", "unknown|Unknown", bot.command("phynix", "unknown|Unknown|Phynix"))
        t.equal("which the client does not know", [], bot.knows("phynix"))
    t.server.ask(f"lp user {bot.name} permission unset *", r"\[LP\].*nset")
    t.equal("the client forgets it", False, knows_soon(bot, "seed", False))
    if t.server.is_paper:
        return
    admin = t.bot("Chief", op=True)
    if not t.broken_by("nothing is denied"):
        t.server.ask(f"lp user {admin.name} permission set phynix.command.phynix.config false", r"\[LP\].*Set")
        knows_soon(admin, "phynix", True)
    completed = admin.complete("/phynix ")
    t.check("LuckPerms takes a part of /phynix away", "all but config", completed,
            "config" not in completed and "plugins" in completed)
    t.check("which then does nothing", "no setting", admin.command("phynix config list plugins", "."),
            not admin.since(0, "dialog"))
    mark = admin.mark()
    admin.command("phynix plugins", ".")
    t.equal("the other parts work", True, admin.wait("dialog", since=mark) is not None)


@test(only="phynix", plugins=["LuckPerms"], alone=True, broken={"nothing is set": "the whitelist is still on"})
def commands_after_a_restart(t):
    """Who is an operator, the names of the plugins, and a whitelist that a plugin turned on."""
    config = t.server.directory / "phynix.toml"
    if not t.broken_by("nothing is set"):
        t.server.probe("change-settings Hello 20 true SURVIVAL 0 20 false")
    t.need(t.equal("the server stops", True, t.server.stop() is not None))
    settings = re.sub(r"(?m)^default_op_level = .*", "default_op_level = 2", config.read_text())
    query = f'[networking.query]\nenabled = true\naddress = "127.0.0.1:{t.server.port}"\n'
    config.write_text(re.sub(r"\[networking\.query\]\n[^\[]*", query, settings))
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.equal("the whitelist is still on", True, t.server.probe("settings")["whitelist"])
    t.console("whitelist off")
    guest, admin = t.bot("Guest"), t.bot("Admin", op=True)
    t.like("everybody may use commands of level 2", "Seed", guest.command("seed", "Seed|nknown"))
    t.equal("but is no operator for plugins", False, t.server.probe(f"player {guest.name}")["op"])
    t.equal("whom /op made one is", True, t.server.probe(f"player {admin.name}")["op"])
    t.like("/phynix stays closed", "nknown", guest.command("phynix", "nknown|Phynix"))
    for name in ("plugins", "phynix plugins"):
        t.like(f"/{name} shows the Java plugins", "LuckPerms", t.server.ask(name, "LuckPerms"))
    t.like("a query too", "LuckPerms", asked(t.server.port))


def asked(port):
    """What the server answers to a full request of the query protocol."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.connect(("127.0.0.1", port))
        client.send(b"\xfe\xfd\x09\0\0\0\1")
        challenge = int(client.recv(64)[5:].rstrip(b"\0"))
        client.send(b"\xfe\xfd\0\0\0\0\1" + struct.pack(">i", challenge) + b"\0\0\0\0")
        return client.recv(4096).decode("latin-1").replace("\0", " ")
