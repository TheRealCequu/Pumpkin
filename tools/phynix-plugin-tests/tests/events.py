"""Which events a plugin gets, how often and with which values."""

import re
import time

from bots import SHIFT_CLICK
from testing import test

GRASS = "minecraft:grass_block[snowy=false]"
CHEST = "CHEST 27"

# What has to come out of `play` by the documentation of Bukkit: how often, None where that says nothing, and the values
# of the first one. Places are relative to the test's place, y is the height in the world.
EXPECTED = {
    "AsyncPlayerPreLoginEvent": (2, {"async": True, "getName": "Other", "getLoginResult": "ALLOWED"}),
    "PlayerJoinEvent": (2, {"getPlayer": "Other", "getJoinMessage": "\u00a7eOther joined the game"}),
    "PlayerQuitEvent": (1, {"getPlayer": "Player", "getQuitMessage": "\u00a7ePlayer left the game", "getReason": "DISCONNECTED"}),
    "AsyncPlayerChatEvent": (1, {"async": True, "getPlayer": "Player", "getMessage": "good morning"}),
    "AsyncChatEvent": (1, {"async": True, "getPlayer": "Player"}),
    "PlayerCommandPreprocessEvent": (1, {"getPlayer": "Player", "getMessage": "/list"}),
    "PlayerItemHeldEvent": (3, {"getPreviousSlot": "0", "getNewSlot": "1"}),
    "PlayerToggleSneakEvent": (2, {"getPlayer": "Player", "isSneaking": "True"}),
    "BlockDamageEvent": (1, {"getBlock": f"world x+2 y-61 z+0 {GRASS}", "getBlockFace": "UP", "getInstaBreak": "False"}),
    "BlockBreakEvent": (1, {"getBlock": f"world x+2 y-61 z+0 {GRASS}", "getPlayer": "Player", "isDropItems": "True"}),
    "BlockDropItemEvent": (1, {"getBlockState": f"world x+2 y-61 z+0 {GRASS}", "getPlayer": "Player"}),
    "BlockPlaceEvent": (
        1,
        {
            "getBlock": "world x+2 y-60 z+1 minecraft:stone",
            "getBlockAgainst": f"world x+2 y-61 z+1 {GRASS}",
            "getBlockReplacedState": "world x+2 y-60 z+1 minecraft:air",
            "getHand": "HAND",
        },
    ),
    "PlayerInteractEvent": (
        None,
        {
            "getAction": "LEFT_CLICK_BLOCK",
            "getClickedBlock": f"world x+2 y-61 z+0 {GRASS}",
            "getBlockFace": "UP",
            "getHand": "HAND",
            "getItem": "8 minecraft:stone mark 1",
        },
    ),
    "InventoryOpenEvent": (1, {"getPlayer": "Player", "getInventory": CHEST}),
    "InventoryClickEvent": (
        1,
        {
            "getAction": "MOVE_TO_OTHER_INVENTORY",
            "getClick": "SHIFT_LEFT",
            "getClickedInventory": CHEST,
            "getCurrentItem": "5 minecraft:stone mark 2",
            "getRawSlot": "0",
            "getSlotType": "CONTAINER",
        },
    ),
    "InventoryCloseEvent": (1, {"getPlayer": "Player", "getInventory": CHEST}),
    "PlayerDropItemEvent": (1, {"getPlayer": "Player", "getItemDrop": "minecraft:item"}),
    "EntityPickupItemEvent": (None, {"getEntity": "Player", "getItem": "minecraft:item", "getRemaining": "0"}),
    "EntityDamageByEntityEvent": (1, {"getEntity": "minecraft:pig", "getDamager": "Player", "getCause": "ENTITY_ATTACK"}),
    "PlayerItemConsumeEvent": (1, {"getPlayer": "Player", "getItem": "1 minecraft:bread"}),
    "FoodLevelChangeEvent": (None, {"getEntity": "Player"}),
    "PlayerLevelChangeEvent": (None, {"getOldLevel": "0", "getNewLevel": "3"}),
    "PlayerGameModeChangeEvent": (2, {"getPlayer": "Player", "getNewGameMode": "CREATIVE", "getCause": "COMMAND"}),
    "PlayerTeleportEvent": (None, {"getPlayer": "Other", "getCause": "COMMAND", "hasChangedPosition": "True"}),
    "BlockPistonExtendEvent": (1, {"getDirection": "EAST", "getBlocks": "[]", "isSticky": "False"}),
    "BlockRedstoneEvent": (None, {"getOldCurrent": "0", "getNewCurrent": "15"}),
    "EntityExplodeEvent": (1, {"getEntity": "minecraft:tnt"}),
    "PlayerDeathEvent": (1, {"getEntity": "Player", "getDeathMessage": "Player was killed"}),
    "PlayerRespawnEvent": (1, {"getPlayer": "Player", "getRespawnReason": "DEATH", "isBedSpawn": "False"}),
    "WorldSaveEvent": (None, {}),
}


def play(t, bot):
    """One player's day."""
    spot = t.at(2, 1)
    bot.do("chat", text="good morning")
    bot.command("list")
    t.give(bot, 1, 8)
    bot.hold(1)
    bot.hold(0)
    if not t.broken_by("the block isn't broken"):
        bot.do("dig", at=t.at(2, 0, -1), ticks=30)
    bot.do("use_on", at=t.at(2, 1, -1), face=1)
    bot.wait_block(*spot, "minecraft:stone")
    t.chest(t.at(-2, 0), mark=2, count=5)
    if bot.open(*t.at(-2, 0)):
        bot.click(0, mode=SHIFT_CLICK)
    bot.close()
    bot.do("look", yaw=0, pitch=90)
    bot.do("drop")
    time.sleep(3)
    bot.do("sneak", on=True)
    bot.do("sneak", on=False)
    x, y, z = t.at(0, 2)
    t.console(f"summon minecraft:pig {x}.5 {y} {z}.5 {{NoAI:1b,Health:1f}}")
    time.sleep(1)
    pigs = [e for e in bot.entities("pig") if abs(e["position"][0] - x) < 2 and abs(e["position"][2] - z) < 2]
    if t.equal("the pig is there", 1, len(pigs)):
        bot.do("attack", entity=pigs[0]["id"])
    t.console(f"effect give {bot.name} minecraft:hunger 5 255")
    time.sleep(6)
    t.console(f"item replace entity {bot.name} hotbar.3 with minecraft:bread")
    bot.hold(3)
    bot.sync()
    bot.do("use", ticks=45)
    t.console(f"experience add {bot.name} 3 levels")
    t.console(f"gamemode creative {bot.name}", f"gamemode survival {bot.name}")
    x, y, z = t.at(-4, 4)
    t.console(f"setblock {x} {y} {z} minecraft:piston[facing=east]", f"setblock {x} {y} {z - 1} minecraft:redstone_block",
              f"setblock {x} {y} {z - 2} minecraft:redstone_wire")
    t.console(f"summon minecraft:tnt {x - 6}.5 {y} {z - 6}.5 {{fuse:1}}")
    time.sleep(1)
    t.console("save-all")
    t.console(f"kill {bot.name}")
    bot.do("respawn")
    time.sleep(1)
    bot.leave()
    time.sleep(1)


@test(alone=True, broken={"the block isn't broken": "BlockBreakEvent"})
def events_of_a_day(t):
    """Two players join, one of them does many things. Each kind of event is a step."""
    t.server.probe(f"record 3 {' '.join(EXPECTED)}")
    t.bot("Other", at=t.at(0, 6))
    play(t, t.bot("Player", op=True))
    counts = t.server.probe("counts")
    lines = [line for line in t.server.journal() if "event" in line]
    for event, (number, values) in EXPECTED.items():
        first = next((normal(t, line) for line in lines if line["event"] == event), {})
        if event == "WorldSaveEvent":
            # The server saves its worlds at the same time, any of them can be the first.
            first.pop("getWorld", None)
        t.same_as_paper(f"{event}, all values", {"number": counts.get(event), **first})
        expected = {"number": number, **values} if number else {"comes": True, **values}
        got = {"number": counts.get(event)} if number else {"comes": bool(counts.get(event))}
        t.equal(event, expected, {**got, **{key: first.get(key) for key in values}})


def normal(t, line):
    """Without what differs from run to run: the test's place and the names of its bots."""
    values = {"async": line["async"], "cancelled": line["cancelled"]}
    for getter, value in line["values"].items():
        text = str(value)
        for label in ("Player", "Other", "Builder"):
            text = text.replace(t.name_of(label), label)
        values[getter] = re.sub(
            r"\b(world) (-?\d+) (-?\d+) (-?\d+)",
            lambda m: f"{m[1]} x{int(m[2]) - t.x:+} y{m[3]} z{int(m[4]) - t.z:+}",
            text,
        )
    return values
