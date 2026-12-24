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
w.put(1); check('in the running world', w.get(), full(1)); e = w.s.stop(); w.start(); check('after a stop', (e['exit_code'], w.get()), (0, full(1)))
w.put(2); print('   ', w.flush()); w.kill(); w.start(); check('save-all flush, then kill -9', w.get(), full(2))
w.put(3); w.ask('save-all'); time.sleep(4); w.kill(); w.start(); check('save-all, then kill -9 after 4 s', w.get(), full(3))
w.put(4); time.sleep(14); w.kill(); w.start(); check('autosave, then kill -9', w.get(), full(4))
print('   ', w.ask('save-off')); w.put(5); time.sleep(24); w.kill(); w.start(); check('save-off: no autosave writes', w.get(), full(4))
print('   ', w.ask('save-off')); w.put(6)
for x, z in SPOTS: w.s.send(f'forceload remove {x} {z}')
time.sleep(25)
for x, z in SPOTS: w.s.send(f'forceload add {x} {z}')
time.sleep(5); check('save-off, chunks unloaded and loaded again', w.get(), full(6))
w.put(7); e = w.s.stop(); w.start(); check('save-off, then a stop saves', (e['exit_code'], w.get()), (0, full(7)))
w.ask('save-off'); w.put(8); print('   ', w.ask('save-on')); time.sleep(14); w.kill(); w.start(); check('save-off, save-on, autosave, kill -9', w.get(), full(8))
w.ask('save-off'); w.put(9); print('   ', w.flush()); w.kill(); w.start(); check('save-off, save-all flush, kill -9', w.get(), full(9))
print('    log', w.errors()); w.s.stop()
# Damage: one chunk of the first file, then the whole header of the second one.
files = [f for f in Path(d, 'world').rglob('region/r.0.0.mca')] ; f = files[0]; raw = bytearray(f.read_bytes()); i = (SPOTS[1][0] >> 4) * 4
at = int.from_bytes(raw[i:i + 3], 'big') * 4096; raw[at + 40:at + 400] = os.urandom(360); f.write_bytes(raw); w.start()
got = w.get()[0]; check('one damaged chunk: starts, and the others are there', (w.up, got[0], got[2:]), (True, (9, 9, 1), [(9, 9, 1)] * 6)); print('    log', w.errors()[:4], got[1])
w.s.stop(); g = Path(str(f).replace('r.0.0', 'r.1.0')); g.write_bytes(g.read_bytes()[:3000]); w.start(); got = w.get()[0]
check('a file cut off in its header: starts, and the other file is there', (w.up, got[0], got[2:4]), (True, (9, 9, 1), [(9, 9, 1)] * 2)); print('    log', w.errors()[:4], sorted(p.name for p in f.parent.iterdir()))
w.put(10); e = w.s.stop(); w.start(); check('and both can be written again', (e['exit_code'], w.get()), (0, full(10))); w.s.stop()
# A full disk
small = Path(tempfile.mkdtemp(prefix='save-full-', dir=P)); subprocess.run(['mount', '-t', 'tmpfs', '-o', 'size=40m', 'tmpfs', str(small)], check=True)
try:
    w = World(small, 200); assert w.up; w.put(1); w.flush(); filler = small / 'filler'
    def fill():
        with open(filler, 'wb', buffering=0) as o:
            try:
                while True: o.write(b'x' * 65536)
            except OSError: pass
            try:
                while True: o.write(b'x' * 512)
            except OSError: pass
    fill(); print('    free', shutil.disk_usage(small).free); w.put(2); print('   ', w.flush()); time.sleep(14)
    check('full disk: the server goes on', (w.s.process.poll(), w.get()), (None, full(2))); print('    log', w.errors()[:5])
    w.kill(); filler.unlink(); w.start(); got = w.get() if w.up else None; check('full disk, kill -9: each part is whole, old or new', (w.up, all(a in (1, 2) and b in (1, 2) and c == 1 for a, b, c in got[0]) and got[1] in (1, 2)), (True, True)); print('   ', got)
    w.put(3); w.flush(); fill(); w.put(4); time.sleep(12); filler.unlink(); time.sleep(14); w.kill(); w.start(); check('full for a while, then free, autosave, kill -9', w.get(), full(4))
    fill(); w.put(5); e = w.s.stop(); print('    stop with a full disk', e, w.errors()[-4:]); filler.unlink(); w.start(); got = w.get() if w.up else None
    check('stop with a full disk: each part is whole, old or new', (w.up, all(a in (4, 5) and b in (4, 5) and c == 1 for a, b, c in got[0]) and got[1] in (4, 5)), (True, True)); print('   ', got); print('stop', w.s.stop())
finally:
    if w.s.process.poll() is None: w.kill()
    subprocess.run(['umount', str(small)])
print('DONE', threads, 'threads', done, 'checks', bad, 'wrong', d)
