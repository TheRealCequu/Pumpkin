# Options for performance, PvP and fixes

The options are in the sections `[performance]`, `[pvp]` and `[vanilla_fixes]` and in `[world]` of
`phynix.toml`. "Where" is the code, below `crates/pumpkin-core/src` unless it starts with `crates`.

The region bar, the region profiler and everything else about regions are in
[regions.md](regions.md).

## Entity limits (`performance.entities.limits`)

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `enabled` | on | | `world/entities/entity_limits.rs` |
| `scope` | player | Without region threading `region` counts the whole world | same |
| `merge_distance` | 12 chunks | | same |
| `minecarts`, `boats`, `projectiles` | 300 each | | same |
| `hostile_mobs` | 150 | | same |
| `animals`, `villagers` | 200 each | | same |
| `end_crystals`, `primed_tnt`, `armor_stands` | 300 each | | same |
| `falling_blocks` | 500 | A block that can't fall yet tries again a second later | same, `entity/falling.rs` |
| `items` | 3000 | | same |
| `global` | 10000 | Per region whatever `scope` says, for the whole world without region threading | same |
| `portal_transfers_per_second` | 20 | per region | same, `entity/mod.rs` (`tick_portal`) |
| `warning_cooldown_ticks` | 100 | | same |
| `exempt_entity_types` | empty | | same |
| `exempt_items` | 21 valuable items | | same |

Limits only refuse new entities. Never refused are players, experience orbs, everything with a
custom name, projectiles of players, villagers with a profession, items with a thrower, items with
contents, enchantments, a name or similar components, drops of players, containers, equipment,
commands and plugins, products of blocks that used up something for them (crafters, campfires,
composters), and entities that replace another one or a block (conversions, buckets, hatching eggs,
dried ghasts, trial spawners, the dragon fight). Loaded chunks, raids, structures and mobs from chunk
generation aren't refused, but they count.

## Throttling by load

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `entities.tick_throttling` | 0.4 to 0.9, skip 3, curve 3 | | `world/load.rs` |
| `block_entities.tick_throttling` | 0.4 to 0.9, skip 2, curve 3 | | same |
| `redstone.update_throttling` | 0.4 to 0.9, budget 512 to 128 (ratio 0.75), never below `min_budget` 64, curve 3 | | same, `crates/pumpkin-world/src/tick` |

The load comes from `World::utilisation()`, which every region measures for itself.

A few entities skip every second tick right above the start threshold, more follow with the load,
and nobody misses more than the maximum. Scheduled block ticks over the budget keep their order and run in one of the next ticks.

Never throttled are players, projectiles, items, orbs, vehicles, everything that rides or is
ridden, TNT, falling blocks, bosses, mobs with a target or recently hurt, area effect clouds,
evoker fangs, eyes of ender, lightning and ominous item spawners. Of the block entities, hoppers,
pistons, bells, enchanting tables, end gateways and sculk are left out too, and so is everything
that waits for a certain world age: beacons, conduits, daylight detectors, potent sulfur and both
spawners.

## Entities far from players

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `entities.activation_range` | on | 0 turns a kind off, at most 128 | `world/activation.rs` |
| `.monsters`, `.animals`, `.villagers`, `.flying` | 32 blocks | animals include golems | |
| `.raiders` | 64 blocks | | |
| `.water`, `.misc` | 16 blocks | armor stands and mannequins are `misc` | |

An entity with no player within its range rests. The height doesn't count, so somebody who waits
far above or below a farm keeps it running. While it rests it doesn't think, move or push, but it
still counts its age, the time until it can breed again, what it remembers for a while, chicken eggs,
armadillo scutes and the stay of wandering traders, and it despawns as usual. Mob caps count it.

A resting entity ticks normally for 1 second about every 20 seconds, a villager for 5 seconds about
every 25 seconds. That is when it notices an enemy. Once a second it looks whether the ground is
gone, water, fire or a portal comes, a block pushes into its head or the sun burns it. Monsters that see farther than their range (endermen, blazes
and ghasts) don't rest within their follow range.

These don't rest, however far away they are: everything that is never throttled (see above) and
vexes and wardens, mobs in their first 10 seconds, hurt in the last 5 seconds, targets of other mobs, everything
that burns, freezes, falls, moves, is in lava or in water (except water animals), is leashed or has a
potion effect or a portal cooldown, babies, mobs in love, panicking or converting ones, swelling
creepers, villagers that trade or see a monster, raiders in a raid, pets that follow their owner,
allays that like a player, piglins that look at gold, slimes and magma cubes, sniffers and turtles at work, sheep that eat and copper golems at
a chest. Fish and flying mobs rest where they are, so they stop in the water or in the air.

Beyond the range everything is slower that depends on mobs walking around: sheep that look for grass,
bees, villagers that farm, copper golems that carry items, frogs that hunt, piglins that
barter, monsters that have to find the way into a trap on their own. Raise the
range of that kind if such a farm runs far from its players.

## Items and hoppers

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `items.lazy_ticking` | on: physics 10, pickup 5, merge 40, rest 20 ticks | | `entity/item.rs` |
| `block_entities.lazy_hoppers` | off | | `block/entities/hopper.rs` |

An item rests while it lies on the ground without changing its position.

## Redstone

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `redstone.activation_limit` | off: 10 per 3000 ms, observers 12 | The overrides are a table: `"minecraft:observer" = 12` | `world/redstone/activation_limit.rs` |
| `redstone.tick_blocks_only_with_entities` | on | for scheduled block and fluid ticks, block events and pistons. Other block entities always worked like that | `world/mod.rs`, `crates/pumpkin-world/src/level.rs` |
| `world.allow_tnt_duplication` | off | `true` is vanilla | `block/blocks/piston/piston.rs` |

## PvP and projectiles

| Option | Default | Notes | Where |
| --- | --- | --- | --- |
| `pvp.disable_ender_pearl_spread` | on | | `item/items/ender_pearl.rs` |
| `pvp.keep_ender_pearl_momentum` | on | | `entity/player.rs` (`send_teleport`) |
| `pvp.precise_pearl_catches` | on | | `entity/projectile/mod.rs` |
| `pvp.track_moving_projectiles_every_tick` | on | | `world/entities/entity_tracker.rs` |
| `pvp.flush_location_while_knockback` | on | | `entity/player.rs` (`attack`) |

Thrown items and arrows from bows get the shooter's movement, as in vanilla.

## Vanilla fixes (`vanilla_fixes`, all on by default)

| Fix | Notes | Where |
| --- | --- | --- |
| `use_hit_location_for_piercing_arrows` | | `entity/projectile/abstract_arrow.rs` |
| `mc261810` firework boost in the void | | `entity/projectile/firework_rocket.rs` |
| `mc223153` raw copper block sounds | for steps and falls, the client plays the others itself | `world/mod.rs` (`sound_type`) |
| `mc94054` narrow spiders spin | | `entity/ai/pathfinder/mod.rs` |
| `mc245394` raid horn volume slider | | `world/raid.rs` |
| `mc227337` shulker bullet impact on entities | | `entity/projectile/shulker_bullet.rs` |
| `mc221257` shulker bullet bubbles | | same |
| `mc206922` lightning destroys drops | | `entity/lightning.rs` |
| `mc155509` dying pufferfish sting | | `entity/passive/pufferfish.rs` |
| `mc132878` armor stand break particles | for explosions. Armor stands don't burn here yet | `entity/decoration/armor_stand.rs` |
| `mc121706` strafing skeletons look ahead | | `entity/ai/goal/bow_attack.rs` |
| `mc119754` firework boost in spectator mode | | `entity/projectile/firework_rocket.rs` |
| `mc100991` fishing rod kills | | `entity/projectile/fishing_bobber.rs` |
| `mc136249` depth strider and riptide | | `entity/living.rs` |
