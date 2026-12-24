"""The plugins that have to work before the first release. Every answer is a text or a state."""

import re
import time

from bots import SHIFT_CLICK
from testing import Broken, from_jar, test
from tests.blocks import slot

ESSENTIALS = ("EssentialsX", "EssentialsXChat", "EssentialsXSpawn")
ESSENTIALS_FILES = {
    "Essentials/config.yml": from_jar(
        "EssentialsX",
        "config.yml",
        {
            r"^  format: '<\{DISPLAYNAME\}> \{MESSAGE\}'$": "  format: '[T] {DISPLAYNAME}: {MESSAGE}'",
            # It would ask the internet.
            r"^update-check: true$": "update-check: false",
        },
    )
}
SURVIVAL, CREATIVE = 0, 1


def walk(bot, dx, dz):
    x, _, z = bot.position()
    return bot.do("walk", to=[x + dx, z + dz])["arrived"]


@test(
    plugins=["LuckPerms"],
    broken={
        "the permission is given at once": "refused while the permission is false",
        "the permission stays false": "works when the permission is true",
    },
)
def luckperms_permission(t):
    """A permission of LuckPerms decides about a vanilla command."""
    bot = t.bot("Perm")

    def permission(value):
        t.like(
            f"LuckPerms sets it to {value}",
            f"Set minecraft.command.gamemode to {value}",
            t.server.ask(f"lp user {bot.name} permission set minecraft.command.gamemode {value}", r"\[LP\].*Set"),
        )

    permission("true" if t.broken_by("the permission is given at once") else "false")
    bot.command(t.server.vanilla("gamemode creative"))
    time.sleep(1)
    t.equal("refused while the permission is false", SURVIVAL, bot.state()["game_mode"])
    permission("false" if t.broken_by("the permission stays false") else "true")
    deadline = time.monotonic() + 8
    while bot.state()["game_mode"] != CREATIVE and time.monotonic() < deadline:
        bot.command(t.server.vanilla("gamemode creative"))
        time.sleep(0.5)
    t.equal("works when the permission is true", CREATIVE, bot.state()["game_mode"])
    answer = t.server.probe(f"permission {bot.name} minecraft.command.gamemode")
    t.equal("the API says the same", not t.broken_by("the permission stays false"), answer)


@test(plugins=["LuckPerms"], broken={"nobody changes the op": "the op may, after /op"})
def luckperms_op(t):
    """/op and /deop with the permissions of LuckPerms in the player."""
    bot = t.bot("Op")
    t.equal("no op may not", False, t.server.probe(f"permission {bot.name} minecraft.command.gamemode"))
    if not t.broken_by("nobody changes the op"):
        t.console(f"op {bot.name}")
    t.equal("the op may, after /op", True, t.server.probe(f"permission {bot.name} minecraft.command.gamemode"))
    t.equal("Bukkit knows the op", True, t.server.probe(f"player {bot.name}").get("op"))
    t.console(f"deop {bot.name}")
    t.equal("not any more, after /deop", False, t.server.probe(f"permission {bot.name} minecraft.command.gamemode"))
    t.equal("the player's region ticks", t.ticking(bot), t.ticks(bot))


@test(
    plugins=ESSENTIALS,
    files=ESSENTIALS_FILES,
    alone=True,
    broken={
        "the home is set after the walk": "home is where it was set",
        "the player's file is lost": "home is there after a restart",
    },
)
def essentials_home(t):
    """/sethome and /home, also after a restart."""
    bot = t.bot("Home", op=True)
    home = bot.position()
    late = t.broken_by("the home is set after the walk")
    if not late:
        t.like("/sethome answers", "Home set to current location.", bot.command("sethome a", "Home set"))
    t.need(t.equal("walked 20 blocks", True, walk(bot, 20, 0)))
    if late:
        bot.command("sethome a", "Home set")

    def go_home():
        mark = bot.mark()
        bot.command("home a")
        teleport = bot.wait("teleport", since=mark)
        return teleport and teleport["position"]

    t.near("home is where it was set", home, go_home())
    t.need(t.equal("walked 5 blocks", True, walk(bot, 5, 0)))
    bot.leave()
    t.equal("the server stops", True, t.server.stop() is not None)
    if t.broken_by("the player's file is lost"):
        for file in t.server.plugins.glob("Essentials/userdata/*.yml"):
            file.unlink()
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.rejoin(bot)
    t.near("home is there after a restart", home, go_home())


@test(plugins=ESSENTIALS, files=ESSENTIALS_FILES, broken={"nobody vanishes": "the other one doesn't see the vanished"})
def essentials_vanish(t):
    """/vanish hides a player from the others, and shows him again."""
    # The plugin takes new players to the spawn a moment after they came.
    admin = t.bot("Hidden", op=True, moved_by_plugin=2)
    guest = t.bot("Seer", at=t.at(4), moved_by_plugin=2)

    def visible(expected):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            seen = {"player": guest.sees(admin.name), "tab list": guest.lists(admin.name)}
            if seen == expected:
                break
            time.sleep(0.2)
        return seen

    shown, hidden = {"player": True, "tab list": True}, {"player": False, "tab list": False}
    t.need(t.equal("the other one sees him first", shown, visible(shown)))
    if not t.broken_by("nobody vanishes"):
        t.like("/vanish answers", "Vanish for .*: enabled", admin.command("vanish", "Vanish"))
    t.equal("the other one doesn't see the vanished", hidden, visible(hidden))
    admin.command("vanish", "Vanish")
    t.equal("the other one sees him again", shown, visible(shown))


@test(plugins=ESSENTIALS, files=ESSENTIALS_FILES, broken={"nobody clicks": "the item is with the admin"})
def essentials_invsee(t):
    """An item that is taken out of /invsee is gone in the other inventory."""
    admin, guest = t.bot("Admin", op=True), t.bot("Owner", at=t.at(4))
    t.give(guest, 5, 10)
    t.need(t.equal("the other one has the items", {5: 10}, guest.marks()))
    mark = admin.mark()
    admin.command(f"invsee {guest.name}")
    t.need(t.equal("a window opens", True, admin.wait("window_opened", since=mark) is not None))
    slots = admin.window()["slots"]
    item = next((slot for slot, item in enumerate(slots[:36]) if item and item["count"] == 10), None)
    t.need(t.check("the window shows the items", "10 stone", slots[:36], item is not None))
    if not t.broken_by("nobody clicks"):
        admin.click(item, mode=SHIFT_CLICK)
    admin.close()
    guest.sync()
    t.equal("the item is with the admin", {5: 10}, admin.marks())
    t.equal("the item is gone from the other one", {}, guest.marks())


@test(plugins=["EssentialsX"], broken={"the player asks for nothing": "the kit"})
def essentials_kit_and_trash(t):
    """A kit arrives once, and only what lies in the window of /trash is gone when it closes."""
    bot = t.bot("Tidy", op=True)
    slots = lambda: sorted(t.server.probe(f"slots player:{bot.name}").values())
    bot.sync()
    if not t.broken_by("the player asks for nothing"):
        bot.command("kit tools", "tools|kit")
    bot.sync()
    kit = slots()
    t.check("the kit", "a pickaxe and more", kit, any("pickaxe" in item for item in kit) and len(kit) > 1)
    t.equal("the client has it, too", len(kit), sum(item is not None for item in bot.state()["inventory"]))
    mark = bot.mark()
    bot.command("trash")
    t.need(t.check("the window opens", "a window", bot.window(), bot.wait("window_opened", since=mark) is not None))
    window = bot.window()["slots"]
    mine = [slot for slot in range(len(window) - 36, len(window)) if window[slot]]
    bot.click(mine[0], mode=SHIFT_CLICK)
    bot.sync()
    t.equal("one item lies in the window", len(kit) - 1, len(slots()))
    bot.close()
    bot.sync()
    t.equal("only that one is gone", (len(kit) - 1, len(kit) - 1),
            (len(slots()), sum(item is not None for item in bot.state()["inventory"])))


@test(plugins=["EssentialsX"], broken={"the plugin does nothing": "the plugin heals each time"})
def essentials_condition(t):
    """Health, food and experience, changed by the game and by a plugin in turns. Neither undoes the other."""
    bot = t.bot("Patient", op=True)
    # EssentialsX protects who is new for a moment.
    time.sleep(5)
    # WorldGuard has a /heal and a /god too.
    plugin = lambda command: t.broken_by("the plugin does nothing") or t.server.run(f"essentials:{command}")
    value = lambda name: float(t.query(f"data get entity {bot.name} {name}", r"entity data: ([\d.]+)").rsplit(" ", 1)[1].rstrip("f"))
    t.console(f"clear {bot.name}", "gamerule minecraft:natural_health_regeneration false")
    hurt, healed = [], []
    for _ in range(6):
        t.console(f"damage {bot.name} 7 minecraft:magic")
        hurt.append(value("Health"))
        plugin(f"heal {bot.name}")
        healed.append(value("Health"))
        # After a hit the next one counts only as far as it is harder.
        time.sleep(0.7)
    t.equal("each damage counts", [13.0] * 6, hurt)
    t.equal("the plugin heals each time", [20.0] * 6, healed)
    t.console("gamerule minecraft:natural_health_regeneration true")

    t.console(f"effect give {bot.name} minecraft:hunger 60 200")
    fed = []
    for _ in range(4):
        # The plugin fills the saturation too, which goes first.
        time.sleep(3)
        hungry = value("foodLevel")
        plugin(f"feed {bot.name}")
        fed.append(hungry < value("foodLevel"))
    t.equal("the plugin feeds who goes on getting hungry", [True] * 4, fed)
    t.console(f"effect clear {bot.name}")

    for _ in range(30):
        t.console(f"experience add {bot.name} 10 points")
        plugin(f"exp give {bot.name} 10")
    level = lambda what: int(t.query(f"experience query {bot.name} {what}", r"has (\d+) experience").split(" has ")[1].split()[0])
    # 550 points make 20 levels.
    t.equal("no experience is lost", (20, 50), (level("levels"), level("points")))

    plugin(f"god {bot.name} enable")
    t.console(f"damage {bot.name} 5 minecraft:magic")
    t.equal("the plugin forbids the damage", 20.0, value("Health"))
    plugin(f"god {bot.name} disable")
    time.sleep(0.7)
    t.console(f"damage {bot.name} 5 minecraft:magic")
    t.equal("and allows it again", 15.0, value("Health"))


@test(plugins=["worldedit-bukkit", "worldguard-bukkit"], broken={"no region": "hits by place"})
def worldguard_fight_on_the_move(t):
    """Two players fight and change between a peaceful place and one far away, which other threads tick."""
    owner, guest = t.bot("Knight", op=True), t.bot("Squire", at=t.at(1))
    time.sleep(5)
    if not t.broken_by("no region"):
        owner.command(f"/pos1 {t.x - 7},{t.y - 3},{t.z - 7}", "position set")
        owner.command(f"/pos2 {t.x + 7},{t.y + 10},{t.z + 7}", "position set")
        t.like("/rg define answers", "A new region has been made named", owner.command(f"rg define peace{t.number}", "region"))
        t.like("/rg flag answers", "flag pvp set", owner.command(f"rg flag peace{t.number} pvp deny", "flag pvp|rror"))
    health = lambda: t.query(f"data get entity {owner.name} Health", r"entity data: (.*)")
    t.console(f"effect give {owner.name} minecraft:instant_health 1 5")
    hits = []
    for turn in range(8):
        far = 2000 * (turn % 2)
        t.put(owner, t.at(far))
        t.put(guest, t.at(far + 1))
        guest.sync()
        time.sleep(0.7)
        seen = next((e for e in guest.entities("player") if e["name"] == owner.name), None)
        t.need(t.check("the other one is in sight", "a player", seen, seen))
        before = health()
        guest.do("attack", entity=seen["id"])
        guest.sync()
        hits.append(health() != before)
        t.console(f"effect give {owner.name} minecraft:instant_health 1 5")
    t.equal("hits by place", [False, True] * 4, hits)


@test(plugins=ESSENTIALS, files=ESSENTIALS_FILES, broken={"another sum": "/balance shows the money"})
def essentials_money(t):
    """The economy of EssentialsX, set by the console and read by the player."""
    bot = t.bot("Rich", op=True)
    t.server.run(f"eco set {bot.name} {50 if t.broken_by('another sum') else 100}")
    t.like("/balance shows the money", r"Balance: \$100\b", bot.command("balance", "Balance"))


@test(plugins=ESSENTIALS, files=ESSENTIALS_FILES, broken={"nobody writes": "the others read the format of the plugin"})
def essentials_chat(t):
    """The chat format of a plugin reaches the other players."""
    writer, reader = t.bot("Writer"), t.bot("Reader", at=t.at(4))
    since = reader.mark()
    if not t.broken_by("nobody writes"):
        writer.do("chat", text="hi")
    t.equal("the others read the format of the plugin", f"[T] {writer.name}: hi", reader.heard(": hi$", since))


@test(plugins=ESSENTIALS, files=ESSENTIALS_FILES, broken={"no spawn is set": "respawns at the spawn"})
def essentials_spawn(t):
    """/setspawn decides where a dead player appears."""
    bot = t.bot("Spawn", at=t.at(20, 20), op=True)
    spawn = bot.position()
    if not t.broken_by("no spawn is set"):
        t.like("/setspawn answers", "Spawn location set for group", bot.command("setspawn", "Spawn location"))
    t.put(bot, t.at())
    since = bot.mark()
    t.console(f"kill {bot.name}")
    t.need(t.equal("the bot dies", True, bot.wait("death", since=since) is not None))
    since = bot.mark()
    bot.do("respawn")
    teleport = bot.wait("teleport", since=since)
    t.near("respawns at the spawn", spawn, teleport and teleport["position"])


@test(
    plugins=["Vault", "LuckPerms", "EssentialsX"],
    broken={
        "no economy plugin": Broken("the economy is EssentialsX", without=["EssentialsX"]),
        "no permission plugin": Broken("permissions are LuckPerms", without=["LuckPerms"]),
    },
)
def vault_services(t):
    """Vault finds the services of the other plugins."""
    since = t.server.mark()
    t.server.ask("vault-info", "Chat:")
    said = "\n".join(t.server.said(since))
    t.like("the economy is EssentialsX", r"Economy: .*EssentialsX Economy", said)
    t.like("permissions are LuckPerms", r"Permission: .*LuckPerms", said)
    t.like("chat is LuckPerms", r"Chat: .*LuckPerms", said)


@test(plugins=["PlaceholderAPI"], broken={"another expansion": "the expansion of a plugin answers"})
def placeholder(t):
    """A placeholder that a plugin registers."""
    bot = t.bot("Papi")
    name = "unknown" if t.broken_by("another expansion") else "phynix"
    said = t.server.ask(f"papi parse {bot.name} is=%{name}_name%", "is=")
    t.equal("the expansion of a plugin answers", f"is={bot.name}", said[said.find("is=") :])


def box(t):
    """The blocks between the two corners that the WorldEdit tests use."""
    return [t.at(dx, dz) for dx in range(4) for dz in range(4)]


def select(t, bot):
    """Both corners by where the bot stands, as players do it."""
    t.like("//pos1 answers", "First position set to", bot.command("/pos1", "position set"))
    t.need(t.equal("walked to the other corner", True, walk(bot, 3, 3)))
    t.like("//pos2 answers", "Second position set to", bot.command("/pos2", "position set"))


@test(
    plugins=["worldedit-bukkit"],
    broken={"nothing is set": "every block is stone", "no undo": "the blocks are back"},
)
def worldedit_set(t):
    """//set and //undo between two positions."""
    bot = t.bot("Edit", op=True)
    select(t, bot)
    stone, air = ["minecraft:stone"] * 16, ["minecraft:air"] * 16
    if not t.broken_by("nothing is set"):
        t.like("//set answers", "Operation completed", bot.command("/set stone", "Operation completed|error|Error"))
    time.sleep(1)
    t.equal("every block is stone", stone, bot.blocks(box(t)))
    t.equal("the server has stone too", True, t.server_block(t.at(1, 1), "minecraft:stone"))
    if not t.broken_by("no undo"):
        t.like("//undo answers", "Undid 1 available edit", bot.command("/undo", "Undid|error|Error|othing"))
    time.sleep(1)
    t.equal("the blocks are back", air, bot.blocks(box(t)))
    t.equal("the server has air again", True, t.server_block(t.at(1, 1), "minecraft:air"))
    supported = [line for line in t.server.process.lines if "not fully support" in line]
    t.equal("WorldEdit has an adapter for this version", [], supported)


@test(plugins=["worldedit-bukkit"], broken={"no undo": "the chest has its items again"})
def worldedit_chest(t):
    """//set over a filled chest, and //undo brings the items back."""
    bot = t.bot("Chest", op=True)
    t.chest(t.at(1, 1), mark=3, count=100)
    select(t, bot)
    t.like("//set answers", "Operation completed", bot.command("/set stone", "Operation completed|error|Error"))
    t.equal("the chest is stone", "minecraft:stone", bot.wait_block(*t.at(1, 1), "minecraft:stone"))
    items = bot.entities("item")
    t.equal("no item fell out", [], items)
    if not t.broken_by("no undo"):
        t.like("//undo answers", "Undid 1 available edit", bot.command("/undo", "Undid|error|Error|othing"))
    x, y, z = t.at(1, 1)
    said = t.query(f"data get block {x} {y} {z} Items", "block data|not a block|Found no|no elements")
    t.equal("the chest has its items again", 100, sum(map(int, re.findall(r"count: (\d+)", said))))


@test(
    plugins=["worldedit-bukkit", "worldguard-bukkit"],
    broken={"no region": "breaking is refused", "the owner isn't in it": "the owner can break"},
)
def worldguard_region(t):
    """What a stranger may not do in a region, each first without the region."""
    owner, guest = t.bot("Lord", op=True), t.bot("Thief", at=t.at(2, 2))
    # EssentialsX gives a new player tools, and no fights in the first five seconds.
    time.sleep(5)
    t.console(f"clear {guest.name}")
    t.give(guest, 1, 64)
    t.chest(t.at(4, 2))

    def everything(prefix):
        """What the guest and things from outside can change right now."""
        result, texts = {}, {}
        t.put(guest, t.at(2, 2))

        def act(name, action, changed):
            since = guest.mark()
            action()
            guest.sync()
            time.sleep(0.5)
            result[name] = changed()
            texts[name] = [event["text"] for event in guest.since(since, "chat")]

        def broken():
            return guest.block(*t.at(3, 3, -1)) == "minecraft:air" and t.server_block(t.at(3, 3, -1), "minecraft:air")

        t.console("setblock {} {} {} minecraft:dirt".format(*t.at(3, 3, -1)))
        act("break", lambda: guest.do("dig", at=t.at(3, 3, -1), ticks=30), broken)
        t.console("setblock {} {} {} minecraft:dirt".format(*t.at(3, 3, -1)), "setblock {} {} {} minecraft:air".format(*t.at(3, 2)))
        guest.hold(0)
        act("place", lambda: guest.do("use_on", at=t.at(3, 2, -1), face=1),
            lambda: t.server_block(t.at(3, 2), "minecraft:stone"))
        window = []
        act("open", lambda: window.append(guest.open(*t.at(4, 2), seconds=2)), lambda: window[0] is not None)
        guest.close()
        lever = "minecraft:lever[face=floor,facing=north,powered={}]"
        t.console("setblock {} {} {} {}".format(*t.at(3, 2), lever.format("false")))
        act("use", lambda: guest.do("use_on", at=t.at(3, 2), face=1), lambda: t.server_block(t.at(3, 2), lever.format("true")))
        t.put(owner, t.at(1, 3))
        time.sleep(4)  # EssentialsX protects who was teleported.
        t.console("gamerule minecraft:natural_health_regeneration false")

        def owner_health():
            return t.query(f"data get entity {owner.name} Health", r"entity data: (.*)")

        unhurt = owner_health()
        seen = next(e for e in guest.entities("player") if e["name"] == owner.name)
        act("hit", lambda: guest.do("attack", entity=seen["id"]), lambda: owner_health() != unhurt)
        t.console("gamerule minecraft:natural_health_regeneration true")
        tag = f"cow{t.number}{prefix}"
        x, y, z = t.at(3, 1)
        t.console(f"summon minecraft:cow {x}.5 {y} {z}.5 {{NoAI:1b,Tags:[\"{tag}\"]}}")
        time.sleep(1)
        near = [e for e in guest.entities("cow") if abs(e["position"][0] - x) < 1.5 and abs(e["position"][2] - z) < 1.5]

        def health():
            said = t.query(f"data get entity @e[tag={tag},limit=1] Health", r"entity data|No entity")
            return not re.search(r" 10(\.0)?f", said)  # Paper writes 10.0f.

        act("attack", lambda: guest.do("attack", entity=near[0]["id"]), health)
        t.console(f"kill @e[tag={tag}]")
        # A piston outside pushes a block over the border at x + 7.
        (x, y, z), border = t.at(6, 6), t.at(7, 6)
        t.console(
            f"setblock {x - 2} {y} {z} minecraft:air",
            "setblock {} {} {} minecraft:air".format(*t.at(8, 6)),
            "setblock {} {} {} minecraft:air".format(*border),
            "setblock {} {} {} minecraft:oak_planks".format(*t.at(8, 6)),
            "setblock {} {} {} minecraft:piston[facing=west]".format(*t.at(9, 6)),
        )
        act("piston", lambda: t.console("setblock {} {} {} minecraft:redstone_block".format(*t.at(10, 6))),
            lambda: t.server_block(border, "minecraft:oak_planks"))
        t.console("setblock {} {} {} minecraft:air".format(*t.at(10, 6)), "setblock {} {} {} minecraft:air".format(*t.at(9, 6)))
        # TNT outside, one block from the border.
        t.console("setblock {} {} {} minecraft:glass".format(*t.at(7, -1)))
        x, y, z = t.at(9, -1)
        act("tnt", lambda: (t.console(f"summon minecraft:tnt {x}.0 {y} {z}.5 {{fuse:1}}"), time.sleep(1)),
            lambda: t.server_block(t.at(7, -1), "minecraft:air"))

        # What a tool makes of a block is no other block that somebody places.
        log = t.at(3, 3, -1)
        t.console("setblock {} {} {} minecraft:oak_log".format(*log))
        slot(t, guest, "iron_axe")
        act("strip", lambda: guest.do("use_on", at=log, face=1), lambda: t.server_block(log, "minecraft:stripped_oak_log"))
        # What a dispenser shoots has no owner but the block.
        pot, (x, y, z) = t.at(6, 4), t.at(8, 4)
        t.console("setblock {} {} {} minecraft:decorated_pot".format(*pot),
                  f'setblock {x} {y} {z} minecraft:dispenser[facing=west]{{Items:[{{Slot:0b,id:"minecraft:arrow",count:1}}]}}')
        act("shot", lambda: (t.console(f"setblock {x + 1} {y} {z} minecraft:redstone_block"), time.sleep(1)),
            lambda: not t.server_block(pot, "minecraft:decorated_pot"))
        t.console(f"fill {x - 2} {y} {z} {x + 1} {y} {z} minecraft:air")
        # Sand that starts outside, and an item that a rod takes away.
        x, y, z = t.at(8, -4)
        sand = f"fill {x - 6} {y} {z - 1} {x} {y + 1} {z + 1} minecraft:air replace minecraft:sand"
        block = f'{{BlockState:{{Name:"minecraft:sand"}},Time:1,Motion:[-0.35,0.3,0.0]}}'
        act("sand", lambda: (t.console(f"summon minecraft:falling_block {x}.5 {y + 1} {z}.5 {block}"), time.sleep(2)),
            lambda: "uccessfully" in t.query(sand, "uccessfully|No blocks"))
        x, y, z = t.at(2, -5)
        t.console("kill @e[type=item]", f'summon minecraft:item {x}.5 {y} {z}.5 {{Item:{{id:"minecraft:diamond",count:3}}}}')
        t.put(guest, t.at(-1, -5))
        slot(t, guest, "fishing_rod")
        guest.do("look", yaw=-90, pitch=24)
        act("fish", lambda: (guest.do("use"), time.sleep(1.2), guest.do("use"), time.sleep(0.5)),
            lambda: "failed" in t.query(f"execute if entity @e[type=item,x={x}.5,y={y},z={z}.5,distance=..0.4]", "Test (passed|failed)"))
        slot(t, guest, "stone", 64)
        return result, texts

    names = ("break", "place", "open", "use", "hit", "attack", "piston", "tnt", "strip", "shot", "sand", "fish")
    before, _ = everything("a")
    t.need(t.equal("everything works without a region", dict.fromkeys(names, True), before))
    if not t.broken_by("no region"):
        owner.command(f"/pos1 {t.x - 7},{t.y - 3},{t.z - 7}", "position set")
        owner.command(f"/pos2 {t.x + 7},{t.y + 10},{t.z + 7}", "position set")
        member = "" if t.broken_by("the owner isn't in it") else f" {owner.name}"
        t.like("/rg define answers", "A new region has been made named", owner.command(f"rg define test{t.number}{member}", "region"))
        t.like("/rg flag answers", "flag pvp set", owner.command(f"rg flag test{t.number} pvp deny", "flag pvp|error|Error"))
    after, texts = everything("b")
    for name, verb in zip(names, ("break", "place", "open", "use", None, "hurt") + (None,) * 6):
        noun = {"break": "breaking", "place": "placing", "open": "opening", "use": "using a lever", "hit": "hitting a player", "attack": "attacking"}.get(name, f"a {name} from outside")
        t.equal(f"{noun} is refused", False, after[name])
        if verb:
            t.like(f"the text for {noun}", r"Hey! Sorry, but you can't .* that( block)? here\.", texts[name])
    t.console(f"deop {owner.name}", "setblock {} {} {} minecraft:dirt".format(*t.at(1, 3, -1)))
    t.put(owner, t.at(1, 2))
    owner.do("dig", at=t.at(1, 3, -1), ticks=30)
    t.equal("the owner can break", "minecraft:air", owner.wait_block(*t.at(1, 3, -1), "minecraft:air"))
