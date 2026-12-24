# Region threading

Every world is split into regions of nearby active chunks. Each region ticks on its own schedule,
on a pool of region threads, so an overloaded region loses TPS without slowing the others down.

```toml
[region_threading]
enabled = true
threads = 0 # 0 picks three quarters of the CPU cores
whole_worlds = [] # worlds that are not split, see below
```

With `enabled = false` all worlds share one tick as before, and its work is spread over all cores.
That is the better choice when all players are in one place: a single region runs the ticks of its
blocks and redstone on one thread either way.

## Regions

`crates/pumpkin-region` groups chunks into sections of 8x8 chunks. A region owns the sections with
active chunks and a ring of empty ones around them, so two regions are never direct neighbours.

- Regions that come close to each other merge. If one of them is ticking, the merge waits until
  that tick ends, and neither region starts a new one before.
- After a tick, a region whose sections fell apart splits.
- Chunks that no region owns, for example loaded chunks outside the simulation distance, belong to
  the *root region*.

The tick of the root region is the server tick (`Server::tick`). It also does what concerns a
whole world: time and weather, chunk tickets, light, saving, custom spawners such as phantoms and
patrols, and the packets of players in the credits.

With `/tick step` and `/tick sprint` the server tick counts the ticks, and every region runs each
of them once. In a sprint the server tick waits for the slowest region.

## Whole worlds

Some worlds are better off in one piece, for example a spawn or a lobby.

```toml
[region_threading]
whole_worlds = ["spawn"]
```

Such a world is one region from its loading to its unloading, and one thread ticks all of it. The
region owns every chunk of the world, also the loaded ones that don't tick. Nothing else uses the
thread, which is called `World-spawn`.

A world goes by the name of its folder or by its key, with or without `minecraft:`, in upper or
lower case. The dimensions of the main world share a folder, so only its overworld goes by that
name (`world`) and the others are `the_nether` and `the_end`. `"*"` stands for every world. The
world may also come later, from a plugin. If no world has the name at start, the log says so once.

**A map of your own, step by step**

1. Stop the server and put the folder of the map next to the one of the main world, for example
   `Spawn` next to `world`. If Phynix has taken over an old server, `world` is in the folder
   `phynix`, and `Spawn` goes there too. Upper and lower case count here. Keep a copy: the server
   writes to it.
2. Start the server. If the map lies in the void, like many lobbies, run
   `/phynix config add world.void_worlds Spawn` first. Without it the server makes normal terrain
   around the map and saves it.
3. Run `/phynix worlds load Spawn`. From now on it is loaded at every start.
4. `/phynix worlds whole Spawn` keeps it in one piece after the next restart.
5. `/phynix worlds spawn Spawn` has new players start there, and dead ones without a bed come back
   there. To set the place in it, go there with `/phynix worlds teleport Spawn` and type
   `/setworldspawn` in the game, where you stand. In the console this command changes the spawn of
   the main world.

The commands write these settings, which you can also set by hand before a start:

```toml
[world]
extra_worlds = ["Spawn"]
spawn_world = "Spawn"
void_worlds = ["Spawn"] # only for a map in the void

[region_threading]
whole_worlds = ["Spawn"]
```

A map from an older Minecraft has to be upgraded first. Open it once in Minecraft of the server's
version with "Optimize World", or start Minecraft's own server on it with `--forceUpgrade`.

Java plugins know the map as soon as it is loaded. If one of them reads its worlds only at the start,
restart the server.

If the folder is missing or damaged at a start, the server starts without the map and names it in
the log. No new world takes its place. The same goes for a map without a `level.dat`: without its seed
the land around it would be made anew and not fit. That is no matter in `void_worlds`. Copy the whole folder of a map, not only `region`. Players who left there join at the spawn, and are back in
their old place when the map is there again. `/phynix worlds unload Spawn` takes the map off until
the next start, `/phynix worlds forget Spawn` for good. Neither deletes files.

Players get from one world to the other with `/phynix worlds teleport`, with a plugin, or by dying.
Who leaves the server in `Spawn` joins there again. Nether and End portals in it lead to the Nether
and the End of the main world.

**When to use it**

- Its plugins or its redstone need the whole world on one thread. Nothing there depends on
  distances: pearls, hoppers and teleports inside the world never cross a region.
- It should keep its TPS whatever happens elsewhere. An overloaded farm world can't slow it down,
  and the other way round.

**What it costs**

- One thread does everything in that world: players, mobs, blocks, light, time and weather, and the
  chunk packets for its players. Nobody helps it, so a world with many players far from each other
  is better split. In our test 100 players who walked, fought, built and opened chests in one such world were the
  limit, on a machine with 4 cores that also ran the players.
- The thread comes on top of `threads`. The server needs a core to spare for every whole world, or
  they all compete.
- When it is overloaded, everything in it slows down together, its time of day too.

Commands of its players run in its tick, and those of the console while it stands still, see
[Commands](#commands). Scheduled tasks and other world calls of Wasm and native plugins are not
part of its tick: they run on another thread, at the same time as the tick, and so does a command
that such a plugin sends. Other threads also read its blocks.

It also works with `enabled = false`: the worlds in the list then tick on their own threads, and all
others share the server tick.

In the code, the root region of such a world owns everything and `World::tick` does all of the work,
as without region threading. Only the thread is another one, and the server tick leaves the world
alone (`WorldRegions::is_whole`).

## Rules for code in a region tick

A region tick may only change what its region owns. For everything else:

- **Leave it to the owner.** `World::post(chunk, |mail| ...)` puts something into the mailbox of
  the region that owns the chunk: block changes, block events, portal teleports and so on. Only
  the tick of a region empties its mailbox, and passes on what the region no longer owns.
- **Ask who owns it.** `World::owns(region, chunk)` and `World::region_at(chunk)`.
- **Don't count world ages.** A region that can't keep up skips some. Use
  `World::world_age_passed(interval)` instead of `get_world_age() % interval == 0`. Scheduled block
  and fluid ticks count the ticks of the region.
- **Use one clock for a timer.** `World::get_world_age()` is the age in the current region and can
  be a second behind the shared one in `World::level_time`. Don't compare one with the other.
- **Spread work with `RegionJobs`.** Idle threads of the simulation pool then help the region thread.
  Don't use rayon directly: one of its threads that waits takes on any other work, even the whole
  tick of another region.
- **Tick an entity only with its claim.** `Entity::claim_tick` keeps an entity that just crossed
  into another region from ticking twice at the same time.
- **Unload only what nobody ticks.** A region goes on with the chunks it had at the start of its
  tick, also with those that stopped being active meanwhile. `Level::hold_unloads` keeps such
  chunks loaded, and `World::retain_ticking_entities` tells whether a chunk is one of them.

Block and chunk data can be read from every thread, like before.

Never wait for a region in a plugin call. The region may be waiting for that plugin.

## Commands

- **Players:** the region of the player runs the command in its tick, right when it handles the
  packet. A slow command holds up that region only. What it changes in other regions happens while
  those keep ticking. What `/give`, `/loot` and `/item` hand to a player of another region arrives at
  the start of that player's next tick.
- **Console:** the next server tick runs the command, and no region ticks meanwhile. So each one
  waits for the ticks in progress, and a slow one holds up everything. After 5 seconds the command
  fails, and the console says which region it waited for.
- **Datapacks:** the same goes for the functions of `#minecraft:tick` and `/schedule`. A datapack
  with a tick function therefore ties the regions together again. While a tick hangs, the functions
  of `#minecraft:tick` are left out and those of `/schedule` wait. The log says so once.
- Console commands that change no world need no pause and also work while a tick hangs: `stop`,
  `list`, `tps`, `regionprofile`, `say`, `msg`, `kick`, `ban`, `op`, `whitelist`, `save-all`, the
  pages of `/phynix` and a few more.
- `ban`, `pardon`, `op`, `deop` and `whitelist` may have to ask a web service for a player. They
  return at once then, and answer when the service does.
- `save-all`, `spreadplayers`, `fetchprofile`, `test`, `plugin` and `perf` finish in the
  background.

A plugin that waits in a command for a packet of the same player, or for the next tick, never gets
it.

## Tools

| Command | Shows |
| --- | --- |
| `/tps [regions]` | the state of the server and its busiest regions. A whole world goes by its name. Click a region of the main world, its Nether or its End to teleport there. For other worlds use `/phynix regions` |
| `/regionprofile` | what the region around you spends its time on, and its most common entities |
| `/regionprofile all` | how many regions there are, and the 20 busiest |
| `/tpsbar`, `/rambar`, `/regionbar` | `[players] [boss_bar\|action_bar]`: a bar that updates every second |

A watchdog logs region ticks that take longer than five seconds, with the place and what the
region was doing.
