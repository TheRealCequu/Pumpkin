# The /phynix command

`/phynix` shows everything about your server and changes it. In the game it opens a menu, in the console it prints text. Everything a button does can be typed as well.

`/version`, `/ver`, `/about` and `/pumpkin` are other names for it.

## Who can use it

Only the console and operators. Normal players don't see it, and to them it answers like a command that doesn't exist.

- Every operator can look. Only operators with level 4 can change something, that is what `/op` gives.
- No permission opens it to a player, also none from a plugin. A permission can only take something away: deny `pumpkin:command.phynix` to an operator, or just a part of it, like `pumpkin:command.phynix.config`. In a permission plugin for Java they are called `phynix.command.phynix` and `phynix.command.phynix.config`.
- Command blocks, functions and plugins can't use it, and `/execute as` lets nobody else in. The exception is a plugin that translates the packets of older Minecraft versions: it could also type a command for an operator, so only install one you trust.
- If a book, a sign or a message in the chat wants you to run `/phynix`, the game asks you first. Say no if you don't know why it asks.

If your server is in offline mode (`online_mode = false`) without a proxy that checks the accounts, anybody can join with the name of an operator and is one. No command can protect you from that.

## Settings

All settings are in the file `phynix.toml`. You can edit the file, or use the command and never open it.

| Command | What it does |
| :-- | :-- |
| `/phynix config` | The sections. In the menu you click through them |
| `/phynix config search afk` | Finds settings by name and description |
| `/phynix config get tps` | Shows a setting: value, default, what it is for |
| `/phynix config list chat` | Shows a section |
| `/phynix config list general` | Shows the settings that belong to no section |
| `/phynix config set tps 20` | Changes a setting |
| `/phynix config reset tps` | Back to the default |
| `/phynix config add <setting> <value>` | Adds something to a list |
| `/phynix config remove <setting> <value>` | Takes something out of a list |
| `/phynix config reload` | Takes over what you changed in the file |

Press Tab to see the names and values you can use.

The answer always says when a change counts: now, or after a restart, or only when the main world is made new. A value that makes no sense is refused, with what is allowed, and nothing changes. Your comments in the file stay. Every change is in the log, with who made it and the old and new value.

Some settings give power over the machine and not only over the game, like the addresses the server listens on, or whether plugins need a signature. They can only be changed in the console. If you want to change them in the game too, type `phynix config set commands.machine_settings_in_game true` in the console.

Passwords and other secrets are never shown, neither in the menu nor in the log. The console can change them.

A setting that your hosting panel passes as a start option wins over the file. The menu says so.

## Everything else

| Command | What it does |
| :-- | :-- |
| `/phynix` | Version, ticks, memory |
| `/phynix players` | Who is online, with ping, world and region |
| `/phynix players show <name>` | One player, with buttons to teleport, kick, ban, make operator and whitelist |
| `/phynix worlds` | The worlds and how fast they run |
| `/phynix worlds load <name>` | Loads a world whose folder is next to the main world's or in it, now and at every start |
| `/phynix worlds create <name>` | Makes a new world and loads it at every start. For another dimension add it to the name: `foo the_nether` or `foo the_end` |
| `/phynix worlds unload <name>` | Saves a world and takes it off the server until the next start. `forget` keeps it off after that too. Its files stay. Nobody may be in it, and the Overworld of the main world can't be unloaded |
| `/phynix worlds save <name>` | Saves a world |
| `/phynix worlds teleport <name>` | Takes you to its spawn |
| `/phynix worlds whole <name>` | Runs it [in one piece](regions.md#whole-worlds) after a restart. `split` is the way back |
| `/phynix worlds spawn <name>` | New players start there, and dead ones without a bed |
| `/phynix regions` | The regions, the busiest first. [What a region is](regions.md) |
| `/phynix regions teleport <number>` | Takes you to one. If several worlds have a region with this number, add the name of the world, like `7 arena` |
| `/phynix plugins` | The plugins. `load`, `unload` and `hotreload on` or `off` work as in `/plugin` |
| `/phynix performance` | What the server is busy with, which entities there are, and which limits are on |
| `/phynix performance clear items` | Removes dropped items. `experience`, `arrows` and `tnt` work as well |
| `/phynix benchmark` | How far a benchmark is, or the last result. [What it measures](benchmark.md) |
| `/phynix benchmark start` | Says what a benchmark does to your players, then asks. Confirm within two minutes |
| `/phynix benchmark stop` | Stops it |
| `/phynix server` | Version and how long it has been running |
| `/phynix server save` | Saves everything |
| `/phynix server reload` | Loads the datapacks again |
| `/phynix server stop` | Stops the server |

Before something that can't be undone, a question comes first. In the console, type the command again with `confirm` at the end.

The older commands like `/tps`, `/plugin` and `/stop` still work. Loading and unloading plugins takes an operator of level 4 there too, because a plugin can do everything.
