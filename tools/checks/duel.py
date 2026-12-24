"""Fighters in closed arenas whose every item is counted: fights, deaths, clicks, chests, leaving, restarts.
duel.py BINARY PORT THREADS SECONDS [SEED]"""
import sys, time, tempfile, subprocess, os, re, random
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads, total = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]); seed = int(sys.argv[5]) if len(sys.argv) > 5 else 1
P = Path(__file__).resolve().parent; d = Path(tempfile.mkdtemp(prefix='duel-')); rng = random.Random(seed)
c = bench.base_config(port, 5, 4); c['default_gamemode'] = 'Survival'; c['force_gamemode'] = False; c['world'] = {'chunk': {'type': 'anvil'}, 'autosave_ticks': 600}
c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}
(d / 'phynix.toml').write_text(bench.to_toml(c)); boots = 0; wrong = 0; counts = 0; stats = dict(deaths=0, joins=0, opened=0, kills=0, restarts=0)
ARENAS, SIDE, Y = 3, 6, 101; START = {'diamond': 40, 'emerald': 17, 'echo_shard': 64, 'diamond_sword': 1, 'netherite_chestplate': 1}
names = [f'F{a}{i}' for a in range(ARENAS) for i in range(SIDE)]; WANT = {k: v * len(names) for k, v in START.items()}
def place(name): a, i = int(name[1]), int(name[2]); return 200 + 300 * a + i % 3, Y, 199 + i // 3
def say(*t): print(time.strftime('%H:%M:%S'), *t, flush=True)
def ask(command): since = len(s.lines); s.send(command); s.drain(); return [str(l[-1]) for l in s.lines[since:] if 'bench-marker' not in str(l[-1])]
def boot():
    global s, b, boots, seen
    boots += 1; s = bench.Server(binary, d, dict(os.environ), d / f'server{boots}.log'); assert s.wait_line('Server is now running', 120)
    b = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); b.read(b.process.stdout); seen = 0
weak = []
def arm():
    for t in [t for t in weak if t[0] < time.monotonic()]: weak.remove(t); s.send(f'effect give {t[1]} minecraft:strength 600 100 true')
def join(name):
    since = len(b.lines); b.send(f'{name} join'); stats['joins'] += 1; assert b.wait_line(f'{name} joined', 40, since), name
def follow(rejoin=True):
    global seen
    lines = b.lines[seen:]; seen += len(lines)
    for text in (str(l[-1]) for l in lines):
        name = text.split(' ')[0]
        if 'died' in text: stats['deaths'] += 1; b.send(f'{name} respawn'); weak.append((time.monotonic() + .5, name))
        elif 'opened' in text: stats['opened'] += 1
        elif 'dropped' in text or 'ERROR' in text:
            if 'ERROR' in text: say(text)
            if rejoin: time.sleep(.3); join(name)
def held(name): 
    out = {}
    for item in START:
        for line in ask(f'clear {name} minecraft:{item} 0'):
            m = re.search(rf'Found (\d+) matching .* {name}\b', line)
            if m: out[item] = int(m[1])
    return out
def count(when, again=2):
    global wrong, counts
    for _ in range(3): follow(); time.sleep(.5)
    for n in names: b.send(f'{n} respawn'); b.send(f'{n} close')
    time.sleep(1); follow(); s.send('tick freeze'); time.sleep(.5); s.drain(); got = dict.fromkeys(START, 0); where = {}
    def add(place, items):
        where[place] = items
        for k, v in items.items(): got[k] += v
    for n in names: add(n, held(n))
    ground = {}
    for line in ask('execute as @e[type=minecraft:item] run data get entity @s Item'):
        i = re.search(r'id: "minecraft:(\w+)"', line); n = re.search(r'count: (\d+)', line)
        if i and i[1] in START: ground[i[1]] = ground.get(i[1], 0) + int(n[1] if n else 1)
    add('ground', ground)
    for a in range(ARENAS):
        items = {}
        for line in ask(f'data get block {201 + 300 * a} {Y} 202 Items'):
            for part in re.split(r'\}, \{', line):
                i = re.search(r'id: "minecraft:(\w+)"', part); n = re.search(r'count: (\d+)', part)
                if i and i[1] in START: items[i[1]] = items.get(i[1], 0) + int(n[1] if n else 1)
        add(f'chest{a}', items)
    if got != WANT and again: say('counted again, a player can pick something up in between', {k: got[k] - WANT[k] for k in WANT if got[k] != WANT[k]}); s.send('tick unfreeze'); return count(when, again - 1)
    counts += 1
    if got != WANT: wrong += 1; say('WRONG', when, 'got', got, 'want', WANT, where, stats)
    for a in range(ARENAS): s.send(f'tp @e[type=minecraft:item,x={201 + 300 * a},y={Y},z=200,distance=..40] {200 + 300 * a + rng.randrange(SIDE)} {Y} 200')
    stats['slain'] = sum(int(m[1]) for n in names for m in re.finditer(r'has (\d+) ', str(ask(f'scoreboard players get {n} slain')))); s.send('tick unfreeze'); s.drain(); return got
boot()
s.send('gamerule minecraft:spawn_mobs false'); s.send('scoreboard objectives add slain minecraft.custom:minecraft.player_kills'); s.send('gamerule minecraft:keep_inventory false')
for a in range(ARENAS):
    x = 201 + 300 * a; s.send(f'forceload add {x - 16} 184 {x + 16} 216')
    for c_ in (f'fill {x - 6} {Y - 1} 194 {x + 6} {Y + 5} 206 minecraft:barrier', f'fill {x - 5} {Y} 195 {x + 5} {Y + 4} 205 minecraft:air', f'setblock {x} {Y} 202 minecraft:chest'):
        for _ in range(60):
            if re.search('filled|Changed', str(ask(c_))): break
            time.sleep(1)
        else: raise SystemExit('no arena')
for n in names:
    join(n); x, y, z = place(n); s.send(f'op {n}'); s.send(f'spawnpoint {n} {x} {y} {z}'); s.send(f'tp {n} {x} {y} {z}'); s.send(f'clear {n}')
    for k, v in START.items(): s.send(f'give {n} minecraft:{k}' + ('[minecraft:unbreakable={}]' if v == 1 else '') + f' {v}')
s.drain(); time.sleep(2); count('at the start'); weak.extend((0, n) for n in names); began = time.monotonic(); round_ = 0
MODES = ((0, 0), (0, 0), (0, 1), (1, 0), (2, 1), (2, 40), (4, 0), (4, 1), (6, 0))
def click():
    mode, button = rng.choice(MODES); return f'click {rng.choice((-999, rng.randrange(46), rng.randrange(63), 36 + rng.randrange(9))) if mode == 0 else rng.randrange(63)} {button} {mode}'
while time.monotonic() - began < total:
    round_ += 1; until = time.monotonic() + 15
    while time.monotonic() < until:
        for n in names:
            x, y, z = place(n); roll = rng.random()
            if roll < .6: act = f'hold {rng.randrange(9)} ; strike ; swing ; strike'
            elif roll < .93: act = ' ; '.join([f'open {201 + 300 * int(n[1])} {Y} 202'] * (rng.random() < .5) + [click() for _ in range(20)] + ["close"] * (rng.random() < .3))
            elif roll < .95: act = 'respawn ; ' + click()
            elif roll < .953: act = click() + ' ; cmd kill ; ' + click() + ' ; respawn'; stats['kills'] += 1
            elif roll < .955: s.send(f'kill {n}'); act = ' ; '.join(click() for _ in range(8)); stats['kills'] += 1
            elif roll < .958: act = click() + ' ; drop'
            else: act = 'use 0'
            b.send(f'{n} {act}')
        follow(); arm(); time.sleep(.03)
    if round_ % 8 == 0:
        ended = s.stop(); stats['restarts'] += 1; b.process.kill()
        if ended['exit_code'] != 0: wrong += 1; say('WRONG stop', ended)
        for problem in bench.problems(s):
            if 'Closing connection' not in problem['first'] and 'invalid slot' not in problem['first']: say('log', problem)
        boot(); time.sleep(1)
        for n in names: join(n)
        time.sleep(2); count(f'round {round_}, after a restart in the middle')
    else: count(f'round {round_}')
ended = s.stop(); b.process.kill(); say('stop', ended, stats); print('DONE', counts, 'counts', wrong, 'wrong', d)
