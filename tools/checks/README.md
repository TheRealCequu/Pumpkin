# Checks with a running server

Each script starts a server, leads bots and counts what players own. `CHECKS` is the folder with
`bench/` and `tools/` of the branch `work/notes`. Build the bots once: `cargo build --release` in `bots/`.

- `death.py BINARY PORT THREADS ROUNDS`: every way to die, nothing twice and nothing lost
- `result.py BINARY PORT THREADS`: results of the crafting grid, the anvil and the stonecutter
- `white.py BINARY PORT THREADS`: the whitelist over a restart
- `duel.py BINARY PORT THREADS SECONDS`: fighters in closed arenas, every item counted each round
- `save.py BINARY PORT THREADS` and `flush.py BINARY PORT THREADS ROUNDS`: a killed server after a save
- `both.py BINARY PORT THREADS ROUNDS [leave]`: a killed server between a player and a chest
- `book.py BINARY PORT THREADS`: books and texts that show themselves over and over
- `long.py` and `mix.py BINARY PORT FOLDER SECONDS CYCLE`: long runs with stops

They use the world and settings of a new folder and need no account.
