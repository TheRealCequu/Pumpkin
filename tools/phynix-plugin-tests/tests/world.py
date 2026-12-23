"""What a plugin reads from the world is there, and what it writes arrives, at the clients too."""

import time

from testing import test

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

    t.equal("a block far away", "minecraft:grass_block[snowy=false]", ask(f"block world {far[0]} {far[1] - 1} {far[2]}"))
    if not t.broken_by("nobody writes"):
        ask(f"set-block {place(far)} minecraft:chest")
        ask(f"container-set {place(far)} 0 diamond 3")
        ask(f"tile-data-set {place(far)} shop owner Alex")
    values = ask("chunk-values world 1000 1000 load")
    # How long a chunk stays that nobody needs is up to the server.
    t.same_as_paper("a whole chunk", {key: value for key, value in values.items() if key != "loaded"})
    t.equal("the snapshot says the same as the chunk", [], values.get("other than in the snapshot"))
    t.equal("the chunk is in the list", True, values.get("in the list"))
    t.server.stop()
    t.need(t.equal("the server starts again", True, t.server.start()))
    t.equal("the block far away is still there after a restart", {"0": "3 diamond"}, ask(f"container {place(far)}"))
    t.equal("with the data of the plugin", {"shop:owner": "Alex"}, ask(f"tile-data {place(far)}"))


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
