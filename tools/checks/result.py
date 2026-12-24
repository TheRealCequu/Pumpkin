"""Results of crafting grid, anvil and stonecutter with a client that clicks as it likes. result.py BINARY PORT THREADS"""
import sys, time, tempfile, subprocess, os, re
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]); P = Path(__file__).resolve().parent; d = Path(tempfile.mkdtemp(prefix='death-', dir=P))
c = bench.base_config(port, 5, 4); c['default_gamemode'] = 'Survival'; c['force_gamemode'] = False; c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}
(d / 'phynix.toml').write_text(bench.to_toml(c)); s = bench.Server(binary, d, dict(os.environ), d / 'server1.log'); assert s.wait_line('Server is now running', 120)
b = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); b.read(b.process.stdout)
def ask(command): since = len(s.lines); s.send(command); s.drain(); return [str(l[-1]) for l in s.lines[since:] if 'bench-marker' not in str(l[-1])]
X, Y, Z = 200, 101, 200; bad = done = 0
s.send('forceload add 184 184 216 216')
for _ in range(60):
    if 'filled' in str(ask(f'fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} minecraft:stone')): break
    time.sleep(1)
b.send('V join'); assert b.wait_line('V joined', 30); s.send(f'tp V {X} {Y} {Z}'); time.sleep(2)
def have():
    out = {}
    for who in ('data get entity V Inventory', 'execute as @e[type=minecraft:item] run data get entity @s Item'):
        for line in ask(who):
            for part in re.findall(r'\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}', line):
                i = re.search(r'id: "minecraft:(\w+)"', part); n = re.search(r'count: (\d+)', part)
                if i: out[i[1]] = out.get(i[1], 0) + int(n[1] if n else 1)
    return out
def check(name, got, want):
    global bad, done; done += 1; ok = got == want; bad += not ok; print('ok   ' if ok else 'WRONG', name, got, '' if ok else f'want {want}', flush=True)
def ready(*give):
    b.send('V close'); time.sleep(.2); s.send('kill @e[type=minecraft:item]'); s.send('clear V')
    for g in give: s.send(g)
    s.drain(); time.sleep(.2)
def do(line): b.send('V ' + line); time.sleep(.5)
grid = 'click 36 0 0 ; click 1 0 0'; gold = 'item replace entity V hotbar.0 with minecraft:gold_block'
ready(gold); do(grid + ' ; click 0 0 0 ; click 37 0 0 ; close'); check('craft as usual', have(), {'gold_ingot': 9})
takes = {'left': 'click 0 0 0 ; click 38 0 0', 'right': 'click 0 1 0 ; click 38 0 0', 'shift': 'click 0 0 1', 'number key': 'click 0 5 2', 'Q': 'click 0 0 4', 'ctrl Q': 'click 0 1 4', 'double': 'click 0 0 6'}
for name, take in takes.items():
    ready(gold); do(grid + ' ; close ; ' + ' ; '.join([take] * 3) + ' ; close'); got = have()
    check(f'grid closed, then {name} on the result', got.get('gold_ingot', 0) + 9 * got.get('gold_block', 0), 9)
ready(gold); do(' ; '.join([grid + ' ; close ; click 0 0 1'] * 5)); got = have(); check('five times in one go', got.get('gold_ingot', 0) + 9 * got.get('gold_block', 0), 9)
ready(gold); do(' ; '.join(['click 36 0 0 ; click 1 0 0 ; close ; click 0 0 0 ; click 1 0 0 ; close'] * 3)); got = have(); check('result put back into the grid', got.get('gold_ingot', 0) + 9 * got.get('gold_block', 0), 9)
s.send(f'setblock {X} {Y} {Z+2} minecraft:anvil'); s.send(f'setblock {X+2} {Y} {Z} minecraft:stonecutter')
for name, take in {k: v for k, v in {'left': 'click 2 0 0 ; click 32 0 0', 'right': 'click 2 1 0 ; click 32 0 0', 'shift': 'click 2 0 1', 'Q': 'click 2 0 4', 'ctrl Q': 'click 2 1 4', 'number key': 'click 2 5 2'}.items()}.items():
    ready('item replace entity V hotbar.0 with minecraft:dirt 64', 'xp set V 5 levels', f'setblock {X} {Y} {Z+2} minecraft:air', f'setblock {X} {Y} {Z+2} minecraft:anvil')
    n = len(b.lines); do(f'open {X} {Y} {Z+2}'); assert b.wait_line('V opened', 5, n); do('click 30 0 0 ; click 0 0 0 ; rename Earth'); do(take); do('close')
    level = re.findall(r'has (\d+)', str(ask('xp query V levels'))); check(f'anvil, {name}', (have(), level), ({'dirt': 64}, ['4']))
def cut(recipe, take):
    ready('item replace entity V hotbar.0 with minecraft:stone 1'); n = len(b.lines); do(f'open {X+2} {Y} {Z}'); assert b.wait_line('V opened', 5, n)
    do(f'click 29 0 0 ; click 0 0 0 ; button {recipe}'); do(take); do('close'); return have()
for recipe in range(6):
    left = cut(recipe, 'click 1 0 0 ; click 31 0 0')
    for name, take in {'right': 'click 1 1 0 ; click 31 0 0', 'Q': 'click 1 0 4'}.items(): check(f'stonecutter {recipe}, {name}', cut(recipe, take), left)
print('stop', s.stop()); print(' log', bench.problems(s)); b.process.kill(); print('DONE', done, 'checks', bad, 'wrong')
