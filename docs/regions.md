# Region threading

Every world is split into regions of nearby active chunks. Each region ticks on its own schedule,
on a pool of region threads, so an overloaded region loses TPS without slowing the others down.
The principle comes from Folia.

```toml
[region_threading]
enabled = true
threads = 0 # 0 picks three quarters of the CPU cores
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

Block and chunk data can be read from every thread, like before. Commands run outside the
regions and see a world that keeps ticking. The functions that the server tick runs,
`#minecraft:tick` and those of `/schedule`, are an exception: no region ticks meanwhile. A datapack
with a tick function therefore ties the regions together again, and a slow one holds up the others.

Never wait for a region in a plugin call. The region may be waiting for that plugin.

## Tools

| Command | Shows |
| --- | --- |
| `/tps [regions]` | the state of the server and its busiest regions. Click one to teleport there |
| `/regionprofile` | what the region around you spends its time on, and its most common entities |
| `/regionprofile all` | every region |
| `/tpsbar`, `/rambar`, `/regionbar` | `[players] [boss_bar\|action_bar]`: a bar that updates every second |

A watchdog logs region ticks that take longer than five seconds, with the place and what the
region was doing.
