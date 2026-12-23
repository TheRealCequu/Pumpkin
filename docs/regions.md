# Region threading

Every world is split into regions of nearby active chunks. Each region ticks on its own schedule,
on a pool of region threads, so an overloaded region loses TPS without slowing the others down.
The principle comes from Folia.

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

Such a world is one region from its loading to its unloading, as if Paper ran it and the rest of
the server were Folia. The region owns every chunk of the world, also the loaded ones that don't
tick, and ticks on a thread that nothing else uses. The thread is called `World-spawn`.

A world goes by the name of its folder or by its key, with or without `minecraft:`, in upper or
lower case. The dimensions of the main world share a folder, so only its overworld goes by that
name (`world`) and the others are `the_nether` and `the_end`. `"*"` stands for every world. The
world may also come later, from a plugin. If no world has the name at start, the log says so once.

**When to use it**

- Its plugins or its redstone need the whole world on one thread. Nothing there depends on
  distances: pearls, hoppers and teleports inside the world never cross a region.
- It should keep its TPS whatever happens elsewhere. An overloaded farm world can't slow it down,
  and the other way round.

**What it costs**

- One thread does everything in that world: players, mobs, blocks, light, time and weather, and the
  chunk packets for its players. Nobody helps it, so a world with many players far from each other
  is better split.
- The thread comes on top of `threads`. The server needs a core to spare for every whole world, or
  they all compete.
- When it is overloaded, everything in it slows down together, its time of day too.

Commands of its players run in its tick, as in vanilla. A command of a player who is somewhere else,
of the console or of a plugin runs outside the tick, as in every region, and so do scheduled tasks
and other world calls of plugins. Other threads also read its blocks. A slow command holds up the
world, and a plugin that waits in a command for a packet of a player in that world or for the server
tick may never get it.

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

Block and chunk data can be read from every thread, like before. Commands, except those of players
in a whole world, run outside the regions and see a world that keeps ticking. The functions that the server tick runs,
`#minecraft:tick` and those of `/schedule`, are an exception: no region ticks meanwhile. A datapack
with a tick function therefore ties the regions together again, and a slow one holds up the others.

Never wait for a region in a plugin call. The region may be waiting for that plugin.

## Tools

| Command | Shows |
| --- | --- |
| `/tps [regions]` | the state of the server and its busiest regions. Click one to teleport there. A whole world goes by its name |
| `/regionprofile` | what the region around you spends its time on, and its most common entities |
| `/regionprofile all` | every region |
| `/tpsbar`, `/rambar`, `/regionbar` | `[players] [boss_bar\|action_bar]`: a bar that updates every second |

A watchdog logs region ticks that take longer than five seconds, with the place and what the
region was doing.
