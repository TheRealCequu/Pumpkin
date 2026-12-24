"""An item goes between a player and a chest, kill -9 at a random time: how often is it in both or in neither?
both.py BINARY PORT THREADS ROUNDS [leave]: with `leave` the players leave after their last move."""
import sys, time, tempfile, subprocess, os, re, random, collections
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads, rounds = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]); leave = 'leave' in sys.argv; rng = random.Random(1)
P = Path(__file__).resolve().parent; d = Path(tempfile.mkdtemp(prefix='both-')); N, Y = 8, 101; names = [f'B{i}' for i in range(N)]
c = bench.base_config(port, 5, 4); c['default_gamemode'] = 'Survival'; c['force_gamemode'] = False; c['world'] = {'chunk': {'type': 'anvil'}, 'autosave_ticks': 100}
c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}; (d / 'phynix.toml').write_text(bench.to_toml(c)); boots = 0
at = lambda i: (200 + 300 * (i // 2) + 5 * (i % 2), 200)
def ask(command): since = len(s.lines); s.send(command); s.drain(); return [str(l[-1]) for l in s.lines[since:] if 'bench-marker' not in str(l[-1])]
def boot():
    global s, b, boots
    boots += 1; s = bench.Server(binary, d, dict(os.environ), d / f'server{boots}.log'); assert s.wait_line('Server is now running', 120)
    b = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); b.read(b.process.stdout)
    for i in range(N): x, z = at(i); s.send(f'forceload add {x} {z}')
    for i in range(N):
        x, z = at(i)
        for _ in range(60):
            if 'not loaded' not in str(ask(f'data get block {x} {Y} {z + 2}')): break
            time.sleep(.5)
    for n in names: since = len(b.lines); b.send(f'{n} join'); assert b.wait_line(f'{n} joined', 40, since), n
    time.sleep(1.5)
def has(what): return bool(re.search(r'Found \d+ matching|diamond_sword', str(ask(what))))
boot(); result = collections.Counter(); detail = []
for i, n in enumerate(names):
    x, z = at(i); s.send(f'fill {x - 2} {Y - 1} {z - 2} {x + 2} {Y - 1} {z + 3} minecraft:stone'); s.send(f'setblock {x} {Y} {z + 2} minecraft:chest'); s.send(f'spawnpoint {n} {x} {Y} {z}'); s.send(f'tp {n} {x} {Y} {z}')
s.drain(); time.sleep(1)
for r in range(rounds):
    for i, n in enumerate(names): x, z = at(i); s.send(f'clear {n}'); s.send(f'data merge block {x} {Y} {z + 2} {{Items:[]}}'); s.send(f'item replace entity {n} hotbar.0 with minecraft:diamond_sword')
    s.drain(); time.sleep(.2); since = len(s.lines); s.send('save-all flush'); s.wait_line('Saved the game', 20, since)
    for i, n in enumerate(names): x, z = at(i); b.send(f'{n} open {x} {Y} {z + 2}')
    time.sleep(.4); inside = dict.fromkeys(names, False); until = time.monotonic() + rng.uniform(.5, 11); clock = {n: time.monotonic() + rng.random() * 2 for n in names}
    while time.monotonic() < until:
        for n in names:
            if clock[n] <= time.monotonic():
                b.send(f'{n} ' + ('click 0 0 1' if inside[n] else ' ; '.join(f'click {k} 0 1' for k in range(54, 63)))); inside[n] = not inside[n]; clock[n] += rng.uniform(.3, 3)
        time.sleep(.02)
    if leave:
        for n in names: b.send(f'{n} drop')
        time.sleep(rng.uniform(.1, 4))
    s.process.kill(); s.process.wait(); b.process.kill(); boot()
    for i, n in enumerate(names):
        x, z = at(i); player = has(f'clear {n} minecraft:diamond_sword 0'); chest = has(f'data get block {x} {Y} {z + 2} Items')
        kind = 'both' if player and chest else 'neither' if not player and not chest else 'once'; result[kind] += 1
        if kind != 'once': detail.append((r, n, kind))
    print(time.strftime('%H:%M:%S'), r, dict(result), flush=True)
print('stop', s.stop()['exit_code']); b.process.kill(); print('DONE', 'leave' if leave else 'stay', dict(result), detail[:20], d)
