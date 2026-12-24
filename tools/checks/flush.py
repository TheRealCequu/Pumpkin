"""Saving: stop, crash after save-all, /save-off, a full disk, damaged region files. save.py BINARY PORT THREADS"""
import sys, time, tempfile, subprocess, os, re, shutil
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]); P = Path(__file__).resolve().parent; bad = done = 0; n = 0
SPOTS = [(8 + 512 * r + 16 * c, 8) for r in range(2) for c in range(4)]  # four chunks in each of two region files
def check(name, got, want):
    global bad, done; done += 1; ok = got == want; bad += not ok; print('ok   ' if ok else 'WRONG', name, '' if ok else f'got {got} want {want}', flush=True)
class World:
    def __init__(self, d, autosave=200):
        self.d = Path(d); c = bench.base_config(port, 5, 4); c['world'] = {'chunk': {'type': 'anvil'}, 'autosave_ticks': autosave}
        c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}; (self.d / 'phynix.toml').write_text(bench.to_toml(c)); self.start()
    def start(self):
        global n; n += 1; self.s = bench.Server(binary, self.d, dict(os.environ), P / f'save-{port}-{n}.log')
        self.up = bool(self.s.wait_line('Server is now running', 90))
        if self.up:
            for x, z in SPOTS: self.s.send(f'forceload add {x} {z}')
            for _ in range(60):
                if all('not loaded' not in str(self.ask(f'data get block {x} 100 {z}')) for x, z in SPOTS): break
                time.sleep(.5)
    def ask(self, c): since = len(self.s.lines); self.s.send(c); self.s.drain(); return [str(l[-1]) for l in self.s.lines[since:] if 'bench-marker' not in str(l[-1])]
    def put(self, value):
        for x, z in SPOTS:
            self.ask(f'setblock {x} 100 {z} minecraft:barrel'); self.ask(f'item replace block {x} 100 {z} container.0 with minecraft:stick {value}')
            self.ask(f'kill @e[tag=m{x}]'); self.ask(f'summon minecraft:armor_stand {x} 102 {z} {{Tags:["m{x}","v{value}"],NoGravity:1b,Invulnerable:1b}}')
        self.ask(f'scoreboard objectives add o dummy'); self.ask(f'scoreboard players set me o {value}')
    def get(self):
        out = []
        for x, z in SPOTS:
            m = re.search(r'count: (\d+)', str(self.ask(f'data get block {x} 100 {z} Items'))); t = re.findall(r'"v(\d+)"', str(self.ask(f'data get entity @e[tag=m{x},limit=1] Tags')))
            c = re.search(r'Count: (\d+)', str(self.ask(f'execute if entity @e[tag=m{x}]'))); out.append((int(m[1]) if m else None, int(t[0]) if t else None, int(c[1]) if c else 0))
        m = re.search(r'has (-?\d+)', str(self.ask('scoreboard players get me o'))); return out, int(m[1]) if m else None
    def flush(self):
        since = len(self.s.lines); self.s.send('save-all flush'); self.s.wait_line('Saved the game|[Ff]ailed to save|Saving failed|Unable to save|incomplete', 20, since); return [str(l[-1])[:150] for l in self.s.lines[since:]]
    def kill(self): self.s.process.kill(); self.s.process.wait()
    def errors(self): return [str(l[-1])[:170] for l in self.s.lines if re.search('ERROR|WARN|panick', str(l[-1])) and 'level.dat in world' not in str(l[-1])]
def full(v): return [(v, v, 1)] * len(SPOTS), v
d = tempfile.mkdtemp(prefix='save-'); w = World(d); assert w.up
import collections, random
out = collections.Counter(); w.put(1); w.flush(); value = 1; rounds = int(sys.argv[4]); wait = float(sys.argv[5]) if len(sys.argv) > 5 else 0
for r in range(rounds):
    value = value % 60 + 1; w.put(value); time.sleep(random.random() * 2); said = w.flush(); time.sleep(wait); w.kill(); w.start(); got = w.get()
    blocks = sum(g[0] != value for g in got[0]); entities = sum(g[1] != value for g in got[0]); board = got[1] != value
    out['fine' if not blocks and not entities and not board else f'old: {blocks} blocks {entities} entities board {board}'] += 1
print(threads, 'threads', dict(out), 'last said', said[-1:]); w.s.stop()
