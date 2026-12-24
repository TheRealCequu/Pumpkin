# Java plugins

Phynix runs plugins that were made for Bukkit, Spigot, Paper and Folia. This is new. Try your plugins on a copy of your
world first, and keep backups.

## What you need

- **Java 25 or newer.** The server looks for it by itself.
- **Memory:** 2 GB for the whole server at least, better 4 GB.
- **An internet connection for the first start.** The server downloads Paper once (about 50 MB), and Paper downloads
  Minecraft's own server. This takes a few minutes. Later starts need neither.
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
`[plugins.java] enabled = false`.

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

**No internet?** Start a server once on another machine with the same version, copy its folder `cache/java/paper`, and set
`download = false`.

**Docker:** the image has Java 25. `cache` and `plugins` are in the folder of the server, which has to be writable. If you use
`docker stop` without our `docker-compose.yml`, add `-t 90`. After 10 seconds Docker kills a server that is still saving.

## Limits

- Not every event and not every part of the API works. When the server starts, the log names the events that a plugin
  wants and does not get. If a plugin protects something with one of them, that protection does not work.
- Map and backup plugins find the folders of your worlds. Those that read the region files themselves need the format
  `anvil`. A new world has the format `pump`, which such plugins can't read.
- Plugins that change the network code themselves or that need classes of a certain Minecraft version may not start.
- Java plugins and plugins for Pumpkin's own API (`.wasm`, `.so`, `.dll`) don't run together yet.
- For plugins, a command block and a function of a data pack are an operator, as on other servers. So only let people you
  trust place command blocks or add data packs.
- `/reload` is not supported. Restart the server.
- `/restart` stops the server. Your panel or your start script has to start it again.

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
