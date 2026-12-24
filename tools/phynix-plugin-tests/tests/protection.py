"""What plugins need to protect an area: each thing works, does nothing when a plugin is against it, and says who did it."""

import re
import time

from testing import test
from tests.blocks import during, put, settled, slot
from tests.events import normal

RECORDED = [
    "BlockGrowEvent", "BlockFadeEvent", "StructureGrowEvent", "PortalCreateEvent", "EntityChangeBlockEvent", "EntityInteractEvent",
]


class Place:
    """One block of the test's place, and what happens to it."""

    def __init__(self, t, dx, dz, dy=0):
        self.t, self.position = t, t.at(dx, dz, dy)

    def set(self, block):
        put(self.t, self.position, block)

    def has(self, block):
        return self.t.server_block(self.position, f"minecraft:{block}")


def check(t, what, event, prepare, act, happened, untouched):
    """Without a listener it happens. With one that cancels, everything is as before."""
    prepare()
    found = []
    during(t, event, "cancel", lambda: (act(), found.extend((happened(), untouched()))))
    t.equal(f"{what}: nothing happens when a plugin is against it", [False, True], found)
    prepare()
    act()
    t.equal(f"{what}: it happens", True, happened())


def fast_ticks(t, seconds=3):
    """At least that long, and at least 40 ticks, because this much work can slow the server down."""
    clock = lambda: int(re.search(r"time is (\d+)", t.query("time query gametime", r"time is \d+"))[1])
    t.console("gamerule minecraft:random_tick_speed 1000")
    start, deadline = clock(), time.monotonic() + 30
    time.sleep(seconds)
    while clock() < start + 40 and time.monotonic() < deadline:
        time.sleep(0.2)
    t.console("gamerule minecraft:random_tick_speed 0")
    time.sleep(0.3)


def summon(t, kind, position, more=""):
    x, y, z = position
    t.console(f"summon minecraft:{kind} {x}.5 {y} {z}.5 {{Tags:[\"guest{t.number}\"]{more}}}")
    time.sleep(1.5)


def gone(t):
    t.console(f"kill @e[tag=guest{t.number}]", "kill @e[type=item]")
    time.sleep(1.2)  # What dies still pushes others for a second.


@test(alone=True, broken={"no plugin is against it": "falling sand: nothing happens when a plugin is against it"})
def protection_world(t):
    """Plants, trees, ice, portals, and what mobs do to blocks."""
    bot = t.bot("Builder", op=True)
    t.server.probe(f"record 200 {' '.join(RECORDED)}")
    t.console("gamerule minecraft:random_tick_speed 0")

    cane, above = Place(t, 3, 3), Place(t, 3, 3, 1)
    Place(t, 4, 3, -1).set("water")
    def plant():
        above.set("air")
        cane.set("sugar_cane[age=15]")
    check(t, "sugar cane", "BlockGrowEvent", plant, lambda: fast_ticks(t), lambda: above.has("sugar_cane"), lambda: cane.has("sugar_cane"))
    cane.set("air")

    ice = Place(t, -3, 3, -1)  # In the ground, or its water would wash the sapling away.
    Place(t, -4, 3, -1).set("glowstone")
    check(t, "ice", "BlockFadeEvent", lambda: ice.set("ice"), lambda: fast_ticks(t), lambda: not ice.has("ice"), lambda: ice.has("ice"))
    ice.set("dirt")

    sapling, top = Place(t, 0, 3), Place(t, 0, 3, 2)
    def sow():
        Place(t, 0, 3, 1).set("air")
        sapling.set("birch_sapling[stage=1]")
    def fertilize(times):
        slot(t, bot, "bone_meal", 64)
        for _ in range(times):
            bot.do("use_on", at=sapling.position, face=1)
            bot.sync()
    check(t, "a birch", "StructureGrowEvent", sow, lambda: fertilize(20), lambda: top.has("birch_log"), lambda: sapling.has("birch_sapling"))
    x, y, z = sapling.position
    t.console(f"fill {x - 3} {y} {z - 3} {x + 3} {y + 9} {z + 3} minecraft:air")

    fire = Place(t, 0, -4)
    x, y, z = fire.position
    t.console(f"fill {x - 1} {y - 1} {z} {x + 2} {y + 3} {z} minecraft:obsidian")
    def empty():
        t.console(f"fill {x} {y} {z} {x + 1} {y + 2} {z} minecraft:air")
        slot(t, bot, "flint_and_steel")
    t.put(bot, t.at(0, -2))
    check(t, "a nether portal", "PortalCreateEvent", empty, lambda: bot.do("use_on", at=(x, y - 1, z), face=1),
          lambda: fire.has("nether_portal"), lambda: Place(t, 1, -4, 1).has("air"))
    t.console(f"fill {x - 1} {y} {z} {x + 2} {y + 3} {z} minecraft:air", f"fill {x - 1} {y - 1} {z} {x + 2} {y - 1} {z} minecraft:grass_block")
    t.put(bot, t.at())

    sand, fallen = Place(t, 4, 0, 4), Place(t, 4, 0)
    def pile():
        fallen.set("air")
        sand.set("air")
    event = "BlockGrowEvent" if t.broken_by("no plugin is against it") else "EntityChangeBlockEvent"
    check(t, "falling sand", event, pile, lambda: (sand.set("sand"), time.sleep(2)), lambda: fallen.has("sand"), lambda: sand.has("sand"))
    pile()

    field = Place(t, -4, -1, -1)
    drop = (field.position[0], field.position[1] + 5, field.position[2])
    for event in ("EntityInteractEvent", "EntityChangeBlockEvent"):
        check(t, f"trampling, {event}", event, lambda: (gone(t), field.set("farmland[moisture=7]")), lambda: summon(t, "cow", drop, ",Health:1000f"),
              lambda: field.has("dirt"), lambda: field.has("farmland"))
    gone(t)

    plate = Place(t, -4, -4)
    check(t, "a pressure plate", "EntityInteractEvent", lambda: (gone(t), plate.set("stone_pressure_plate")),
          lambda: summon(t, "cow", plate.position, ",NoAI:1b"), lambda: plate.has("stone_pressure_plate[powered=true]"),
          lambda: plate.has("stone_pressure_plate[powered=false]"))
    gone(t)

    values_like_paper(t, [event for event in RECORDED if event not in ("BlockFadeEvent", "EntityChangeBlockEvent")])


# What is refused is tried again and again, or a step before it was rolled.
AGAIN = ("InventoryPickupItemEvent", "InventoryMoveItemEvent", "EntityInteractEvent", "StructureGrowEvent")


def values_like_paper(t, events):
    lines = [line for line in t.server.journal() if "event" in line]
    counts = t.server.probe("counts")
    for event in events:
        seen = [settled(normal(t, line)) for line in lines if line["event"] == event]
        if event in ("MoistureChangeEvent", "BlockGrowEvent"):  # How far it gets is rolled.
            seen = [next(iter([values for values in seen if values["cancelled"] == cancelled]), None) for cancelled in (True, False)]
        for values in filter(None, seen):
            if event == "StructureGrowEvent":  # How high it grows and which corners have leaves is rolled.
                values["getBlocks"] = values["getBlocks"][:200]
            if "getDrops" in values:  # So is how much a sheep gives.
                values["getDrops"] = values["getDrops"].split("',")[0].strip("[]'")
            if event == "PortalCreateEvent":  # The order of the frame doesn't matter.
                values["getBlocks"] = sorted(values["getBlocks"].strip("[]'").split("', '"))
        if event in AGAIN:
            seen = [values for at, values in enumerate(seen) if values not in seen[:at]]
        t.equal(f"{event} comes", True, bool(counts.get(event)))
        t.same_as_paper(f"{event}, all values", seen)


THINGS = [
    "HangingPlaceEvent", "HangingBreakEvent", "HangingBreakByEntityEvent", "PlayerItemFrameChangeEvent", "PlayerArmorStandManipulateEvent",
    "EntityPlaceEvent", "VehicleCreateEvent", "VehicleDamageEvent", "VehicleDestroyEvent", "VehicleEnterEvent", "VehicleExitEvent",
    "PlayerLeashEntityEvent", "PlayerUnleashEntityEvent", "EntityUnleashEvent", "PlayerShearEntityEvent", "PlayerBucketEntityEvent",
    "InventoryMoveItemEvent", "InventoryPickupItemEvent", "MoistureChangeEvent",
]


@test(alone=True, broken={"no plugin is against it": "a boat is hit: nothing happens when a plugin is against it"})
def protection_things(t):
    """What players do with frames, stands, vehicles and animals, and what hoppers take."""
    bot = t.bot("Builder", op=True)
    t.console(f"effect give {bot.name} minecraft:resistance infinite 255 true")
    t.server.probe(f"record 200 {' '.join(THINGS)}")
    t.console("gamerule minecraft:random_tick_speed 0", "gamerule minecraft:spawn_mobs false")

    def there(kind, more=""):
        return "passed" in t.query(f"execute if entity @e[type={kind},distance=..64,x={t.x},y={t.y},z={t.z}{more}]", "Test (passed|failed)")

    def near(kind):
        bot.sync()
        return min(bot.entities(kind), key=lambda one: abs(one["position"][0] - t.x) + abs(one["position"][2] - t.z))["id"]

    def click(kind):
        bot.do("interact", entity=near(kind))
        bot.sync()

    def hit(kind):
        time.sleep(0.5)  # A sword needs its time between two hits.
        bot.do("attack", entity=near(kind))
        time.sleep(0.4)

    def holds(item):
        return f'"minecraft:{item}"' in t.query(f"data get entity {bot.name} Inventory[{{Slot:0b}}].id", "entity data|Found no elements")

    def clear():
        # What is killed may leave items.
        for _ in range(2):
            t.console(f"kill @e[type=!player,distance=..64,x={t.x},y={t.y},z={t.z}]")
            time.sleep(0.2)

    def clean(item, *commands, count=1):
        def prepare():
            clear()
            slot(t, bot, item, count)
            t.console(*commands)
            time.sleep(0.5)
        return prepare

    wall = t.at(0, 2)
    x, y, z = wall
    t.console(f"setblock {x} {y} {z} minecraft:stone")
    on_wall = lambda: (bot.do("use_on", at=wall, face=2), bot.sync())
    for kind in ("item_frame", "painting"):
        check(t, f"a {kind} is placed", "HangingPlaceEvent", clean(kind), on_wall,
              lambda: there(kind), lambda: not there(kind) and holds(kind))
    facing = f"summon minecraft:item_frame {x}.5 {y + 0.5} {z - 0.03125} {{Facing:2b}}"
    full = f'summon minecraft:item_frame {x}.5 {y + 0.5} {z - 0.03125} {{Facing:2b,Item:{{id:"minecraft:stone",count:1}}}}'
    check(t, "an item is put into a frame", "PlayerItemFrameChangeEvent", clean("diamond", facing), lambda: click("item_frame"),
          lambda: there("item_frame", ",nbt={Item:{}}"), lambda: holds("diamond"))
    check(t, "an item is turned", "PlayerItemFrameChangeEvent", clean("air", full), lambda: click("item_frame"),
          lambda: there("item_frame", ",nbt={ItemRotation:1b}"), lambda: there("item_frame", ",nbt={ItemRotation:0b}"))
    check(t, "an item is knocked out", "PlayerItemFrameChangeEvent", clean("air", full), lambda: hit("item_frame"),
          lambda: not there("item_frame", ",nbt={Item:{}}"), lambda: there("item_frame", ",nbt={Item:{}}"))
    check(t, "a frame is broken", "HangingBreakEvent", clean("air", facing), lambda: hit("item_frame"),
          lambda: not there("item_frame"), lambda: there("item_frame"))
    arrow = f"summon minecraft:arrow {x - 1}.5 {y + 0.5} {z - 1}.97 {{Motion:[1.0,0.1,0.0]}}"
    check(t, "an arrow breaks a frame", "HangingBreakEvent", clean("air", facing), lambda: (t.console(arrow), time.sleep(1.5)),
          lambda: not there("item_frame"), lambda: there("item_frame"))
    tnt = f"summon minecraft:tnt {x}.5 {y} {z - 2}.5 {{fuse:1}}"
    check(t, "an explosion breaks a frame", "HangingBreakEvent",
          clean("air", f"setblock {x} {y} {z} minecraft:obsidian", facing), lambda: (t.console(tnt), time.sleep(1)),
          lambda: not there("item_frame"), lambda: there("item_frame"))
    t.console(f"fill {x - 5} {y - 1} {z - 8} {x + 5} {y - 1} {z + 5} minecraft:grass_block", f"setblock {x} {y} {z} minecraft:stone")
    check(t, "a frame loses its wall", "HangingBreakEvent", clean("air", f"setblock {x} {y} {z} minecraft:stone", facing),
          lambda: (t.console(f"setblock {x} {y} {z} minecraft:air"), time.sleep(6)),
          lambda: not there("item_frame"), lambda: there("item_frame"))

    x, y, z = t.at(0, 2)
    t.console(f"setblock {x} {y} {z} minecraft:air")
    stand = f"summon minecraft:armor_stand {x}.5 {y} {z}.5"
    check(t, "armour for a stand", "PlayerArmorStandManipulateEvent", clean("diamond_boots", stand), lambda: click("armor_stand"),
          lambda: there("armor_stand", ",nbt={equipment:{feet:{}}}"), lambda: holds("diamond_boots"))
    ground = t.at(0, 2, -1)
    on_ground = lambda: (bot.do("use_on", at=ground, face=1), bot.sync())
    check(t, "a stand is placed", "EntityPlaceEvent", clean("armor_stand"), on_ground,
          lambda: there("armor_stand"), lambda: not there("armor_stand") and holds("armor_stand"))

    boat = f"summon minecraft:oak_boat {x}.5 {y} {z}.5"
    event = "MoistureChangeEvent" if t.broken_by("no plugin is against it") else "VehicleDamageEvent"
    check(t, "a boat is hit", event, clean("diamond_sword", boat), lambda: hit("oak_boat"), lambda: not there("oak_boat"), lambda: there("oak_boat"))
    check(t, "a boat is broken", "VehicleDestroyEvent", clean("diamond_sword", boat), lambda: hit("oak_boat"),
          lambda: not there("oak_boat"), lambda: there("oak_boat"))
    rides = lambda: "has the following" in t.query(f"data get entity {bot.name} RootVehicle", "has the following|Found no")
    check(t, "a boat is entered", "VehicleEnterEvent", clean("air", boat), lambda: click("oak_boat"), rides, lambda: not rides())
    def leave():
        t.console(f"ride {bot.name} dismount")
        time.sleep(0.5)
    clear()
    t.put(bot, t.at())
    check(t, "a boat is left", "VehicleExitEvent", lambda: (clean("air", boat)(), click("oak_boat")), leave, lambda: not rides(), rides)
    clear()
    t.put(bot, t.at())

    cow = f"summon minecraft:cow {x}.5 {y} {z}.5 {{NoAI:1b,Health:10f}}"
    leashed = lambda: there("cow", ",nbt={leash:{}}")
    check(t, "a leash", "PlayerLeashEntityEvent", clean("lead", cow), lambda: click("cow"), leashed, lambda: holds("lead") and not leashed())
    def on_leash():
        clean("lead", cow)()
        click("cow")
    check(t, "a leash comes off", "PlayerUnleashEntityEvent", on_leash, lambda: click("cow"), lambda: not leashed(), leashed)

    sheep = f"summon minecraft:sheep {x}.5 {y} {z}.5 {{NoAI:1b}}"
    check(t, "shears", "PlayerShearEntityEvent", clean("shears", sheep), lambda: click("sheep"),
          lambda: there("sheep", ",nbt={Sheared:1b}"), lambda: there("sheep", ",nbt={Sheared:0b}") and not there("item"))
    cod = f"summon minecraft:cod {x}.5 {y} {z}.5 {{NoAI:1b}}"
    check(t, "a fish in a bucket", "PlayerBucketEntityEvent", clean("water_bucket", cod), lambda: click("cod"),
          lambda: holds("cod_bucket"), lambda: holds("water_bucket") and there("cod"))
    clear()

    hopper, chest = Place(t, 4, 2), Place(t, 4, 2, 1)
    items = lambda place: t.server.probe("container world {} {} {}".format(*place.position))
    def fill():
        chest.set("air")
        hopper.set("air")
        hopper.set("hopper[facing=down]")
        chest.set('chest{Items:[{Slot:0b,id:"minecraft:diamond",count:3}]}')
    check(t, "a hopper takes from a chest", "InventoryMoveItemEvent", clear, lambda: (fill(), time.sleep(2.5)),
          lambda: items(hopper) == {"0": "3 diamond"} and items(chest) == {}, lambda: items(chest) == {"0": "3 diamond"} and items(hopper) == {})
    chest.set("air")
    def throw():
        hopper.set("air")
        hopper.set("hopper[facing=down]")
        px, py, pz = chest.position
        t.console(f'summon minecraft:item {px}.5 {py} {pz}.5 {{Item:{{id:"minecraft:emerald",count:2}}}}')
        time.sleep(1.5)
    check(t, "a hopper takes what lies there", "InventoryPickupItemEvent", clear, throw,
          lambda: items(hopper) == {"0": "2 emerald"} and not there("item"), lambda: items(hopper) == {} and there("item"))
    hopper.set("air")

    field = Place(t, 4, -4, -1)
    check(t, "a field dries", "MoistureChangeEvent", lambda: field.set("farmland[moisture=7]"), lambda: fast_ticks(t),
          lambda: not field.has("farmland[moisture=7]"), lambda: field.has("farmland[moisture=7]"))
    values_like_paper(t, [event for event in THINGS if event != "HangingBreakByEntityEvent"])


FIGHTS = [
    "ProjectileHitEvent", "EntityShootBowEvent", "ExplosionPrimeEvent", "EntityTransformEvent", "EntityZapEvent", "PigZapEvent",
    "BlockDispenseArmorEvent", "EntityKnockbackEvent", "EntityKnockbackByEntityEvent", "EntityDamageByEntityEvent", "PlayerTeleportEvent",
]


@test(alone=True, broken={"no plugin is against it": "a cow is hit: nothing happens when a plugin is against it"})
def protection_fights(t):
    """Shots, blasts, lightning, hits and pearls."""
    bot = t.bot("Builder", op=True)
    t.console(f"effect give {bot.name} minecraft:resistance infinite 255 true", "gamerule minecraft:random_tick_speed 0", "gamerule minecraft:spawn_mobs false")
    t.server.probe(f"record 200 {' '.join(FIGHTS)}")
    x, y, z = t.at(0, 3)

    def there(kind, more=""):
        return "passed" in t.query(f"execute if entity @e[type={kind},distance=..64,x={t.x},y={t.y},z={t.z}{more}]", "Test (passed|failed)")

    def clear():
        for _ in range(4):  # Slimes split a second after they died, and what is killed leaves items.
            t.console(f"kill @e[type=!player,distance=..64,x={t.x},y={t.y},z={t.z}]")
            time.sleep(1.2 if there("slime") else 0.2)

    def with_mobs(*commands):
        return lambda: (clear(), t.console(*commands), time.sleep(0.5))

    def run(*commands, wait=1.5):
        return lambda: (t.console(*commands), time.sleep(wait))

    # A shot at a block, and what it does there.
    pot = Place(t, 0, 3)
    arrow = f"summon minecraft:arrow {x - 1}.5 {y + 0.5} {z}.5 {{Motion:[1.0,0.1,0.0]}}"
    check(t, "an arrow breaks a pot", "ProjectileHitEvent", lambda: (clear(), pot.set("air"), pot.set("decorated_pot")), run(arrow),
          lambda: not pot.has("decorated_pot"), lambda: pot.has("decorated_pot"))
    check(t, "and changes the block", "EntityChangeBlockEvent", lambda: (clear(), pot.set("air"), pot.set("decorated_pot")), run(arrow),
          lambda: not pot.has("decorated_pot"), lambda: pot.has("decorated_pot"))
    pot.set("air")

    cow = f"summon minecraft:cow {x}.5 {y} {z}.5 {{NoAI:1b,Health:10f}}"
    healthy = lambda: there("cow", ",nbt={Health:10f}")
    check(t, "an arrow hits a cow", "ProjectileHitEvent", with_mobs(cow), run(arrow), lambda: not healthy(), healthy)
    for event in ("EntityDamageByEntityEvent", "EntityDamageEvent"):
        name = "BlockGrowEvent" if t.broken_by("no plugin is against it") else event
        def hit():
            slot(t, bot, "stone_sword")
            time.sleep(1)
            bot.sync()
            bot.do("attack", entity=min(bot.entities("cow"), key=lambda one: abs(one["position"][0] - x) + abs(one["position"][2] - z))["id"])
            time.sleep(0.5)
        check(t, "a cow is hit", name, with_mobs(cow), hit, lambda: not healthy(), healthy)

    # A bow in the hand of a player.
    def shoot():
        bot.do("look", yaw=0, pitch=-30)
        bot.do("use", ticks=25)
        for _ in range(20):
            if there("arrow"):
                break
            time.sleep(0.1)
    def arm():
        clear()
        t.console(f"clear {bot.name}")
        slot(t, bot, "bow")
        t.console(f"item replace entity {bot.name} hotbar.1 with minecraft:arrow 5")
        time.sleep(0.5)
    check(t, "a bow", "EntityShootBowEvent", arm, shoot, lambda: there("arrow"), lambda: not there("arrow"))
    t.console(f"clear {bot.name}")

    # Whatever explodes asks first. The block beside it shows it.
    dirt = Place(t, 1, 3)
    def ready(*commands):
        def prepare():
            clear()
            t.console(f"fill {x - 5} {y - 5} {z - 5} {x + 5} {y - 1} {z + 5} minecraft:bedrock", f"fill {x - 5} {y} {z - 5} {x + 5} {y + 4} {z + 5} minecraft:air")
            dirt.set("dirt")
            t.console(*commands)
        return prepare
    ghast = f"summon minecraft:fireball {x}.5 {y + 2} {z}.5 {{Motion:[0.0,-0.5,0.0],acceleration_power:0.1,ExplosionPower:4}}"
    for kind, setup, act in (
        ("tnt", (), run(f"summon minecraft:tnt {x}.5 {y} {z}.5 {{fuse:1}}")),
        ("a creeper", (), run(f"summon minecraft:creeper {x}.5 {y} {z}.5 {{NoAI:0b,ignited:1b,Fuse:3s}}")),
        ("a fireball", (), run(ghast)),
        ("a cart with tnt", (f"setblock {x} {y} {z} minecraft:rail", f"summon minecraft:tnt_minecart {x}.5 {y} {z}.5 {{fuse:20}}"), lambda: time.sleep(2)),
        ("a crystal", (f"summon minecraft:end_crystal {x}.5 {y} {z}.5",), run(f"damage @e[type=end_crystal,limit=1,distance=..64,x={x},y={y},z={z}] 5")),
    ):
        check(t, f"{kind} explodes", "ExplosionPrimeEvent", ready(*setup), act, lambda: not dirt.has("dirt"), lambda: dirt.has("dirt"))
    skull = run(f"summon minecraft:wither_skull {x + 1}.5 {y + 2} {z}.5 {{Motion:[0.0,-0.5,0.0],acceleration_power:0.1}}")
    check(t, "a wither skull explodes", "ExplosionPrimeEvent", ready(), skull, lambda: not dirt.has("dirt"), lambda: dirt.has("dirt"))
    clear()
    t.console(f"fill {x - 5} {y - 5} {z - 5} {x + 5} {y - 2} {z + 5} minecraft:dirt", f"fill {x - 5} {y - 1} {z - 5} {x + 5} {y - 1} {z + 5} minecraft:grass_block",
              f"fill {x - 5} {y} {z - 5} {x + 5} {y + 4} {z + 5} minecraft:air")

    bolt = f"summon minecraft:lightning_bolt {x}.5 {y} {z}.5"
    sturdy = "{NoAI:1b,Health:20f,active_effects:[{id:\"minecraft:resistance\",amplifier:4,duration:-1},{id:\"minecraft:fire_resistance\",duration:-1}]}"
    for kind, other, event in (("pig", "zombified_piglin", "PigZapEvent"), ("villager", "witch", "EntityTransformEvent"), ("villager", "witch", "EntityZapEvent")):
        check(t, f"lightning turns a {kind}, {event}", event, with_mobs(f"summon minecraft:{kind} {x}.5 {y} {z}.5 {sturdy}"), run(bolt),
              lambda: there(other) and not there(kind), lambda: there(kind) and not there(other))
    t.console(f"fill {x - 1} {y} {z - 1} {x + 1} {y} {z + 1} minecraft:air")  # The fire of the lightning.
    slime = f"summon minecraft:slime {x}.5 {y} {z}.5 {{Size:1,NoAI:1b}}"
    check(t, "a slime splits", "EntityTransformEvent", with_mobs(slime), run(f"damage @e[type=slime,limit=1,distance=..64,x={x},y={y},z={z}] 100", wait=2.5),
          lambda: there("slime"), lambda: not there("slime"))

    dispenser = Place(t, 0, 3)
    wears = lambda: there("armor_stand", ",nbt={equipment:{head:{}}}")
    def load():
        clear()
        dispenser.set("air")
        Place(t, 0, 3, 1).set("air")
        dispenser.set('dispenser[facing=west]{Items:[{Slot:0b,id:"minecraft:diamond_helmet",count:1}]}')
        t.console(f"summon minecraft:armor_stand {x - 1}.5 {y} {z}.5")
        time.sleep(0.5)
    power = lambda: (Place(t, 0, 3, 1).set("redstone_block"), time.sleep(1))
    check(t, "a dispenser puts armour on", "BlockDispenseArmorEvent", load, power, wears, lambda: not wears())
    Place(t, 0, 3, 1).set("air")
    dispenser.set("air")
    clear()

    def aim():
        t.put(bot, t.at())
        slot(t, bot, "ender_pearl")
        bot.do("look", yaw=0, pitch=0)
        time.sleep(0.5)
    def far():
        return "passed" in t.query(f"execute if entity @a[name={bot.name},distance=3..64,x={t.x}.5,y={t.y},z={t.z}.5]", "Test (passed|failed)")
    check(t, "a pearl", "PlayerTeleportEvent", aim, lambda: (bot.do("use"), time.sleep(2.5)), far, lambda: not far())
    t.put(bot, t.at())
    for event in FIGHTS:
        t.equal(f"{event} comes", True, bool(t.server.probe("counts").get(event)))
    for event in ("ExplosionPrimeEvent", "EntityZapEvent", "PigZapEvent", "BlockDispenseArmorEvent"):
        seen = {str(sorted(normal(t, line).items())) for line in t.server.journal() if line.get("event") == event}
        t.same_as_paper(f"{event}, all values", sorted(seen))
