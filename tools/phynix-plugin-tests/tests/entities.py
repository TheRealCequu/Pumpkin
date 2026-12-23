"""Entities that are not players: what plugins read of them, what they change, damage and death."""

import time

from testing import test

ANIMALS = ("pig", "cow", "sheep", "chicken", "wolf", "cat", "horse", "llama", "rabbit", "fox", "bee", "axolotl", "goat")
OTHERS = ("villager", "iron_golem", "snow_golem", "squid", "bat", "parrot", "allay", "turtle", "panda", "camel")
MONSTERS = ("zombie", "skeleton", "creeper", "spider", "enderman", "slime", "witch", "phantom", "shulker", "pillager")
THINGS = (
    "armor_stand", "item", "minecart", "chest_minecart", "oak_boat", "tnt", "experience_orb", "text_display",
    "block_display", "item_display", "interaction", "item_frame", "falling_block", "area_effect_cloud", "marker",
)
# Without them the entity would be gone at once, or its looks would be random.
DATA = {
    "item": 'Item:{id:"minecraft:diamond",count:3},PickupDelay:32767s,Age:-32768s',
    "tnt": "fuse:6000s",
    "experience_orb": "Value:7s,Age:-32768s",
    "falling_block": 'BlockState:{Name:"minecraft:sand"},Time:-6000',
    "area_effect_cloud": "Duration:6000,Radius:2f",
    "text_display": 'text:"hello"',
    "block_display": 'block_state:{Name:"minecraft:stone"}',
    "item_display": 'item:{id:"minecraft:stone",count:1}',
    "item_frame": 'Facing:1b,Item:{id:"minecraft:stone",count:1}',
    "sheep": "Color:3b",
    "horse": "Variant:2,Tame:1b",
    "cat": 'variant:"minecraft:black"',
    "wolf": 'variant:"minecraft:pale"',
    "rabbit": "RabbitType:1",
    "fox": 'Type:"red"',
    "axolotl": "Variant:1",
    "llama": "Variant:1,Strength:3",
    "parrot": "Variant:2",
    "panda": 'MainGene:"normal",HiddenGene:"normal"',
    "goat": "HasLeftHorn:1b,HasRightHorn:1b",
    "slime": "Size:1",
    "phantom": "size:1",
    "villager": 'VillagerData:{profession:"minecraft:farmer",level:2,type:"minecraft:plains"}',
    "creeper": "powered:1b",
}


def during(t, event, words, work):
    """What `work` gives while the probe runs an action in each event of this kind, and what the action said."""
    run = t.server.when(event, words)
    try:
        return work(), [line.get("answer", line.get("error")) for line in t.server.probe_answers(run)]
    finally:
        t.server.probe(f"stop {run}")


def lost(answer):
    return answer.get("lost") if isinstance(answer, dict) else answer


def summon(t, kind, tag, dx=0, dz=0, more=""):
    x, y, z = t.at(dx, dz)
    parts = [f'Tags:["{tag}"]', "NoGravity:1b"]
    if kind not in THINGS:
        parts += ["NoAI:1b", "PersistenceRequired:1b", "Silent:1b"]
    parts += [part for part in (DATA.get(kind), more) if part]
    t.console(f"summon minecraft:{kind} {x + 0.5} {y} {z + 0.5} {{{','.join(parts)}}}")


@test()
def entity_values(t):
    """Every getter of many kinds says the same as on Paper."""
    t.bot("Near")
    for number, kind in enumerate(ANIMALS + OTHERS + MONSTERS + THINGS):
        tag = f"{kind}{t.number}"
        summon(t, kind, tag, dx=number % 8 * 3 - 10, dz=number // 8 * 3 - 10)
        values = t.server.probe(f"entity-values {tag}")
        if t.check(f"{kind} can be read", "values", str(values)[:200], isinstance(values, dict)):
            t.same_as_paper(f"values of {kind}", values)
        t.console(f"kill @e[tag={tag}]")


@test(broken={"the entity is elsewhere": "it is found in every way"})
def entity_find(t):
    t.bot("Near")
    tag = f"find{t.number}"
    summon(t, "pig", tag, dx=3)
    if t.broken_by("the entity is elsewhere"):
        t.console(f"kill @e[tag={tag}]")
        t.equal("it is found in every way", "a pig", t.server.probe(f"entity-find {tag}"))
        return
    found = t.server.probe(f"entity-find {tag}")
    expected = {
        "Bukkit.getEntity": True, "World.getEntity": True, "World.getEntities": True, "World.getEntitiesByClass": True,
        "getNearbyEntities": True, "getNearbyEntities far": False, "Entity.getNearbyEntities": False,
        "Chunk.getEntities": True, "rayTraceEntities": True, "same object": True,
    }
    t.equal("it is found in every way", expected, found)
    t.equal("it is gone", {"valid": False, "dead": True, "found": False}, t.server.probe(f"entity-remove {tag}"))
    t.like("the server has none left", "No entity|^$|failed", t.query(f"execute if entity @e[tag={tag}]", "Test (passed|failed)"))


@test(broken={"nothing changes": "the server saves the name"})
def entity_change(t):
    """What a plugin sets is there later, and it is there on the server."""
    t.bot("Near")
    for number, kind in enumerate(("pig", "sheep", "zombie", "villager", "skeleton")):
        tag = f"change{kind}{t.number}"
        summon(t, kind, tag, dx=number * 3 - 6)
        if not t.broken_by("nothing changes"):
            t.equal(f"{kind} changes", "done", t.server.probe(f"entity-change {tag}"))
        time.sleep(0.3)
        changed = t.server.probe(f"entity-changed {tag}")
        if t.check(f"{kind} can be read", "values", str(changed)[:200], isinstance(changed, dict)):
            t.same_as_paper(f"{kind} afterwards", changed)
        for path, pattern in {
            "CustomName": "Probe", "Glowing": "1b", "Health": r"33(\.0)?f", "Tags": "second", "equipment.head.id": "iron_helmet",
            "active_effects[0].id": "speed",
        }.items():
            step = "the server saves the name" if path == "CustomName" else f"the server saves {path}"
            t.like(step, pattern, t.query(f"data get entity @e[tag={tag},limit=1] {path}", "entity data|No entity|Found no"))


@test(broken={"nobody rides": "riding and leaving"})
def entity_ride(t):
    t.bot("Near")
    cart, pig = f"cart{t.number}", f"pig{t.number}"
    summon(t, "minecart", cart, dx=3)
    summon(t, "pig", pig, dx=3, dz=2)
    good = dict.fromkeys(
        ("add", "passengers", "vehicle", "inside", "leave", "left", "again", "eject", "ejected"), True)
    other = cart if t.broken_by("nobody rides") else pig
    t.equal("riding and leaving", good, t.server.probe(f"entity-ride {cart} {other}"))
    x, y, z = t.at(-4, 4)
    t.equal("it teleports", {"done": True, "there": True, "valid": True}, t.server.probe(f"entity-teleport {pig} world {x} {y} {z}"))
    where = t.query(f"data get entity @e[tag={pig},limit=1] Pos", "entity data")
    t.like("the server has it there", rf"{x}\.5d, -60(\.0)?d, {z}\.5d", where)


DAMAGE = {
    "generic": 3, "fall": 4, "in_fire": 2, "lava": 4, "drown": 2, "magic": 5, "wither": 2, "cactus": 1, "starve": 1,
    "out_of_world": 4, "freeze": 1, "on_fire": 1, "in_wall": 1, "cramming": 6, "hot_floor": 1, "fly_into_wall": 3,
}


@test(broken={"no damage": "then it hurts again"})
def entity_damage(t):
    t.bot("Near")
    server = t.server
    tag, attacker = f"victim{t.number}", f"attacker{t.number}"
    armor = 'equipment:{chest:{id:"minecraft:iron_chestplate",count:1}},active_effects:[{id:"minecraft:resistance",duration:9999}]'
    summon(t, "husk", tag, dx=3, more=armor)
    summon(t, "vindicator", attacker, dx=5)

    def hurt():
        for kind, amount in DAMAGE.items():
            t.console(f"data modify entity @e[tag={tag},limit=1] Health set value 20f")
            t.same_as_paper(f"damage by {kind}", server.probe(f"entity-damage {tag} {amount} {kind}"))
        for kind in ("mob_attack", "arrow", "thorns", "explosion", "player_attack"):
            t.console(f"data modify entity @e[tag={tag},limit=1] Health set value 20f")
            t.same_as_paper(f"damage by an entity, {kind}", server.probe(f"entity-damage {tag} 4 {kind} {attacker}"))

    parts = during(t, "EntityDamageEvent", "damage-parts", hurt)[1]
    t.equal("one event for each damage", len(DAMAGE) + 5, len(parts))
    t.same_as_paper("the parts of the damage", parts)

    plain = f"plain{t.number}"
    summon(t, "pig", plain, dx=-3)
    asked = f"entity-damage {plain} {0 if t.broken_by('no damage') else 4} generic"
    t.equal("a plugin changes the damage", 1, lost(during(t, "EntityDamageEvent", "damage-set 1", lambda: server.probe(asked))[0]))
    t.equal("a plugin cancels the damage", 0, lost(during(t, "EntityDamageEvent", "cancel", lambda: server.probe(asked))[0]))
    t.equal("then it hurts again", 4, lost(server.probe(asked)))


@test(broken={"it lives": "it is dead"})
def entity_death(t):
    t.bot("Near")
    server = t.server
    server.probe("record 6 EntityDeathEvent")
    tag, saved = f"dying{t.number}", f"saved{t.number}"
    summon(t, "cow", tag, dx=3)
    if not t.broken_by("it lives"):
        died = during(t, "EntityDeathEvent", "death-drop diamond 2 0", lambda: server.probe(f"entity-kill {tag}"))[0]
        t.equal("setHealth(0) kills", {"dead": True, "health": 0.0}, died)
    time.sleep(1.5)
    t.like("it is dead", "failed", t.query(f"execute if entity @e[tag={tag}]", "Test (passed|failed)"))
    x, y, z = t.at(3)
    near = f"x={x},y={y},z={z},distance=..4,type=item,limit=1"
    t.like("the drops of the plugin", "diamond", t.query(f"data get entity @e[{near}] Item", "entity data|No entity"))
    events = [line for line in server.journal() if line.get("event") == "EntityDeathEvent"]
    events = [line["values"] for line in events if line["values"]["getEntity"] == "minecraft:cow"]
    t.equal("one event", 1, len(events))
    if events:
        events[0].pop("getDeathSoundPitch", None)
        t.same_as_paper("what the event says", events[0])

    summon(t, "cow", saved, dx=-3)
    alive = during(t, "EntityDeathEvent", "cancel", lambda: server.probe(f"entity-kill {saved}"))[0]
    t.equal("a plugin saves it", {"dead": False, "health": 10.0}, alive)
