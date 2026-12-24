"""What a plugin reads from the world is there, and what it writes arrives, at the clients too."""

import shutil
import time

from bots import Bot
from testing import test
from tests.events import normal

FENCE = "minecraft:oak_fence[east={},north=false,south=false,waterlogged=false,west={}]"


def place(position):
    return "world " + " ".join(str(part) for part in position)


@test(broken={"the plugin places no lamp": "the client sees the lamp"})
def blocks_of_a_plugin(t):
    """Blocks with and without physics, light, heights and biomes."""
    bot = t.bot("Viewer")
    ask = t.server.probe
    left, right = t.at(3, 0), t.at(4, 0)
    ask(f"set-block {place(left)} minecraft:oak_fence")
    ask(f"set-block {place(right)} minecraft:oak_fence")
    t.equal("a fence joins the new one", FENCE.format("true", "false"), ask(f"block {place(left)}"))
    ask(f"set-block-only {place(right)} minecraft:air")
    t.equal("without physics it stays joined", FENCE.format("true", "false"), ask(f"block {place(left)}"))

    lamp = t.at(3, 3, 2)
    if not t.broken_by("the plugin places no lamp"):
        ask(f"set-block {place(lamp)} minecraft:glowstone")
    t.equal("the client sees the lamp", "minecraft:glowstone", bot.wait_block(*lamp, "minecraft:glowstone"))
    time.sleep(1)
    for name, position in {"over": t.at(3, 3, 3), "under": t.at(3, 3), "beside": t.at(5, 3)}.items():
        t.same_as_paper(f"light and heights {name} the lamp", ask(f"block-values {place(position)}"))
    under = ask(f"block-values {place(t.at(3, 3))}")
    t.equal("the lamp shines two blocks down", 13, under.get("block light"))
    t.equal("the lamp is the highest block", lamp[1], under.get("WORLD_SURFACE"))

    water = t.at(6, 6)
    ask(f"set-block {place(water)} minecraft:water")
    values = ask(f"block-values {place(water)}")
    t.equal("water counts for one height", [water[1], water[1] - 1], [values.get("MOTION_BLOCKING"), values.get("OCEAN_FLOOR")])
    ask(f"set-block {place(water)} minecraft:air")

    there = place(t.at(8, 8))
    t.equal("the new biome", "desert", ask(f"set-biome {there} desert"))
    t.equal("the server uses it", True, "passed" in t.query(
        "execute if biome {} {} {} minecraft:desert".format(*t.at(8, 8)), "Test (passed|failed)"))


@test(broken={"the sign is empty": "a plugin reads what a command wrote"})
def block_entities_of_a_plugin(t):
    """A chest that a player has open, a sign with two sides, and the data that plugins store on them."""
    bot = t.bot("Owner")
    ask = t.server.probe
    chest, sign = t.at(2, 0), t.at(3, 2)
    t.console("setblock {} {} {} minecraft:chest{{Items:[{{Slot:3b,id:\"minecraft:dirt\",count:7}}]}}".format(*chest))
    t.equal("the chest of a command", {"3": "7 dirt"}, ask(f"container {place(chest)}"))
    t.need(t.equal("the player opens it", True, bool(bot.open(*chest))))
    t.equal("a plugin adds an item", {"3": "7 dirt", "5": "9 gold_ingot"}, ask(f"container-set {place(chest)} 5 gold_ingot 9"))
    time.sleep(0.5)
    slots = bot.window()["slots"]
    t.like("the player sees it in the open window", "gold_ingot", slots[5])
    bot.click(5, mode=1)
    bot.close()
    time.sleep(0.5)
    t.equal("the player has taken it, once", {"3": "7 dirt"}, ask(f"container {place(chest)}"))

    t.equal("a plugin stores data on the chest", True, ask(f"tile-data-set {place(chest)} shop owner Alex"))
    ask(f"tile-data-set {place(chest)} lock owner Steve")
    t.equal("both are there", {"lock:owner": "Steve", "shop:owner": "Alex"}, ask(f"tile-data {place(chest)}"))
    t.equal("the items stay", {"3": "7 dirt"}, ask(f"container {place(chest)}"))

    ask(f"container-touch {place(chest)} 3 4")
    t.like("a change without a notice arrives too", "count: 4", t.query("data get block {} {} {}".format(*chest), "Items.*|has the following.*"))
    t.equal("with the data", "yes", ask(f"tile-data {place(chest)}").get("shop:touched"))
    ask(f"container-touch {place(chest)} 3 7")

    ask(f"container-keep {place(chest)}")
    t.console("item replace block {} {} {} container.3 with minecraft:dirt 2".format(*chest))
    t.equal("a kept inventory shows what is there now", {"3": "2 dirt"}, ask("container-kept"))
    time.sleep(0.2)
    ask("container-kept-amount 3 6")
    t.equal("and what a plugin changes in it arrives", {"3": "6 dirt"}, ask(f"container {place(chest)}"))
    listener = t.server.when("BlockPhysicsEvent", f"block {place(chest)}")
    ask(f"container-amount-between {place(chest)} {place(t.at(6, 6))} 3 5")
    ask(f"stop {listener}")
    t.like("an event in between loses nothing", "count: 5", t.query("data get block {} {} {}".format(*chest), "Items.*|has the following.*"))
    ask("container-kept-amount 3 7")

    text = "" if t.broken_by("the sign is empty") else "written"
    t.console("setblock {} {} {} minecraft:oak_sign{{back_text:{{messages:[\"{}\",\"\",\"\",\"\"]}}}}".format(*sign, text))
    t.equal("a plugin reads what a command wrote", {"front": "", "back": "written"}, ask(f"sign {place(sign)}"))
    t.equal("a plugin writes the front", True, ask(f"sign-set {place(sign)} FRONT hello there"))
    t.like("the server has it", "hello there", t.query("data get block {} {} {} front_text".format(*sign), "front_text|has the following"))
    t.equal("both sides", {"front": "hello there", "back": "written"}, ask(f"sign {place(sign)}"))

    values = ask("chunk-values world {} {}".format(chest[0] >> 4, chest[2] >> 4))
    names = [tile.split()[0] for tile in values.get("tiles", [])]
    t.equal("the chunk lists both", ["chest", "oak_sign"], sorted(names))
    ask(f"set-block {place(chest)} minecraft:stone")
    ask(f"set-block {place(chest)} minecraft:chest")
    t.equal("a new chest is empty", [{}, {}], [ask(f"container {place(chest)}"), ask(f"tile-data {place(chest)}")])


@test(alone=True, broken={"nobody writes": "the block far away is still there after a restart"})
def chunks_of_a_plugin(t):
    """Chunks that no player is near: asked, loaded, written and kept over a restart."""
    ask = t.server.probe
    new, far = "world 700 700", (16000, t.y, 16000)
    unknown = {"generated": False, "loaded": False}
    t.equal("a chunk nobody has been in", unknown, ask(f"chunk-values {new}"))
    t.equal("it is not generated for a question", False, ask(f"load-chunk {new} false"))
    ask(f"load-chunk-async {new} false")
    time.sleep(1)
    t.equal("nor for one that can wait", ["nothing"], ask("chunk-arrived"))
    t.equal("nothing has changed", unknown, ask(f"chunk-values {new}"))
    ask(f"load-chunk-async {new} true")
    deadline = time.monotonic() + 15
    while not (arrived := ask("chunk-arrived")) and time.monotonic() < deadline:
        time.sleep(0.2)
    t.equal("now it comes, on the main thread", ["700 700"], arrived)
    t.equal("and is generated", True, ask(f"chunk-values {new}").get("generated"))

    ask("load-chunk world 900 900 true")
    t.equal("a chunk that nobody needs unloads", False,
            (ask("unload-chunk world 900 900"), time.sleep(0.5), ask("chunk-loaded world 900 900"))[2])
    bot = t.bot("Viewer")
    here = [int(part) >> 4 for part in bot.position()[::2]]
    t.equal("one with a player does not", False, ask(f"unload-chunk world {here[0]} {here[1]}"))
    # First everything has to be there that the client gets anyway.
    mark = bot.mark()
    while bot.wait("chunk", since=mark, seconds=3):
        mark = bot.mark()
    t.equal("a chunk is sent again", [True, 1], [ask(f"refresh-chunk world {here[0]} {here[1]}"), bool(bot.wait("chunk", since=mark)) and len(bot.since(mark, "chunk"))])
    t.equal("but not one that is not loaded", False, ask("refresh-chunk world 950 950"))

    t.equal("a block far away", "minecraft:grass_block[snowy=false]", ask(f"block world {far[0]} {far[1] - 1} {far[2]}"))
    if not t.broken_by("nobody writes"):
        ask(f"set-block {place(far)} minecraft:chest")
        ask(f"container-set {place(far)} 0 diamond 3")
        ask(f"tile-data-set {place(far)} shop owner Alex")
        ask("chunk-data-set world 1000 1000 shop owner Alex")
        ask("world-data-set world shop owner Alex")
    t.equal("how long players were in a chunk", 4000, ask("inhabited world 1000 1000 4000"))
    values = ask("chunk-values world 1000 1000 load")
    # The light around the new chest takes a moment.
    for _ in range(3):
        if values.get("other than in the snapshot"):
            time.sleep(0.5)
            values = ask("chunk-values world 1000 1000 load")
    # How long a chunk stays that nobody needs is up to the server.
    t.same_as_paper("a whole chunk", {key: value for key, value in values.items() if key != "loaded"})
    t.equal("the snapshot says the same as the chunk", [], values.get("other than in the snapshot"))
    t.equal("the chunk is in the list", True, values.get("in the list"))
    t.server.stop()
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.equal("the block far away is still there after a restart", {"0": "3 diamond"}, ask(f"container {place(far)}"))
    t.equal("with the data of the plugin", {"shop:owner": "Alex"}, ask(f"tile-data {place(far)}"))
    t.equal("and its data on the chunk", {"shop:owner": "Alex"}, ask("chunk-data world 1000 1000"))
    t.equal("and on the world", {"shop:owner": "Alex"}, ask("world-data world"))
    t.equal("a bed is no block entity", [], (
        t.console("setblock {} {} {} minecraft:white_bed".format(*far)), ask("chunk-values world 1000 1000").get("tiles", []))[1])


@test(plugins=["WorldEdit"], broken={"nobody edits": "the client sees the edit"})
def worldedit(t):
    """Set, replace, undo and copy a chest, with WorldEdit's own way into the chunks."""
    bot = t.bot("Builder")
    # From the console: which player may use WorldEdit is not what this test is about.
    edit = lambda command, answer: t.like(command, answer, t.server.ask(f"//{command}", answer))
    first, last = t.at(3, 3), t.at(8, 8, 3)
    edit("world world", "world override to world")
    edit(f"pos1 {','.join(map(str, first))}", "First position set")
    edit(f"pos2 {','.join(map(str, last))}", "Second position set")
    if not t.broken_by("nobody edits"):
        edit("set stone", "144 blocks")
    t.equal("the client sees the edit", "minecraft:stone", bot.wait_block(*last, "minecraft:stone"))
    t.equal("the server has it", True, t.server_block(first, "minecraft:stone"))
    values = t.server.probe(f"block-values {place(t.at(5, 5, 1))}")
    t.equal("the light follows", [0, last[1]], [values.get("sky light"), values.get("WORLD_SURFACE")])
    edit("undo", "Undid")
    t.equal("the client sees the undo", "minecraft:air", bot.wait_block(*last, "minecraft:air"))

    chest = t.at(5, 5)
    t.chest(chest, mark=4, count=70)
    edit("copy", "144 blocks")
    edit("set air", "144 blocks")
    t.equal("the chest is gone", True, t.server_block(chest, "minecraft:air"))
    edit("paste -o", "pasted")
    t.equal("the pasted chest", {"0": "64 stone", "1": "6 stone"}, t.server.probe(f"container {place(chest)}"))
    edit("setbiome desert", "Biomes were changed")
    t.equal("the biome", "desert", t.server.probe(f"block-values {place(chest)}").get("biome"))
    edit("undo", "Undid")
    t.equal("the old biome", "plains", t.server.probe(f"block-values {place(chest)}").get("biome"))


@test(alone=True, broken={"the plugin leaves the time": "the time that the plugin sets"})
def settings_of_a_plugin(t):
    """Time, weather, rules, difficulty, border and spawn from a plugin, and the events about them."""
    bot = t.bot("Viewer", op=True)
    ask = t.server.probe
    settings = lambda: ask("world-settings world")
    ask("record 8 TimeSkipEvent WeatherChangeEvent ThunderChangeEvent SpawnChangeEvent LightningStrikeEvent WorldSaveEvent")
    t.same_as_paper("the sea level", ask("sea-level world"))
    t.same_as_paper("the border at first", settings()["border"])

    t.equal("a rule", True, ask("rule world advance_time false"))
    t.like("the server has it", "false", t.query("gamerule minecraft:advance_time", "advance_time.*"))
    if not t.broken_by("the plugin leaves the time"):
        ask("world-set world setTime 6000")
    t.like("the time that the plugin sets", "6000", str(settings()["time"]))
    t.equal("the light at noon", [15, 15], ask(f"light {place(t.at(3, 3))}"))
    ask("world-set world setTime 18000")
    time.sleep(0.3)
    t.equal("and at night", [4, 15], ask(f"light {place(t.at(3, 3))}"))
    ask("world-set world setTime 6000")
    t.console("time add 500")
    t.equal("and what a command adds", 6500, settings()["time"])
    run = t.server.when("TimeSkipEvent", "cancel")
    t.console("time add 1000")
    ask("world-set world setTime 100")
    ask(f"stop {run}")
    t.equal("a plugin keeps the time", 6500, settings()["time"])

    mark = bot.mark()
    ask("world-set world setStorm true")
    ask("world-set world setWeatherDuration 5000")
    values = settings()
    t.equal("it rains", [True, False, False], [values["storm"], values["thunder"], values["clear"]])
    t.at_least("for as long as the plugin says", 4000, values["weather ends"])
    # The other server mixes up the two.
    t.equal("the client hears of the rain", True, bool(bot.wait("rain starts", since=mark) or bot.wait("rain ends", since=mark)))
    t.console("weather thunder")
    t.equal("a command brings thunder", [True, True], [settings()["storm"], settings()["thunder"]])
    run = t.server.when("WeatherChangeEvent", "cancel")
    t.console("weather clear")
    t.equal("a plugin keeps the rain", [True, False], [settings()["storm"], settings()["thunder"]])
    ask(f"stop {run}")
    t.console("weather clear")
    t.equal("until it may end", False, settings()["storm"])

    ask("world-set world setDifficulty HARD")
    t.like("the difficulty", "Hard", t.query("difficulty", "difficulty is \\w+"))
    ask("rule world random_tick_speed 7")
    t.console("gamerule minecraft:keep_inventory true")
    values = settings()
    t.equal("rules of both", [7, True], [values["rule random_tick_speed"], values["rule keep_inventory"]])

    mark = bot.mark()
    t.equal("the border", [t.x, t.z, 200, 0.5, 3, 7, 300], ask(f"border-set world setCenter {t.x} {t.z}") and [
        ask("border-set world setSize 200"), ask("border-set world setDamageAmount 0.5"),
        ask("border-set world setDamageBuffer 3"), ask("border-set world setWarningDistance 7")][-1])
    t.equal("the client sees it", True, bool(bot.wait("border size", since=mark)))
    t.like("the server has it", "200", t.query("worldborder get", "border is currently [\\d.]+"))
    t.console("worldborder set 100 10s")
    time.sleep(3)
    size = settings()["border"][2]
    t.equal("a border on its way", True, 40 < size < 195)
    t.console("worldborder set 500")
    t.equal("and at its goal", 500, settings()["border"][2])

    t.equal("the spawn", True, ask(f"world-set world setSpawnLocation {t.x + 3} {t.y} {t.z}"))
    t.equal("where it is", f"{t.x + 3}.0,{t.y}.0,{t.z}.0 0.0", settings()["spawn"])
    mark = bot.mark()
    ask(f"show-effects {place(t.at(2, 2))}")
    t.equal("the client gets the sound and the particles", [True, True],
            [bool(bot.wait(kind, since=mark)) for kind in ("sound", "particles")])
    t.equal("lightning", "lightning_bolt", ask(f"lightning {place(t.at(5, 5))}"))

    floor = t.at(20, 0)
    t.equal("an explosion that breaks nothing", True, ask(f"explode {place(floor)} 3 false false"))
    t.equal("the ground is whole", True, t.server_block(t.at(20, 0, -1), "minecraft:grass_block"))
    t.equal("one that breaks and burns", True, ask(f"explode {place(floor)} 4 true true"))
    # Each block burns by chance.
    for dx, dz in ((0, 4), (4, 0), (4, 4), (0, -4), (4, -4)):
        ask(f"explode {place(t.at(20 + dx, dz))} 4 true true")
    time.sleep(0.5)
    t.equal("a hole", False, t.server_block(t.at(20, 0, -1), "minecraft:grass_block"))
    crater = "{} {} {} {} {} {}".format(*t.at(12, -12, -3), *t.at(32, 12, 1))
    t.like("fire in it", "filled [1-9]", t.query(f"fill {crater} minecraft:air replace minecraft:fire", "filled \\d+|No blocks.*"))

    chunk = "world 800 800"
    t.equal("a held chunk", [True, False], [ask(f"hold-chunk {chunk}"), ask(f"hold-chunk {chunk}")])
    t.equal("stays loaded", True, (time.sleep(2), ask(f"chunk-loaded {chunk}"))[1])
    ask(f"release-chunk {chunk}")
    ask("world-set world setChunkForceLoaded 810 810 true")
    t.like("a forced one, as the server sees it", "is marked", t.query("forceload query 12960 12960", ".*force loading"))
    t.equal("and as plugins do", ["810 810"], settings()["forced"])
    ask("world-set world setChunkForceLoaded 810 810 false")
    t.equal("and not any more", [], settings()["forced"])
    ask("save-world world")
    time.sleep(1)
    counts = ask("counts")
    for event in sorted(counts):
        lines = [normal(t, line) for line in t.server.journal() if line.get("event") == event]
        # The time and the place where the world has begun.
        for line in lines:
            line.pop("getPreviousLocation", None)
        # While a plugin still thinks about the rain, the thunder may end by itself.
        if event == "ThunderChangeEvent":
            lines = [line for line in lines if line.get("getCause") != "NATURAL"]
        # Rain that a plugin holds tries to end in every tick.
        lines = [line for line, before in zip(lines, [None, *lines]) if line != before]
        if event == "TimeSkipEvent":
            lines[0].pop("getSkipAmount")
        t.equal(f"{event} comes", True, bool(counts[event]))
        t.same_as_paper(f"{event}, all values", lines)


@test(plugins=["Chunky-Bukkit"], alone=True, broken={"nobody starts": "all chunks are made"})
def chunky_pregenerates(t):
    """Chunky makes the chunks of an area, and the server still has them without the plugin holding them."""
    ask = t.server.ask
    x, z = 6400, 6400
    ask("chunky world world", "World changed")
    ask(f"chunky center {x} {z}", "Center changed")
    t.like("the radius", "Radius changed to 80", ask("chunky radius 80", "Radius changed.*"))
    answer = "nobody asked"
    if not t.broken_by("nobody starts"):
        ask("chunky start", "Task started.*")
        answer = "only: " + str(t.server.process.wait_line("Task finished.*|Task stopped.*", 90, 0)) + " ".join(
            t.server.said(0)[-3:])
    t.like("all chunks are made", r"Task finished for world\. Processed: 121 chunks", answer)
    t.equal("the server has the first and the last", [True, True],
            [t.server.probe(f"chunk-generated world {(x - 80) // 16} {(z - 80) // 16}"),
             t.server.probe(f"chunk-generated world {(x + 80) // 16} {(z + 80) // 16}")])
    t.equal("but none beside them", False, t.server.probe(f"chunk-generated world {x // 16 + 40} {z // 16}"))


@test(alone=True, nether=True, broken={"the plugin changes the other world": "a rule of one world"})
def rules_per_world(t):
    """Game rules and the difficulty belong to one world, also for commands and after a restart."""
    ask = t.server.probe

    def rules():
        values = [ask(f"world-settings {world}") for world in ("world", "world_nether")]
        return [[each["difficulty"], each["rule keep_inventory"], each["rule random_tick_speed"]] for each in values]

    ask("world-set world setDifficulty HARD")
    changed = "world" if t.broken_by("the plugin changes the other world") else "world_nether"
    ask(f"rule {changed} random_tick_speed 5")
    t.equal("a rule of one world", [3, 5], [rules()[0][2], rules()[1][2]])
    ask("world-set world_nether setDifficulty EASY")
    ask("rule world keep_inventory true")
    t.equal("each world has its own", [["HARD", True, 3], ["EASY", False, 5]], rules())

    t.like("a command for another world", "set to 9",
           t.query("execute in minecraft:the_nether run gamerule minecraft:random_tick_speed 9", "random_tick_speed.*"))
    t.like("and its difficulty", "Peaceful",
           t.query("execute in minecraft:the_nether run difficulty peaceful", "difficulty has been.*"))
    expected = [["HARD", True, 3], ["PEACEFUL", False, 9]]
    t.equal("only that world has them", expected, rules())

    t.server.stop()
    t.server.start()
    t.equal("all of it is there after a restart", expected, rules())


@test(alone=True, broken={"the plugin sets nothing": "the client gives up chunks"})
def limits_of_a_world(t):
    """View distance, simulation distance, the most monsters and saving, from a plugin for one world."""
    ask = t.server.probe
    limits = lambda: [*ask("world-settings world")["distances"], ask("world-settings world")["auto save"]]
    bot = t.bot("Viewer", game_mode="creative")
    x, y, z = (int(value) for value in bot.position())
    far = [x + 4 * 16, -61, z]
    t.equal("the client has a far chunk", True, bool(bot.wait_block(*far, "minecraft:")))
    if not t.broken_by("the plugin sets nothing"):
        ask("world-set world setViewDistance 2")
        ask("world-set world setSimulationDistance 2")
    deadline = time.monotonic() + 10
    while bot.block(*far) and time.monotonic() < deadline:
        time.sleep(0.2)
    t.equal("the client gives up chunks", None, bot.block(*far))
    t.equal("a plugin reads them", [2, 2, True], limits())
    ask("world-set world setViewDistance 6")
    t.equal("and gets them back", True, bool(bot.wait_block(*far, "minecraft:", seconds=15)))

    ask("world-set world setAutoSave false")
    t.equal("no saving", False, limits()[2])
    t.console("save-on")
    t.equal("until a command turns it on", True, limits()[2])

    ask("world-set world setSimulationDistance 6")
    monsters = lambda: any(each["type"] in ("zombie", "skeleton", "creeper", "spider", "slime") for each in bot.entities())
    ask("world-set world setSpawnLimit MONSTER 0")
    t.console("difficulty hard", "time set midnight", "gamerule minecraft:spawn_mobs true")
    for _ in range(4):  # Slimes split when they die.
        t.console("kill @e[type=!player]")
        time.sleep(2)
    t.equal("no monsters with a limit of 0", False, monsters())
    ask("world-set world setSpawnLimit MONSTER -1")
    deadline = time.monotonic() + 40
    while not monsters() and time.monotonic() < deadline:
        time.sleep(1)
    t.equal("monsters with the limit of the game", True, monsters())


@test(alone=True)
def spawn_and_queries(t):
    """The spawn point of a new flat world, and what `time query` and `forceload query` answer."""
    t.equal("the spawn of a new flat world", "0.0,-60.0,0.0 0.0", t.server.probe("world-settings world")["spawn"])

    t.console("gamerule advance_time false", "time set 30000")
    asked = {
        "time query minecraft:day": "Timeline minecraft:day is at 6000",
        "time query day": "Timeline minecraft:day is at 6000",
        "time query day repetition": "Timeline minecraft:day has passed 1 ",
        "time query minecraft:day repetition": "Timeline minecraft:day has passed 1 ",
        "time query minecraft:moon": "Timeline minecraft:moon is at 30000",
        "time query minecraft:early_game": "Timeline minecraft:early_game is at 30000",
        "time of minecraft:overworld query minecraft:villager_schedule": "Timeline minecraft:villager_schedule is at 6000",
        "time of minecraft:the_end query minecraft:day": "Timeline minecraft:day is not valid for clock minecraft:the_end",
        "time query minecraft:nothing": "Can't find element 'minecraft:nothing' of type 'minecraft:timeline'",
        "forceload query": "No force loaded chunks were found in minecraft:overworld",
        "forceload query 0 0": r"Chunk at \[0, 0\] in minecraft:overworld is not marked for force loading",
    }
    for command, answer in asked.items():
        t.like(command, answer, t.query(command, "Timeline.*|Can't find.*|.*force load.*|The time.*|Incorrect.*|Unknown.*"))
    t.console("forceload add 0 0", "forceload add -16 32")
    t.like("all forced chunks", r"2 force loaded chunks were found in minecraft:overworld at: \[0, 0\], \[-1, 2\]",
           t.query("forceload query", ".*force loaded chunk.*"))
    t.like("one of them", "is marked for force loading", t.query("forceload query 0 0", "Chunk at.*"))


@test(alone=True, broken={"nobody goes": "the client gets the time and the rain there"})
def further_worlds(t):
    """Several worlds of the same kind are told apart: their names, their events and what a client sees in them."""
    bot = t.bot("Traveller", op=True)
    ask = t.server.probe
    names = lambda: [world["name"] if isinstance(world, dict) else world for world in ask("worlds")]
    for name in ("a/x", "b/x"):
        t.equal(f"a world {name}", {"name": name, "listed": True}, ask(f"create-world {name}", seconds=60))
    ask("rule a/x advance_weather false")
    run = ask("record 20 WeatherChangeEvent ThunderChangeEvent")
    ask("world-set a/x setStorm true")
    ask("world-set a/x setThundering true")
    t.equal("the events name the world", {"WeatherChangeEvent": ["a/x"], "ThunderChangeEvent": ["a/x"]},
            {event: sorted({str(line["values"]["getWorld"]) for line in t.server.journal() if line.get("event") == event})
             for event in ("WeatherChangeEvent", "ThunderChangeEvent")})
    t.equal("it rains only there", [True, False, False], [ask(f"world-settings {name}")["storm"] for name in ("a/x", "b/x", "world")])

    mark = bot.mark()
    if not t.broken_by("nobody goes"):
        ask(f"teleport {bot.name} a/x 0 200 0")
    t.equal("the client gets the time and the rain there", [True, True],
            [bool(bot.wait(kind, since=mark)) for kind in ("clock", "rain starts")])
    mark = bot.mark()
    ask("rule a/x immediate_respawn true")
    t.equal("and hears of a rule that it follows itself", True, bool(bot.wait("death screen", since=mark)))

    if t.server.is_paper:
        return
    # Folders of the owner, whose names are no keys.
    owned = ["Höhle", "My Map", "arena"]
    known = lambda: [name for name in names() if name in owned]
    for name in owned:
        t.server.ask(f"phynix worlds create {name}", f"Loaded: {name}", 60)
    t.equal("plugins know the worlds of the owner", owned, known())
    t.server.ask("phynix worlds unload arena", "Saved and unloaded: arena", 60)
    t.equal("and not the unloaded one", owned[:2], known())
    t.server.stop()
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.equal("with all of them", owned, known())


@test(only="phynix", alone=True, nether=True, broken={"nobody protects it": "nobody breaks a block there"})
def worlds_at_run_time(t):
    """Plugins protect a world that the owner loads while the server runs, and hear who joins there."""
    ask, console = t.server.probe, t.server.ask
    events = ("WorldInitEvent", "WorldLoadEvent", "WorldUnloadEvent", "PlayerLoginEvent", "PlayerJoinEvent")
    ask("record 50 " + " ".join(events))
    if not t.broken_by("nobody protects it"):
        t.server.when("BlockBreakEvent", "cancel")
    counts = lambda: {event: ask("counts").get(event, 0) for event in events}

    run = t.server.when("WorldLoadEvent", "unload-world Lobby")
    t.like("the world is loaded", "Loaded: Lobby", console("phynix worlds create Lobby", "Loaded: Lobby", 90))
    ask(f"stop {run}")
    t.equal("a plugin can't take it off again meanwhile", True, "Lobby" in str(ask("worlds")))
    t.equal("plugins hear of it once", [1, 1], [counts()[event] for event in events[:2]])
    t.server.run("phynix worlds spawn Lobby")
    bot = Bot(t.program(), t.name_of("Newcomer"))
    t.players.append(bot)
    bot.join(60)
    t.equal("and of who joins there", [1, 1], [counts()[event] for event in events[3:]])
    world, x, y, z = ask(f"player {bot.name}")["at"].split()
    t.equal("the new player is there", "Lobby", world)

    block = [int(x) + 1, int(y), int(z)]
    ask(f"set-block Lobby {block[0]} {block[1]} {block[2]} minecraft:dirt")
    t.equal("the client sees the block", "minecraft:dirt", bot.wait_block(*block, "minecraft:dirt"))
    t.console(f"gamemode creative {bot.name}")
    bot.do("dig", at=block, ticks=20)
    time.sleep(1)
    t.equal("nobody breaks a block there", "minecraft:dirt", ask("block Lobby {} {} {}".format(*block)))

    listed = lambda: "world_nether" in str(ask("worlds"))
    t.like("the nether goes", "Saved and unloaded", console("phynix worlds unload minecraft:the_nether", "Saved and unloaded", 60))
    t.equal("for plugins too", [1, False], [counts()["WorldUnloadEvent"], listed()])
    t.like("and comes back", "Loaded", console("phynix worlds load world the_nether", "Loaded:", 60))
    t.equal("with its name", [2, True], [counts()["WorldLoadEvent"], listed()])


@test(alone=True, nether=True, broken={"nobody writes": "what a plugin writes on a chunk while it is disabled"})
def folders_of_worlds(t):
    """Where plugins find the files of worlds, and that what they store on worlds lies there."""
    ask, home = t.server.probe, t.server.directory
    is_paper = t.server.is_paper
    folders = {name: ask(f"world-folder {name}") for name in ("world", "world_nether")}
    for name, dimension in {"world": "overworld", "world_nether": "the_nether"}.items():
        t.equal(f"the folder of {name}", (home / "world/dimensions/minecraft" / dimension).resolve(), (home / folders[name]).resolve())
    t.equal("the folder of the server's world and where it is", [(home / "world").resolve(), home.resolve()],
            [(home / folder).resolve() for folder in ask("level-folders")])

    count = len(ask("worlds"))
    t.equal("a world of its own is called as it is created", {"name": "Hell", "listed": True}, ask("create-world Hell NETHER", seconds=60))
    t.equal("and is there only once", [{"name": "Hell", "listed": True}, count + 1], [ask("create-world Hell NETHER"), len(ask("worlds"))])
    folder = home / ask("world-folder Hell")
    t.equal("its folder is there", True, folder.is_dir())

    ask("world-data-set world_nether shop owner Alex")
    ask("world-data-set Hell shop owner Sam")
    if not t.broken_by("nobody writes"):
        ask("chunk-data-at-the-end world 1000 1000 shop owner Alex")
    t.server.stop()
    data = "data/paper/persistent_data_container.dat"
    t.equal("what plugins store on a world is with the world", True, (home / folders["world_nether"] / data).exists())
    if not is_paper:
        t.equal("a further world has all its files in its folder", [True, True], [(folder / part).exists() for part in ("level.dat", "dimensions")])
        old = home / "cache/java/worlds"
        t.equal("and not in the cache", [], [str(path.relative_to(old)) for path in old.rglob("persistent_data_container.dat")])
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.equal("the world has it again", {"shop:owner": "Alex"}, ask("world-data world_nether"))
    t.equal("the other one has none", {}, ask("world-data world"))
    t.equal("what a plugin writes on a chunk while it is disabled", {"shop:owner": "Alex"}, ask("chunk-data world 1000 1000"))
    t.equal("the further world comes back with its data", [{"name": "Hell", "listed": True}, {"shop:owner": "Sam"}],
            [ask("create-world Hell NETHER", seconds=60), ask("world-data Hell")])
    t.equal("it unloads", True, ask("unload-world Hell"))
    shutil.rmtree(folder)
    t.equal("a new one with its name has nothing of it", [{"name": "Hell", "listed": True}, {}],
            [ask("create-world Hell NETHER", seconds=60), ask("world-data Hell")])
