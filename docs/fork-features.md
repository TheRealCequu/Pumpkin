# Features of the Canvas fork

What the fork adds or turns on over upstream Canvas, and where it is here. Paths are below
`crates/pumpkin-core/src` unless they start with `crates`. The options are in the sections
`[performance]`, `[pvp]` and `[vanilla_fixes]` and in `[world]`, with the fork's defaults.

The region bar, region profiler, health report and everything else about regions are in
[regions.md](regions.md).

## Entity limits (`performance.entities.limits`)

| Option | Fork default | Status | Where |
| --- | --- | --- | --- |
| `enabled` | on | ported | `world/entities/entity_limits.rs` |
| `scope` | player | ported. Without region threading `region` counts the whole world | same |
| `merge_distance` | 12 chunks | ported | same |
| `minecarts`, `boats`, `projectiles` | 300 each | ported | same |
| `hostile_mobs` | 150 | ported | same |
| `animals`, `villagers` | 200 each | ported | same |
| `end_crystals`, `primed_tnt`, `armor_stands` | 300 each | ported | same |
| `falling_blocks` | 500 | ported. A block that can't fall yet tries again a second later | same, `entity/falling.rs` |
| `items` | 3000 | ported | same |
| `global` | 10000 | ported. Per region whatever `scope` says, for the whole world without region threading | same |
| `portal_transfers_per_second` | 20 | ported, per region | same, `entity/mod.rs` (`tick_portal`) |
| `warning_cooldown_ticks` | 100 | ported | same |
| `exempt_entity_types` | empty | ported | same |
| `exempt_items` | 21 valuable items | ported | same |

Limits only refuse new entities. Never refused are players, experience orbs, everything with a
custom name, projectiles of players, villagers with a profession, items with a thrower, items with
contents, enchantments, a name or similar components, drops of players, containers, equipment,
commands and plugins, products of blocks that used up something for them (crafters, campfires,
composters), and entities that replace another one or a block (conversions, buckets, hatching eggs,
dried ghasts, trial spawners, the dragon fight). Loaded chunks, raids, structures and mobs from chunk
generation aren't refused, but they count.

## Throttling by load

| Option | Fork default | Status | Where |
| --- | --- | --- | --- |
| `entities.tick_throttling` | 0.4 to 0.9, skip 3, curve 3 | ported with another formula | `world/load.rs` |
| `block_entities.tick_throttling` | 0.4 to 0.9, skip 2, curve 3 | ported with another formula | same |
| `redstone.update_throttling` | 0.4 to 0.9, budget 512 to 64, ratio 0.75, curve 3 | ported | same, `crates/pumpkin-world/src/tick` |

The load comes from `World::utilisation()`, which every region measures for itself.

The fork rounds `ratio^3 * max_skip` down, so nothing happens before a load of about 0.75, and
its block entities can miss up to seven ticks in a row. Here a few entities skip every second tick
right above the start threshold, more follow with the load, and nobody misses more than the
maximum. Scheduled block ticks over the budget keep their order and run in one of the next ticks.

Never throttled are players, projectiles, items, orbs, vehicles, everything that rides or is
ridden, TNT, falling blocks, bosses, mobs with a target or recently hurt, area effect clouds,
evoker fangs, eyes of ender, lightning and ominous item spawners. Of the block entities, hoppers,
pistons, bells, enchanting tables, end gateways and sculk are left out too, and so is everything
that waits for a certain world age: beacons, conduits, daylight detectors, potent sulfur and both
spawners.

## Items and hoppers

| Option | Fork default | Status | Where |
| --- | --- | --- | --- |
| `items.lazy_ticking` | on: physics 10, pickup 5, merge 40, rest 20 ticks | ported with another rest check | `entity/item.rs` |
| `items.disable_item_collisions` | on | not needed: items don't push each other, in vanilla neither | |
| `block_entities.lazy_hoppers` | off | ported | `block/entities/hopper.rs` |

In the fork gravity resets the rest counter on every move, so its items hardly ever count as
resting. Here an item rests while it lies on the ground without changing its position.

## Redstone

| Option | Fork default | Status | Where |
| --- | --- | --- | --- |
| `redstone.activation_limit` | off: 10 per 3000 ms, observers 12 | ported. The overrides are a table: `"minecraft:observer" = 12` | `world/redstone/activation_limit.rs` |
| `redstone.prevent_comparator_trapdoor_dupe` | on | not needed: a comparator that breaks while it is toggled isn't written back | `block/blocks/redstone/comparator.rs` |
| `redstone.tick_blocks_only_with_entities` | on | ported for scheduled block and fluid ticks, block events and pistons. Other block entities always worked like that | `world/mod.rs`, `crates/pumpkin-world/src/level.rs` |
| `world.allow_tnt_duplication` | off | ported. `true` is vanilla, while the fork still drops no items for the blocks TNT breaks | `block/blocks/piston/piston.rs` |

## PvP and projectiles

| Option | Fork default | Status | Where |
| --- | --- | --- | --- |
| `pvp.disable_ender_pearl_spread` | on | ported | `item/items/ender_pearl.rs` |
| `pvp.keep_ender_pearl_momentum` | on | ported | `entity/player.rs` (`send_teleport`) |
| `pvp.precise_pearl_catches` | on | ported | `entity/projectile/mod.rs` |
| `pvp.track_moving_projectiles_every_tick` | on | ported | `world/entities/entity_tracker.rs` |
| `prevent_sprint_reset_on_damage` | on | not needed: damage sends the health only, never an attribute | |
| `pvp.flush_location_while_knockback` | on (an upstream option) | ported. Players are tracked as they move here, so only the flush was missing | `entity/player.rs` (`attack`) |

Thrown items and arrows from bows didn't get the shooter's movement here. They do
now, as in vanilla.

## Vanilla fixes (`vanilla_fixes`, all on in the fork)

| Option | Status | Where |
| --- | --- | --- |
| `use_hit_location_for_piercing_arrows` | ported | `entity/projectile/abstract_arrow.rs` |
| `mc297196` tracker runs after the entity tick | not needed: it always does | |
| `mc261810` firework boost in the void | ported | `entity/projectile/firework_rocket.rs` |
| `mc223153` raw copper block sounds | ported for steps and falls, the client plays the others itself | `world/mod.rs` (`sound_type`) |
| `mc200418` cured baby villager keeps riding | not needed: a converted mob never keeps its vehicle here | |
| `mc94054` narrow spiders spin | ported | `entity/ai/pathfinder/mod.rs` |
| `mc245394` raid horn volume slider | ported | `world/raid.rs` |
| `mc227337` shulker bullet impact on entities | ported | `entity/projectile/shulker_bullet.rs` |
| `mc221257` shulker bullet bubbles | ported | same |
| `mc206922` lightning destroys drops | ported | `entity/lightning.rs` |
| `mc155509` dying pufferfish sting | ported | `entity/passive/pufferfish.rs` |
| `mc132878` armor stand break particles | ported for explosions. Armor stands don't burn here yet | `entity/decoration/armor_stand.rs` |
| `mc121706` strafing skeletons look ahead | ported | `entity/ai/goal/bow_attack.rs` |
| `mc119754` firework boost in spectator mode | ported | `entity/projectile/firework_rocket.rs` |
| `mc100991` fishing rod kills | ported | `entity/projectile/fishing_bobber.rs` |
| `mc30391` landing particles of chickens, blazes and withers | not needed: mobs have no landing particles here | |
| `mc183990` group AI after the target died | not needed: a dead target doesn't count as a target | |
| `mc136249` depth strider and riptide | ported | `entity/living.rs` |
