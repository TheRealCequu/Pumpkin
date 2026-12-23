<div align="center">

<img src="assets/phynix/logo.png" alt="Phynix" width="280">

# Phynix

A Minecraft server in Rust that ticks distant parts of a world independently.

</div>

Phynix is a fork of [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin). It adds the region threading
known from [Folia](https://github.com/PaperMC/Folia) and the optimisations of a fork of
[Canvas](https://github.com/CraftCanvasMC/Canvas):

- **Regions:** nearby chunks form a region that ticks on its own schedule. One overloaded farm
  slows down its surroundings, not the whole server.
- **Load control:** entity limits per player, and entities and redstone tick less often when their
  region can't keep up.
- **Insight:** `/tps`, `/regionprofile`, `/tpsbar`, `/rambar` and `/regionbar` show what costs time.

It supports Minecraft: Java Edition 26.4.1. Bedrock Edition is work in progress.

## Quick start

You need [Rust](https://rustup.rs). The first build downloads the vanilla data from Mojang.

```sh
cargo build --release -p pumpkin
./target/release/phynix
```

The server writes `phynix.toml` and the world into the current directory. If there is only a
`pumpkin.toml`, it is renamed. The most important section for region threading:

```toml
[region_threading]
enabled = true
threads = 0 # 0 picks three quarters of the CPU cores
```

Turn it off if your players are always in one place: a region uses one thread for most of its
work, while the shared tick spreads its work over all cores.

## Hosting panels

Phynix runs on Pterodactyl, Pelican and panels like them. It listens on the port of the panel, whatever
`phynix.toml` says. There are two ways:

- **With a Paper egg:** download `phynix-server.jar` from the
  [releases](https://github.com/TheRealCequu/PhynixMC/releases), upload it as `server.jar` and press
  start. The jar unpacks the server into `.phynix` and starts it, which takes 220 MB of disk space.
  To update, replace the file. Don't press "Reinstall", that downloads Paper again.
  - It needs Linux on x86_64 and a Docker image with glibc 2.35 or newer. Choose Java 17 or newer:
    Pterodactyl's images for Java 8, 11 and 16 are too old.
  - The Java in it only waits for the server and takes about 50 MB. `-Xmx` does not limit the server.
    Remove `-XX:+AlwaysPreTouch` from the start command, with it Java keeps all of `-Xms` for itself.
  - Panels without Docker: Bedrock Edition uses UDP port 19132 for every server. Turn it off in
    `phynix.toml` (`[networking.bedrock]`) for all but one of them.
- **With the egg of Phynix:** an administrator imports [egg-phynix.json](egg-phynix.json) and creates the
  server with it. This needs no Java, also runs on ARM and updates with "Reinstall".

`tools/starter/build.sh target/release/phynix server.jar` packs a build of your own. It needs a JDK and
binutils.

## Taking over an existing server

If another server ran in the folder, the first start takes over its operators, whitelist, bans, the
settings in `server.properties`, the forwarding of a proxy with its secret, and the world with the
Nether, the End and the data of the players. The old files are only read. The world is copied to
`phynix/`, so there has to be room for a second one. `phynix/taken-over.txt` says what was taken over
and what was not.

The server does not start if it can't read something that decides who may join, or if a chunk was
saved by a version before 1.21.11. It says why, and changes nothing.

It happens only once. To do it again, delete `phynix/taken-over.txt` and start with `--take-over`. What
was there until then moves to `phynix/before-...`.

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
- [Features of the Canvas fork](docs/fork-features.md): every option, and what is not ported
- [Benchmarks](docs/benchmarks.md)
- [Documentation of Pumpkin](https://docs.pumpkinmc.org/) for everything else

## Limits

- Java plugins (Bukkit, Paper, Folia) don't run yet, see below. Phynix has Pumpkin's plugin API for
  WebAssembly and native plugins.
- Like Pumpkin, it is work in progress. Parts of the vanilla gameplay are missing or differ, so keep
  backups of your worlds.

## In progress

None of this is in the repository yet:

- **Java plugins:** a bridge based on [PatchBukkit](https://github.com/Pumpkin-MC/PatchBukkit) for
  plugins made for Bukkit, Spigot, Paper and Folia. Vault, LuckPerms and EssentialsX start on it, and
  their commands work in a first test. Several regions at once are not tested.
- **Whole worlds:** single worlds, for example the spawn, that are not split into regions and tick
  on a thread of their own.

## Credits and license

Phynix is a fork of [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) by its contributors and is
licensed like it under the [GPL-3.0](LICENSE). The principle of the regions comes from Folia, many of
the optimisations and options from Canvas and its fork.

The plugin API (`pumpkin-plugin-api`, `pumpkin-plugin-wit`) is licensed under
[MIT](crates/pumpkin-plugin-api/LICENSE-MIT) or
[Apache-2.0](crates/pumpkin-plugin-api/LICENSE-APACHE). [assets/NOTICE.md](assets/NOTICE.md) lists the
licenses of third-party data.

The crates, the `pumpkin:` namespace, the plugin API and the `.pump` world format keep their names,
so that updates from Pumpkin can still be merged.
