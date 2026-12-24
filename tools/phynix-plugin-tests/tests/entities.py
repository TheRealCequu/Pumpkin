"""Entities that are not players: what plugins read of them, what they change, damage and death."""

import re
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


def relative(t, value):
    """The value without the place and the number of the test, which are others in another run."""
    if isinstance(value, dict):
        return {relative(t, key): relative(t, entry) for key, entry in value.items()}
    if isinstance(value, list):
        return [relative(t, entry) for entry in value]
    if not isinstance(value, str):
        return value

    def shift(match):
        x, y, z = (int(number) for number in match.groups())
        return f"at {x - t.x} {y - t.y} {z - t.z}"

    value = re.sub(r"world (-?\d+) (-?\d+) (-?\d+)", shift, value)
    return re.sub(rf"\b([A-Za-z_]+){t.number}\b", r"\1", value)


def same(t, step, value):
    t.same_as_paper(step, relative(t, value))


def lost(answer):
    return answer.get("lost") if isinstance(answer, dict) else answer


def summon(t, kind, tag, dx=0, dz=0, more=""):
    x, y, z = t.at(dx, dz)
    parts = [f'Tags:["{tag}"]', "NoGravity:1b"]
    if kind not in THINGS:
        parts += ["NoAI:1b", "PersistenceRequired:1b", "Silent:1b"]
    parts += [part for part in (DATA.get(kind), more) if part]
    t.console(f"summon minecraft:{kind} {x + 0.5} {y} {z + 0.5} {{{','.join(parts)}}}")


# They run down by the tick, or the server is known to differ: it gives a summoned turtle its home although the
# command brings data, and it does not remember where TNT and falling blocks began.
NOT_THE_SAME = ("getRemainingAir", "getFuseTicks", "getHome", "getSourceLoc")


@test(alone=True)
def entity_values(t):
    """Every getter of many kinds says the same as on Paper."""
    t.bot("Near")
    # Nothing burns in the sun.
    t.console("time set 18000")
    for number, kind in enumerate(ANIMALS + OTHERS + MONSTERS + THINGS):
        tag = f"{kind}{t.number}"
        summon(t, kind, tag, dx=number % 8 * 3 - 10, dz=number // 8 * 3 - 10)
        values = t.server.probe(f"entity-values {tag}")
        if t.check(f"{kind} can be read", "values", str(values)[:200], isinstance(values, dict)):
            values = {name: value for name, value in values.items() if name not in NOT_THE_SAME}
            same(t, f"values of {kind}", values)
        t.console(f"kill @e[tag={tag}]")
    t.console("time set 1000")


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
    # Nothing burns in the sun.
    t.console("time set 18000")
    for number, kind in enumerate(("pig", "sheep", "zombie", "villager", "skeleton")):
        tag = f"change{kind}{t.number}"
        summon(t, kind, tag, dx=number * 3 - 6)
        if not t.broken_by("nothing changes"):
            t.equal(f"{kind} changes", "done", t.server.probe(f"entity-change {tag}"))
        time.sleep(0.3)
        changed = t.server.probe(f"entity-changed {tag}")
        if t.check(f"{kind} can be read", "values", str(changed)[:200], isinstance(changed, dict)):
            same(t, f"{kind} afterwards", changed)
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
            same(t, f"damage by {kind}", server.probe(f"entity-damage {tag} {amount} {kind}"))
        for kind in ("mob_attack", "arrow", "thorns", "explosion", "player_attack"):
            t.console(f"data modify entity @e[tag={tag},limit=1] Health set value 20f")
            same(t, f"damage by an entity, {kind}", server.probe(f"entity-damage {tag} 4 {kind} {attacker}"))

    parts = during(t, "EntityDamageEvent", "damage-parts", hurt)[1]
    t.equal("one event for each damage", len(DAMAGE) + 5, len(parts))
    same(t, "the parts of the damage", parts)

    plain = f"plain{t.number}"
    summon(t, "pig", plain, dx=-3)
    asked = f"entity-damage {plain} {0 if t.broken_by('no damage') else 4} generic"
    t.equal("a plugin changes the damage", 1, lost(during(t, "EntityDamageEvent", "damage-set 1", lambda: server.probe(asked))[0]))
    t.equal("a plugin cancels the damage", 0, lost(during(t, "EntityDamageEvent", "cancel", lambda: server.probe(asked))[0]))
    t.equal("then it hurts again", 4, lost(server.probe(asked)))


@test(broken={"one hit": "the inner damage counts once"})
def entity_damage_again(t):
    """A plugin hurts the victim again from the event of its damage."""
    t.bot("Near")
    tag = f"twice{t.number}"
    summon(t, "pig", tag, dx=3)
    hit = lambda: t.server.probe(f"entity-damage {tag} 4 generic")
    if t.broken_by("one hit"):
        same(t, "the inner damage counts once", hit())
        return
    # What is left for the outer damage is only what it has more than the inner one.
    same(t, "the inner damage counts once", during(t, "EntityDamageEvent", "damage-again 3", hit)[0])


@test(broken={"it stays dead": "the client hears of the second death"})
def player_deaths(t):
    """A player who came back can die again and sees it."""
    bot = t.bot("Mortal")
    t.console(f"kill {bot.name}")
    bot.wait("death")
    since = bot.mark()
    bot.do("respawn")
    bot.wait("respawn", since=since)
    # A client that doesn't say when it has loaded is waited for, 60 ticks at most.
    time.sleep(4)
    t.equal("the client has its health again", 20.0, bot.state()["health"])
    if not t.broken_by("it stays dead"):
        t.console(f"damage {bot.name} 100")
    time.sleep(1.5)
    t.equal("the client hears of the second death", 1, len(bot.since(since, "death")))


@test(broken={"nothing is set": "what is left of it"})
def entity_settings(t):
    """Settings that the server once dropped or cut."""
    t.bot("Near")
    tag = f"set{t.number}"
    x, y, z = t.at(3)
    t.equal("setting", "done", t.server.probe(f"entity-settings {tag} world {x} {y} {z}"))
    if t.broken_by("nothing is set"):
        t.console(f"data remove entity @e[tag={tag}item,limit=1] Owner")
    time.sleep(1)
    same(t, "what is left of it", t.server.probe(f"entity-settings-later {tag}"))
    time.sleep(0.5)
    t.like("the rocket is gone", "No entity", data(t, f"{tag}rocket", "Life"))


@test(alone=True, broken={"nothing is cancelled": "a plugin keeps it wild"})
def entity_small_events(t):
    """Items that merge and vanish, slimes that split and wolves that are tamed."""
    bot = t.bot("Tamer")
    tag = f"small{t.number}"
    said = "primary" if t.broken_by("nothing is cancelled") else "cancel"
    x, y, z = t.at(5)

    def items(count=2, age=0):
        t.console(f"kill @e[tag={tag}]")
        for dx in (0, 0.4)[:count]:
            t.console(f'summon item {x + dx} {y} {z} {{Tags:["{tag}"],Age:{age},PickupDelay:1000s,Item:{{id:"minecraft:dirt",count:{3 if dx else 1}}}}}')

    def left():
        time.sleep(4)
        found = t.query(f"execute if entity @e[tag={tag}]", "Test (passed|failed)")
        return re.sub(r"^.*(Test \w+)(?:.*?(\d+))?.*$", r"\1 \2", found)

    t.equal("a plugin forbids merging", "Test passed 2", during(t, "ItemMergeEvent", "cancel", lambda: (items(), left())[1])[0])
    kept, heard = during(t, "ItemMergeEvent", "primary", lambda: (items(), left())[1])
    t.equal("two items become one", ["Test passed 1", 1], [kept, len(heard)])
    kept, heard = during(t, "ItemDespawnEvent", "cancel", lambda: (items(1, 5960), left())[1])
    t.equal("a plugin keeps an item", ["Test passed 1", 1], [kept, len(heard)])
    t.like("an item vanishes", "Test failed", (items(1, 5960), left())[1])

    def split():
        t.console(f'summon slime {x} {y} {z} {{Size:3,Tags:["{tag}"],CustomName:"{tag}"}}', f"kill @e[type=slime,tag={tag}]")
        time.sleep(2)
        found = t.query(f'execute if entity @e[type=slime,name={tag}]', "Test (passed|failed)")
        t.console(f"kill @e[type=slime,name={tag}]")
        time.sleep(2)
        t.console("kill @e[type=slime]")
        time.sleep(2)
        t.console("kill @e[type=slime]")
        return (re.findall(r"\d+$", found.strip()) or ["0"])[0]

    t.equal("a plugin says how many slimes", ["1", True], [found if i == 0 else bool(found) for i, found in enumerate(
        during(t, "SlimeSplitEvent", "event-split 1", split))])
    t.equal("a plugin forbids to split", "0", during(t, "SlimeSplitEvent", "cancel", split)[0])

    summon(t, "wolf", f"{tag}wolf", dx=2)
    t.console(f"item replace entity {bot.name} weapon.mainhand with bone 64")
    time.sleep(1)
    wolf = bot.entities("wolf")[-1]["id"]

    def feed():
        for _ in range(30):
            bot.do("interact", entity=wolf)
        time.sleep(1)
        return data(t, f"{tag}wolf", "Owner")

    wild, heard = during(t, "EntityTameEvent", said, feed)
    t.like("a plugin keeps it wild", "Found no", wild)
    t.check("it was asked", "events", len(heard), len(heard) > 0)
    t.like("then it is tame", r"\[I;", feed())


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
        same(t, "what the event says", events[0])

    # Their greatest health is not that of their kind.
    for kind, more in (("slime", "Size:3"), ("horse", 'attributes:[{id:"max_health",base:28d}],Health:20f')):
        strong = f"{kind}strong{t.number}"
        x, y, z = t.at(-6)
        t.console(f"summon {kind} {x} {y} {z} {{NoAI:1b,Tags:[{strong}],{more}}}")
        time.sleep(0.3)
        heard = during(t, "EntityDeathEvent", "death-drop stone 1 0", lambda: (t.console(f"kill @e[tag={strong}]"), time.sleep(0.5)))[1]
        t.equal(f"the death of a {kind}", ["done"], heard[:1])

    summon(t, "cow", saved, dx=-3)
    alive = during(t, "EntityDeathEvent", "cancel", lambda: server.probe(f"entity-kill {saved}"))[0]
    t.equal("a plugin saves it", {"dead": False, "health": 10.0}, alive)


@test(broken={"no zombie": "the server saves Health"})
def entity_spawn(t):
    """What a plugin spawns is on the server with everything the plugin gave it."""
    bot = t.bot("Near")
    tag = f"spawn{t.number}"
    x, y, z = t.at(3, 3)
    place = f"{tag} world {x} {y} {z}"
    same(t, "spawning", t.server.probe(f"entity-spawn {place}"))
    if t.broken_by("no zombie"):
        t.console(f"kill @e[tag={tag}zombie]")
    time.sleep(0.5)
    same(t, "afterwards", t.server.probe(f"entity-spawned {place}"))
    for name, path, pattern in (
        ("zombie", "CustomName", "Guard"), ("zombie", "Health", r"35(\.0)?f"), ("zombie", "equipment.head.id", "iron_helmet"),
        ("zombie", "active_effects[0].id", "speed"), ("item", "Item.id", "diamond"), ("text", "text", "hello"),
        ("orb", "Value", "17s?"), ("cart", "Items[0].id", "emerald"), ("pig", "Passengers[0].id", "zombie"),
    ):
        step = f"the server saves {path}"
        t.like(step, pattern, t.query(f"data get entity @e[tag={tag}{name},limit=1] {path}", "entity data|No entity|Found no"))
    same(t, "projectiles", t.server.probe(f"entity-shoot {bot.name}"))

    x, y, z = t.at(-6, -6)
    t.server.probe(f"entity-teleport-async {tag}pig world {x} {y} {z}")
    time.sleep(1)
    t.like("teleportAsync", "teleportedtruetruetruetrue", t.query(f"data get entity @e[tag={tag}pig,limit=1] Tags", "entity data"))

    t.equal("a player keeps a mark", "12", t.server.probe(f"mark-player {bot.name} 12"))
    bot.leave()
    t.rejoin(bot)
    # The server answers after the join event.
    bot.sync()
    t.equal("the mark is there after a rejoin", "12", t.server.probe(f"mark-player {bot.name}"))


@test(broken={"nothing spawns": "why they spawn"})
def entity_spawn_events(t):
    t.bot("Near")
    server = t.server
    server.probe("record 40 CreatureSpawnEvent ItemSpawnEvent ProjectileLaunchEvent VehicleCreateEvent EntitySpawnEvent")
    x, y, z = t.at(4)
    if not t.broken_by("nothing spawns"):
        t.console(
            f"summon pig {x} {y} {z} {{NoAI:1b}}", f"summon arrow {x} {y + 3} {z}", f"summon minecart {x} {y} {z + 2}",
            f"summon tnt {x} {y} {z + 3} {{fuse:6000s}}", f"setblock {x + 3} {y} {z} snow_block", f"setblock {x + 3} {y + 1} {z} snow_block",
            f"setblock {x + 3} {y + 2} {z} carved_pumpkin",
            f'setblock {x} {y} {z + 6} spawner{{SpawnData:{{entity:{{id:"cow"}}}},Delay:1s,SpawnCount:1s,RequiredPlayerRange:50s}}',
            f"loot spawn {x} {y} {z} mine {x} {y - 1} {z}",
        )
    server.probe(f"spawn world {x} {y} {z} sheep")
    time.sleep(2)
    t.console(f"setblock {x} {y} {z + 6} air")
    seen = {}
    for line in server.journal():
        values = line.get("values", {})
        if "Spawn" in line.get("event", "") or line.get("event") in ("ProjectileLaunchEvent", "VehicleCreateEvent"):
            entity = values.get("getEntity") or values.get("getVehicle")
            entity = entity if isinstance(entity, str) else str(entity)
            if any(kind in entity for kind in ("pig", "arrow", "minecart", "tnt", "snow_golem", "cow", "sheep", "item")):
                seen.setdefault(line["event"], set()).add(f"{entity} {values.get('getSpawnReason')}")
    same(t, "why they spawn", {event: sorted(found) for event, found in sorted(seen.items())})

    summon_there = lambda name: t.console(f"summon husk {x} {y} {z} {{NoAI:1b,Tags:[\"{name}{t.number}\"]}}")
    answers = during(t, "CreatureSpawnEvent", "name-spawned", lambda: summon_there("named"))[1]
    t.equal("a plugin changes it in the event", {"name": "Named"}, {"name": answers and answers[0].get("name")})
    named = f"@e[tag=named{t.number},limit=1]"
    t.like("the name stays", "Named", t.query(f"data get entity {named} CustomName", "entity data|No entity|Found no"))
    t.like("the helmet stays", "golden_helmet", t.query(f"data get entity {named} equipment.head.id", "entity data|No entity|Found no"))
    during(t, "CreatureSpawnEvent", "cancel", lambda: summon_there("nobody"))
    t.like("a plugin forbids it", "failed", t.query(f"execute if entity @e[tag=nobody{t.number}]", "Test (passed|failed)"))


HAPPENS = (
    "EntityRegainHealthEvent", "EntityPotionEffectEvent", "EntityTargetEvent", "EntityCombustEvent", "EntityExplodeEvent",
    "CreeperPowerEvent", "PotionSplashEvent", "LingeringPotionSplashEvent", "AreaEffectCloudApplyEvent", "EntityUnleashEvent",
    "PlayerLeashEntityEvent", "EntityMountEvent", "EntityDismountEvent", "VehicleEnterEvent", "VehicleExitEvent",
    "VehicleDamageEvent", "VehicleDestroyEvent",
)
# What rays of an explosion hit is random.
RANDOM = ("blockList", "getBlockList")
# Only an event of Paper has it, which Phynix does not know.
WATER = "getToDamage"


class Happenings:
    """The events that a step of a test causes, without the places that differ from test to test."""

    def __init__(self, t):
        self.t = t
        t.server.probe(f"record 500 {' '.join(HAPPENS)}")

    def of(self, name, kinds, work, wait=0.5, times=None, events=HAPPENS, until=""):
        """Compares the events about these kinds of entities with those of Paper. `until` is something the last one says."""
        before = len(self.t.server.journal())
        if self.t.broken != "nothing happens":
            work()
        time.sleep(wait)
        deadline = time.monotonic() + (15 if until else 0)
        while time.monotonic() < deadline and until not in str(self.t.server.journal()[before:]):
            time.sleep(0.2)
        found = []
        for line in self.t.server.journal()[before:]:
            values = line.get("values", {})
            about = values.get("getEntity") or values.get("getVehicle")
            if line.get("event") in events and about in kinds and WATER not in values:
                values = {key: relative(self.t, value) for key, value in values.items() if key not in RANDOM}
                found.append([line["event"], line["cancelled"], line["primary"], values])
        same(self.t, name, found if times is None else found[:times])
        return found


def data(t, tag, path):
    return t.query(f"data get entity @e[tag={tag},limit=1] {path}", "entity data|No entity|Found no")


@test(alone=True, broken={"nothing happens": "healing"})
def entity_health_events(t):
    t.bot("Near")
    happens = Happenings(t)
    pig, zombie = f"pig{t.number}", f"zombie{t.number}"
    summon(t, "pig", pig, dx=3, more="Health:2f")
    one = f"@e[tag={pig}]"
    happens.of("healing", ["minecraft:pig"], lambda: t.console(f"effect give {one} instant_health 1 0"))
    happens.of("an effect", ["minecraft:pig"], lambda: t.console(f"effect give {one} speed 60 0"))
    happens.of("a stronger effect", ["minecraft:pig"], lambda: t.console(f"effect give {one} speed 90 2"))
    happens.of("a weaker effect", ["minecraft:pig"], lambda: t.console(f"effect give {one} speed 30 0"))
    happens.of("one effect less", ["minecraft:pig"], lambda: t.console(f"effect clear {one} speed"))
    t.console(f"effect give {one} strength 60 0", f"effect give {one} slowness 60 0")
    happens.of("no effect any more", ["minecraft:pig"], lambda: t.console(f"effect clear {one} strength", f"effect clear {one}"))
    t.console(f"data modify entity {one[:-1]},limit=1] Health set value 2f")
    happens.of("regeneration until it ends", ["minecraft:pig"], lambda: t.console(f"effect give {one} regeneration 5 1"), until="EXPIRATION")

    def health(event, action):
        t.console(f"data modify entity {one[:-1]},limit=1] Health set value 2f")
        during(t, event, action, lambda: (t.console(f"effect give {one} instant_health 1 0"), time.sleep(0.5)))
        return data(t, pig, "Health")

    t.like("a plugin halves the healing", r"4(\.0)?f", health("EntityRegainHealthEvent", "event-half"))
    t.like("a plugin forbids healing", r"2(\.0)?f", health("EntityRegainHealthEvent", "cancel"))
    during(t, "EntityPotionEffectEvent", "cancel", lambda: t.console(f"effect give {one} speed 60 0"))
    t.like("a plugin forbids an effect", "Found no", data(t, pig, "active_effects"))
    t.console(f"effect give {one} speed 60 0")
    during(t, "EntityPotionEffectEvent", "cancel", lambda: t.console(f"effect clear {one}"))
    t.like("a plugin keeps an effect", "speed", data(t, pig, "active_effects"))

    t.console("time set 6000")
    summon(t, "zombie", zombie, dx=-3)
    happens.of("the sun", ["minecraft:zombie"], lambda: None, until="EntityCombustEvent", times=1)
    t.console(f"data modify entity @e[tag={zombie},limit=1] Fire set value 0s")
    fire, halves = during(t, "EntityCombustEvent", "event-half", lambda: (time.sleep(8), data(t, zombie, "Fire"))[1])
    t.equal("a plugin halves the burning", 4.0, halves and halves[0])
    t.at_most("it burns shorter", 80, int((re.findall(r"(-?\d+)s", fire) or [999])[0]))


@test(alone=True, broken={"nothing happens": "an explosion"})
def entity_blast_events(t):
    t.bot("Near", at=t.at(0, -12))
    happens = Happenings(t)
    x, y, z = t.at()

    def ground():
        t.console(f"fill {x - 5} {y - 1} {z - 5} {x + 5} {y - 1} {z + 5} dirt", f"fill {x - 5} {y} {z - 5} {x + 5} {y + 3} {z + 5} air")

    tnt = lambda: t.console(f"summon tnt {x + 0.5} {y} {z + 0.5} {{fuse:2s}}")
    ground()
    happens.of("an explosion", ["minecraft:tnt"], tnt, wait=1)
    t.equal("it breaks the ground", False, t.server_block((x, y - 1, z), "dirt"))
    ground()
    victim = f"cow{t.number}"
    summon(t, "cow", victim, dx=2)
    during(t, "EntityExplodeEvent", "cancel", lambda: (tnt(), time.sleep(1)))
    t.like("it only spares the blocks", "No entity|data: [0-9](\\.[0-9]*)?f", data(t, victim, "Health"))
    t.console(f"kill @e[tag={victim}]")
    crystal = lambda: t.console(f"summon end_crystal {x + 0.5} {y} {z + 0.5}", "damage @e[type=end_crystal,limit=1] 1")
    during(t, "EntityExplodeEvent", "cancel", lambda: happens.of("a crystal", ["minecraft:end_crystal"], crystal, events=("EntityExplodeEvent",)))
    t.equal("a plugin forbids it", True, t.server_block((x, y - 1, z), "dirt"))
    t.equal("a plugin spares blocks", [True], during(t, "EntityExplodeEvent", "event-spare-below", lambda: (tnt(), time.sleep(1)))[1])
    left = [t.server_block(place, "dirt") for place in ((x, y - 1, z), (x + 1, y - 1, z), (x, y - 1, z + 1))]
    t.equal("only the one breaks", [False, True, True], left)
    ground()
    charge = f"creeper{t.number}"
    summon(t, "creeper", charge)
    creeper = ["minecraft:creeper"]
    happens.of("lightning at a creeper", creeper, lambda: t.console(f"summon lightning_bolt {x + 0.5} {y} {z + 0.5}"), times=1, events=("CreeperPowerEvent",))
    t.like("it is charged", "1b", data(t, charge, "powered"))
    time.sleep(1.5)
    t.console("kill @e[type=creeper]")
    happens.of("a creeper explodes", creeper, lambda: t.console(f"summon creeper {x + 0.5} {y} {z + 0.5} {{Fuse:2s,ignited:1b}}"), wait=1.5, events=("EntityExplodeEvent",))

    ground()
    pig = f"pig{t.number}"
    summon(t, "pig", pig, dx=1, more="Health:2f")
    pigs = ["minecraft:pig", "minecraft:splash_potion", "minecraft:lingering_potion", "minecraft:area_effect_cloud"]

    def throw(kind, potion):
        components = f'"minecraft:potion_contents":{{potion:"minecraft:{potion}"}}'
        t.console(f'summon {kind}_potion {x + 0.5} {y + 2} {z + 0.5} {{Item:{{id:"minecraft:{kind}_potion",count:1,components:{{{components}}}}}}}')

    happens.of("a splash potion", pigs, lambda: throw("splash", "swiftness"), wait=1)
    t.console(f"effect clear @e[tag={pig}]")
    during(t, "PotionSplashEvent", "event-no-splash", lambda: (throw("splash", "swiftness"), time.sleep(1)))
    t.like("a plugin protects from it", "Found no", data(t, pig, "active_effects"))
    happens.of("a lingering potion", pigs, lambda: throw("lingering", "swiftness"), wait=2.5, times=3)
    t.console("kill @e[type=area_effect_cloud]", f"effect clear @e[tag={pig}]")
    cloud = f"cloud{t.number}"

    def small_cloud():
        shrink = lambda: (throw("lingering", "swiftness"), time.sleep(2))
        radius = during(t, "LingeringPotionSplashEvent", f"event-cloud {cloud}", shrink)[1]
        return radius, data(t, cloud, "Radius"), data(t, pig, "active_effects")

    radius, there, effects = during(t, "AreaEffectCloudApplyEvent", "cancel", small_cloud)[0]
    t.equal("a plugin changes the cloud", [1.5], radius)
    t.like("the cloud is smaller", r"1\.[2-5]\d*f", there)
    t.like("a plugin stops the cloud", "Found no", effects)


@test(alone=True, broken={"nothing happens": "it gets in"})
def entity_ride_events(t):
    bot = t.bot("Rider")
    happens = Happenings(t)
    cart, pig, cow = (f"{name}{t.number}" for name in ("cart", "pig", "cow"))
    summon(t, "minecart", cart, dx=2)
    summon(t, "pig", pig, dx=2, dz=2)
    summon(t, "cow", cow, dx=-2)
    one = lambda tag: f"@e[tag={tag},limit=1]"
    kinds = ["minecraft:minecart", "minecraft:pig", "minecraft:cow"]
    ride = lambda: t.console(f"ride {one(pig)} mount {one(cart)}")
    leave = lambda: t.console(f"ride {one(pig)} dismount")
    riding = lambda: data(t, cart, "Passengers")
    happens.of("it gets in", kinds, ride)
    happens.of("it gets out", kinds, leave)
    during(t, "VehicleEnterEvent", "cancel", ride)
    t.like("a plugin forbids getting in", "Found no", riding())
    ride()
    during(t, "EntityDismountEvent", "cancel", leave)
    t.like("a plugin forbids getting out", "pig", riding())
    leave()
    happens.of("on a cow", kinds, lambda: (t.console(f"ride {one(pig)} mount {one(cow)}"), t.console(f"ride {one(pig)} dismount")))

    hit = lambda amount: t.console(f"damage {one(cart)} {amount} mob_attack by {one(cow)}")
    happens.of("damage at a vehicle", kinds, lambda: hit(1))
    halves = during(t, "VehicleDamageEvent", "event-half", lambda: hit(4))[1]
    t.equal("a plugin halves the damage", [2.0], halves)
    during(t, "VehicleDestroyEvent", "cancel", lambda: hit(8))
    t.like("a plugin saves the vehicle", "passed", t.query(f"execute if entity {one(cart)}", "Test (passed|failed)"))
    happens.of("the end of a vehicle", kinds, lambda: hit(8))
    t.like("it is gone", "failed", t.query(f"execute if entity {one(cart)}", "Test (passed|failed)"))

    # What the vehicle dropped may slide to the player, who would hold it then.
    t.console("kill @e[type=item]")
    t.console(f"clear {bot.name}")
    t.console(f"give {bot.name} lead 4")
    bot.sync()
    bot.hold(0)
    x, y, z = t.at(-2)
    near = [entity for entity in bot.entities("cow") if abs(entity["position"][0] - x) < 2 and abs(entity["position"][2] - z) < 2]
    t.need(t.equal("the player sees the cow", 1, len(near)))

    def use():
        bot.do("interact", entity=near[0]["id"])
        bot.sync()

    lead = lambda: data(t, cow, "leash")
    # Paper ignores clicks of a player whose client has just started.
    time.sleep(3)
    during(t, "PlayerLeashEntityEvent", "cancel", use)
    t.like("a plugin forbids the leash", "Found no", lead())
    happens.of("a leash", kinds + [None], use)
    t.like("it is on a leash", "UUID", lead())
    during(t, "EntityUnleashEvent", "cancel", use)
    t.like("a plugin keeps it on the leash", "UUID", lead())
    happens.of("off the leash", kinds, use)
    t.like("it is off the leash", "Found no", lead())
    leads = f"@e[type=item,x={x},y={y},z={z},distance=..6]"
    t.console(f"kill {leads}")
    use()
    t.equal("a plugin keeps the lead", ["PlayerUnleashEntityEvent"], during(t, "EntityUnleashEvent", "event-keep-lead", use)[1])
    t.like("no lead drops", "failed", t.query(f"execute if entity {leads}", "Test (passed|failed)"))
    use()
    far = f"tp {one(cow)} {x - 40} {y} {z}"
    happens.of("too far", kinds, lambda: t.console(far), wait=1)


@test(alone=True, broken={"nothing happens": "it finds a target"})
def entity_targets(t):
    t.bot("Near", at=t.at(0, -60))
    happens = Happenings(t)
    husk, first, second = (f"{name}{t.number}" for name in ("husk", "first", "second"))
    x, y, z = t.at()
    hunt = lambda: t.console(f"summon husk {x} {y} {z} {{Tags:[\"{husk}\"],Silent:1b,attributes:[{{id:\"movement_speed\",base:0d}}]}}")
    targets = dict(kinds=["minecraft:husk"], events=("EntityTargetEvent",))
    summon(t, "villager", first, dx=6)
    happens.of("it finds a target", work=hunt, until="CLOSEST_ENTITY", times=1, **targets)
    happens.of("the target dies", work=lambda: t.console(f"kill @e[tag={first}]"), until="TARGET_DIED", times=1, **targets)
    summon(t, "cow", f"other{t.number}", dz=6)

    def target():
        summon(t, "villager", second, dx=-6)
        time.sleep(3)
        return t.server.probe(f"entity-target {husk}")

    t.equal("a plugin names another target", "minecraft:cow", during(t, "EntityTargetEvent", f"event-target other{t.number}", target)[0])
    t.console(f"kill @e[tag=other{t.number}]", f"kill @e[tag={second}]")
    time.sleep(1.5)
    t.equal("a plugin forbids the target", None, during(t, "EntityTargetEvent", "cancel", target)[0])


@test(broken={"nothing is done": "the data of a new cow"})
def entity_care(t):
    """What plugins do in passing: with what they were given, with what is gone, from two threads."""
    t.bot("Near")
    tag = f"care{t.number}"
    x, y, z = t.at(4)
    if t.broken_by("nothing is done"):
        summon(t, "cow", f"{tag}cow", dx=4)
    else:
        same(t, "what it says", t.server.probe(f"entity-care {tag} world {x} {y} {z}"))
    time.sleep(1)
    for name, path, pattern in (
        ("cow", "BukkitValues", r"41"), ("one", "Item.count", r"data: 4$"), ("cart", "Items[0].count", r"data: 5$"),
        ("zombie", "HasVisualFire", "1b"), ("donkey", "Items", r"emerald.*diamond"), ("donkey", "CustomName", "Slow"),
    ):
        step = "the data of a new cow" if name == "cow" else f"the {path} of the {name}"
        t.like(step, pattern, data(t, tag + name, path))
    summon(t, "cow", f"{tag}gone")
    same(t, "one that is gone", t.server.probe(f"entity-gone {tag}gone"))
    t.like("it stays gone", "No entity", data(t, f"{tag}gone", "Health"))

    summon(t, "cow", f"{tag}race")
    same(t, "two threads", t.server.probe(f"entity-data-race {tag}race"))
    t.like("the last value", "race99", data(t, f"{tag}race", "BukkitValues"))

    summon(t, "zombie", f"{tag}armed", dx=-4, more='drop_chances:{head:2f},equipment:{head:{id:"minecraft:iron_helmet",count:1}}')
    summon(t, "cow", f"{tag}victim", dx=-5)
    # Whoever hears of deaths asks for the cause.
    same(t, "an attack", during(t, "EntityDeathEvent", "primary", lambda: t.server.probe(f"entity-attack {tag}armed {tag}victim"))[0])
    drops = during(t, "EntityDeathEvent", "death-save", lambda: t.server.probe(f"entity-kill {tag}armed"))[1]
    t.like("the helmet is one of the drops", "IRON_HELMET", str(drops))
    for path, pattern in (("CustomName", "Saved"), ("equipment.head.id", "iron_helmet"), ("Health", "7(.0)?f")):
        t.like(f"it lives on with its {path}", pattern, data(t, f"{tag}armed", path))
