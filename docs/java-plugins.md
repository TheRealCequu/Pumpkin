# Java plugins

Phynix runs plugins that were made for Bukkit, Spigot, Paper and Folia. This is new. Try your plugins on a copy of your
world first, and keep backups.

## What you need

- **A program that can run them.** The files for Linux, Windows and macOS under
  [releases](https://github.com/TheRealCequu/PhynixMC/releases) can, the one for Android can't. A build of your own needs
  [one more step](../crates/pumpkin-java/README.md#building).
- **Java 25 or newer.** The server looks for it by itself.
- **Memory:** 2 GB for the whole server at least, better 4 GB.
- **An internet connection for the first start.** The server downloads Paper once (about 50 MB), and Paper downloads
  Minecraft's own server. This takes a few minutes. Later starts don't need it, until you update Phynix to a version that
  uses another Paper.
- **Your consent to [Minecraft's EULA](https://aka.ms/MinecraftEULA).** The plugins use parts of Minecraft's own server.
  Read it, and if you agree, write `eula=true` into a file `eula.txt` next to `phynix.toml`. Phynix never does that for you.

Without a Java plugin the server needs none of this.

## Installing plugins

Put the `.jar` files into the folder `plugins` and restart the server. Their settings are in `plugins` too, as you know it
from other servers. The settings of Bukkit, Spigot and Paper (`bukkit.yml`, `spigot.yml`, `config/`) are next to
`phynix.toml`. Most of what they set belongs to the server though, and for that only `phynix.toml` counts.

If something of the list above is missing, the server **does not start** and says why. One of your plugins may be what
protects your world. A single plugin that fails to load is different: the log has the error, and the server starts without
it. So look at the log after you have added a plugin. If you want to start without your Java plugins, set
`enabled = false` under `[plugins.java]` in `phynix.toml`.

## Settings

In `phynix.toml`:

```toml
[plugins.java]
enabled = true
# java_home = "/usr/lib/jvm/java-25"  # without it the server looks for a Java
# max_memory_mb = 2048                # without it half of the memory, at most 4096
arguments = []                        # more arguments for Java
download = true                       # whether the server may download Paper
```

The server looks for Java in `PHYNIX_JAVA_HOME`, in `JAVA_HOME`, on the command line and in the usual folders, in this
order. If it finds none that fits, it lists where it looked.

**No internet?** Take another machine with internet and Java 25. Start the same version of Phynix there once, with at
least one Java plugin in `plugins` and with `eula=true` in your `eula.txt`. Without a plugin nothing is downloaded. Then
copy its folder `cache/java/paper` and set `download = false`. An update of Phynix can need a new copy.

**Docker:** the image that you build with our `Dockerfile` has Java 25. `cache` and `plugins` are in the folder of the
server, which has to be writable. If you use `docker stop` without our `docker-compose.yml`, add `-t 90`. After 10 seconds
Docker kills a server that is still saving.

## Limits

- Not every event and not every part of the API works. When the server starts, the log names the events that a plugin
  wants and does not get. If a plugin protects something with one of them, that protection does not work.
- Map and backup plugins find the folders of your worlds. Those that read the region files themselves need another
  [world format](#world-format).
- Plugins can't make flat or empty worlds, worlds without structures or worlds with a generator of their own yet. The log
  says so, and the plugin gets no world. So most plugins for skyblock, plots and empty lobbies don't work. A map in the
  void that you already have stays empty if you name it in `world.void_worlds`, see
  [Whole worlds](regions.md#whole-worlds).
- Recipes that a plugin adds or takes away have no effect yet, and the log doesn't say so. Recipes for the crafting
  table, the stonecutter, the smithing table and the brewing stand can come from a data pack instead. Furnaces and
  campfires only know the recipes of Minecraft.
- Teams and scoreboards of plugins are only shown to the players. The server doesn't know them: team mates can hurt each
  other even if the plugin has turned friendly fire off, `/team` and `/scoreboard` don't list them, and what a plugin
  stores in them is gone after a restart. Teams made with `/team` work, but plugins don't see them.
- Of the section `[plugins]` in `phynix.toml` only `enabled` and `[plugins.java]` count for Java plugins. Permissions,
  `loopback_only` and `[plugins.overrides]` do nothing for them: a Java plugin can do everything the server can. To turn
  one off, take its file out of the folder `plugins` and restart.
- A plugin can't unload a world without saving it yet. An arena that should be reset that way keeps its damage.
- Plugins that read or change the packets of the server don't work fully yet: they only see the packets that plugins
  send. These are packet libraries, protocol translators and some plugins against cheats, for scoreboards and holograms.
  The log says so once. Plugins that need classes of a certain Minecraft version may not start.
- Java plugins and plugins for Pumpkin's own API (`.wasm`, `.so`, `.dll`) don't run together yet. With both in `plugins`,
  the server does not start.
- For plugins, a command block and a function of a data pack are an operator, as on other servers. So only let people you
  trust place command blocks or add data packs.
- If two plugins have the same command, only one of them gets the short name. The other one answers to its full name, for
  example `/essentials:heal`.
- A plugin that reads the health, the food or the experience of a player in a scheduled task and sets a new value can
  overwrite what happened in the same tick, for example a hit.
- `/reload` only loads the data packs again, not the plugins. Restart the server to load a new or changed plugin.
- There is no command `/restart`. Restart the server with your panel, or use `/stop` and a start script that starts it
  again. A plugin that restarts the server only stops it.

## World format

`[world.chunk]` in `phynix.toml` says in which format all worlds are saved. A new server gets `pump`, the format of Phynix.
A world it has taken over keeps its `.mca` files, which map and backup plugins can read. If the file doesn't say which
format to use, the world keeps the one it has.

An extra world also gets the format in `phynix.toml` when it is loaded, and its old files are deleted. So keep a copy of a
map before you load it.

If a map or backup plugin can't read `pump`, stop the server, make a backup, and change `[world.chunk]` to this:

```toml
[world.chunk]
type = "anvil" # .mca files, like in vanilla

[world.chunk.compression]
algorithm = "ZLib" # the default is LZ4, which older tools can't read
```

Every world is converted when it is loaded the next time, which can take a while. Set both before that: chunks that are
`anvil` already keep their compression until they are saved again.

## Plugins and regions

The parts of a world tick at the same time, but a normal plugin expects that only one thing happens at once. So its code
runs on one thread, one call after the other, and a region that needs a plugin waits for its turn. If a plugin changes
something in another region, everything else stops until that is done.

This is safe, but a plugin that does a lot in every tick slows down all regions. A world in which a plugin works all the
time, like a lobby with minigames, often runs better as a whole:

```toml
[region_threading]
whole_worlds = ["spawn"]
```

A plugin that hangs can't keep the server from stopping. After some seconds it is left behind, and the worlds are saved.
