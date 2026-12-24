<div align="center">

<img src="assets/phynix/logo.png" alt="Phynix" width="280">

# Phynix

A Minecraft server in Rust that ticks distant parts of a world independently.

</div>

Phynix is based on [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin). What it adds:

- **Regions:** nearby chunks form a region that ticks on its own schedule. One overloaded farm
  slows down its surroundings, not the whole server.
- **Whole worlds:** worlds that you name in `whole_worlds`, for example the spawn, are not split. Each
  ticks as one region on a thread of its own.
- **Control:** operators change settings and manage players, worlds and regions with `/phynix`.
- **Load control:** entity limits per player, and entities and redstone tick less often when their
  region can't keep up.
- **Insight:** `/tps`, `/regionprofile`, `/tpsbar`, `/rambar` and `/regionbar` show what costs time.

It supports Minecraft: Java Edition 26.4.1. Players with 26.3 and 26.4 can join the same server and
see something similar in place of the blocks, items and mobs that their version doesn't have. To turn
that off, set `older_versions = false` under `[networking.java]` in `phynix.toml`.

Bedrock Edition is work in progress and turned off. To try it, set `enabled = true` under
`[networking.bedrock]`, but not on a public server.

## Quick start

The [releases](https://github.com/TheRealCequu/PhynixMC/releases) have programs for Linux (x64, ARM64),
Windows (x64, ARM64), macOS (ARM64) and Android (ARM64, without Java plugins). Those with `v3` in the name
need a newer processor. Put the one for your system into a folder of its own and start it there, for
example on Linux:

```sh
chmod +x phynix-X64-Linux
./phynix-X64-Linux
```

The server writes `phynix.toml`, the world and `data/` into the current directory. `data/` has the
operators, the whitelist and the bans. If there is only a `pumpkin.toml`, it is renamed. `--help` shows
the start options, for example `--port`.

**With Docker:** `docker-compose.yml` in this repository builds an image with the program of the latest
release. The server gets a folder `data` for all its files, which has to belong to the user of the image:

```sh
mkdir data && sudo chown 2613:2613 data
docker compose up -d
```

**A build of your own** needs [Rust](https://rustup.rs) and downloads the vanilla data from Mojang the
first time. The first line needs Java 25. If you leave it out, the program can't run Java plugins:

```sh
(cd crates/pumpkin-java/java && ./gradlew :patchbukkit:jar)
cargo build --release -p pumpkin
./target/release/phynix
```

The most important section of `phynix.toml` for region threading:

```toml
[region_threading]
enabled = true
threads = 0 # 0 picks three quarters of the CPU cores
whole_worlds = [] # worlds with one thread of their own instead of regions, like ["spawn"]
```

Turn it off if your players are always in one place: a region uses one thread for most of its
work, while the shared tick spreads its work over all cores.

## Hosting panels

Phynix runs on Pterodactyl, Pelican and panels like them. For Java Edition it listens on the port of the
panel, whatever `phynix.toml` says. There are two ways:

- **With any egg that starts a `server.jar`:** download `phynix-server.jar` from the
  [releases](https://github.com/TheRealCequu/PhynixMC/releases), upload it as `server.jar` and press
  start. The jar unpacks the server into `.phynix` and starts it, which takes 220 MB of disk space.
  To update, replace the file. Don't press "Reinstall", that downloads the server of the egg again.
  - It needs Linux on x86_64 and a Docker image with glibc 2.35 or newer. Choose Java 17 or newer:
    Pterodactyl's images for Java 8, 11 and 16 are too old.
  - The Java in it only waits for the server and takes about 50 MB. `-Xmx` does not limit the server.
    Choose Java 25 if you want to use [Java plugins](docs/java-plugins.md).
    Remove `-XX:+AlwaysPreTouch` from the start command, with it Java keeps all of `-Xms` for itself.
- **With the egg of Phynix:** an administrator imports [egg-phynix.json](egg-phynix.json) and creates the
  server with it. This also runs on ARM and updates with "Reinstall".

`tools/starter/build.sh target/release/phynix server.jar` packs a build of your own. It needs a JDK and
binutils.

## Taking over an existing server

If another server ran in the folder, the first start takes over its operators, whitelist, bans, the
settings in `server.properties`, the forwarding of a proxy with its secret, and the world with the
Nether, the End and the data of the players. The takeover only reads the old files. The world is copied
to `phynix/`, so there has to be room for a second one. `phynix/taken-over.txt` says what was taken over
and what was not. The world keeps its `.mca` files. [More about the format](docs/java-plugins.md#world-format).
From then on the lists in `data/` count, and a change to the old `whitelist.json` does
nothing.

What stays behind:

- **Players whose data was last saved by a version before 1.21.11.** They start anew, also if the world was
  upgraded with `--forceUpgrade`. Their old files are in `players/unreadable` of the new world.
- **All other worlds.** To bring one along, for example `Spawn`, copy its folder into the folder `phynix`
  before the first start. Make `phynix` if it isn't there. Newer servers have the world in
  `dimensions/minecraft` of the main world, in lower case: give the copy the name that your plugins use.
  Once the server runs, `/phynix worlds load Spawn` loads it, now and at every start. Without the copy, a
  plugin that opens `Spawn` can make a new world with that name.
  [More about worlds of your own](docs/regions.md#whole-worlds), also about those from an older Minecraft.

Java plugins go on with their files in `plugins/` and with the old settings, like `spigot.yml`. If you
may want to go back, copy `plugins/` before the first start. `phynix/old-settings` has a copy of the
settings.

The server does not start if it can't read something that decides who may join, or if a chunk was
saved by a version before 1.21.11. It says why, and changes nothing.

It happens only once. To do it again, delete `phynix/taken-over.txt` and start with `--take-over`. What
was there until then moves to `phynix/before-...`.

## Behind a proxy

For Velocity, set `player-info-forwarding-mode = "modern"` in `velocity.toml`, and write these lines
into `phynix.toml`. The sections are already there, so change the lines in them. The secret is the text
in the file `forwarding.secret` of the proxy.

```toml
[networking.proxy]
enabled = true

[networking.proxy.velocity]
enabled = true
secret = "the text in forwarding.secret"
```

The proxy then checks the accounts, so `encryption` and `online_mode` in `[networking.java]` can stay as
they are. If the proxy lets players in without a bought account, set `online_mode = false` in
`[networking.proxy]`.

For BungeeCord, use the section `[networking.proxy.bungeecord]`, and as `secret` the token of the
BungeeGuard plugin. Without that plugin nobody but the proxy may reach the port of this server.

## Benchmarks

TPS that the players see, with 20 to 40 bots on 4 cores. "Before" is the Pumpkin commit this work
started from.

| Scenario | Before | Regions off | Regions on |
| --- | --- | --- | --- |
| 40 players in one place | 20.0 | 20.0 | 20.0 |
| 20 players far from each other | 9.9 | 19.8 | 20.0 |
| the same, 406 villagers around one of them | 5.4 | 17.5 | 20.0 |
| the same, 1506 villagers, no throttling: the other players | not measured | 4.7 | 20.0 |
| the same, 1506 villagers, no throttling: the player next to them | not measured | 4.7 | 5.3 |
| 40 players far from each other | 2.7 | 8.2 | 13.1 |

[docs/benchmarks.md](docs/benchmarks.md) has the setup, more numbers and the commands to repeat them.

## Documentation

- [Region threading](docs/regions.md): how regions work, and the rules for code that runs in them
- [The /phynix command](docs/phynix-command.md): settings, players, worlds and more from the game or the console
- [Java plugins](docs/java-plugins.md): Bukkit, Spigot, Paper and Folia plugins
- [Options for performance, PvP and fixes](docs/options.md)
- [The built-in benchmark](docs/benchmark.md): how many players your server takes
- [Benchmarks](docs/benchmarks.md): our setup and results
- [Documentation of Pumpkin](https://docs.pumpkinmc.org/) for everything else

## Limits

- [Java plugins](docs/java-plugins.md) are new, and not every plugin works. They don't run together with
  plugins for Pumpkin's own API (WebAssembly and native) yet: with both in `plugins`, the server does not
  start.
- Like Pumpkin, it is work in progress. Parts of the vanilla gameplay are missing or differ, so keep
  backups of your worlds.

## In progress

- **Java plugins:** more events and more of the API. The bridge is based on
  [PatchBukkit](https://github.com/Pumpkin-MC/PatchBukkit).

## Credits and license

Phynix is a fork of [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) by its contributors and is
licensed like it under the [GPL-3.0](LICENSE). [NOTICE](NOTICE) names all projects it builds on, and
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) the Java libraries in it.

The plugin API (`pumpkin-plugin-api`, `pumpkin-plugin-wit`) is licensed under
[MIT](crates/pumpkin-plugin-api/LICENSE-MIT) or
[Apache-2.0](crates/pumpkin-plugin-api/LICENSE-APACHE). [assets/NOTICE.md](assets/NOTICE.md) lists the
licenses of third-party data.

The crates, the `pumpkin:` namespace, the plugin API and the `.pump` world format keep their names,
so that updates from Pumpkin can still be merged.
