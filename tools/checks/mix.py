"""Mixed hour: long.py's bots and checks, and six players who build, fight, die and use containers next to them.
mix.py BINARY PORT DIRECTORY SECONDS CYCLE"""
import re
src = open(__import__('os').path.dirname(__import__('os').path.abspath(__file__)) + '/long.py').read()
def r(a, b):
    global src
    assert src.count(a) == 1, (src.count(a), a); src = src.replace(a, b)
r("gamerule minecraft:keep_inventory true","gamerule minecraft:keep_inventory false")
r("rng = random.Random();", '''
PAIRS = 3; done = {'deaths': 0, 'opened': 0, 'joins': 0, 'errors': 0}
class Mix:
    """Pairs in survival that hit each other, build, dig and move stacks in and out of a chest."""
    def __init__(self, server):
        self.server, self.over = server, False
        self.bots = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.bots.read(self.bots.process.stdout); self.lines = 0
        self.names = [f'{side}{n}' for n in range(PAIRS) for side in ('Mia', 'Max')]
        for name in self.names: self.join(name)
        self.thread = threading.Thread(target=self.run, daemon=True); self.thread.start()
    def place(self, name): n = int(name[-1]); return 200 + n * 400, 120, 200
    def join(self, name):
        done['joins'] += 1; self.bots.send(f'{name} join')
    later = []
    def equip(self, name):
        x, y, z = self.place(name); side = 0 if name.startswith('Mia') else 2
        for c in (f'gamemode survival {name}', f'spawnpoint {name} {x} {y} {z}', f'execute in minecraft:overworld run tp {name} {x + side} {y} {z}', f'clear {name}',
                  f'give {name} minecraft:iron_sword', f'give {name} minecraft:cobblestone 64', f'give {name} minecraft:cooked_beef 16',
                  f'item replace entity {name} armor.chest with minecraft:iron_chestplate', f'item replace entity {name} weapon.offhand with minecraft:shield'): self.server.send(c)
    def run(self):
        rng = random.Random(); time.sleep(4)
        for name in self.names: self.equip(name)
        while not self.over:
            now = time.monotonic(); lines = self.bots.lines[self.lines:]; self.lines += len(lines)
            for line in lines:
                text = str(line[-1]); name = text.split(' ')[0]
                if 'died' in text: done['deaths'] += 1; self.bots.send(f'{name} respawn'); Mix.later.append((now + 1, name))
                elif 'opened' in text: done['opened'] += 1
                elif 'ERROR' in text and not self.over: done['errors'] += 1; say('mix', text); self.join(name); Mix.later.append((now + 3, name))
                elif 'dropped' in text: self.join(name); Mix.later.append((now + 3, name))
            for item in [i for i in Mix.later if i[0] <= now]: Mix.later.remove(item); self.equip(item[1])
            for name in self.names:
                x, y, z = self.place(name); roll = rng.random(); a, b = x + rng.randint(-2, 3), z + rng.randint(1, 3)
                if roll < .4: act = 'hold 0 ; attack ; swing'
                elif roll < .55: act = f'hold 1 ; open {a} {y - 1} {b}'
                elif roll < .65: act = f'dig {a} {y} {b}'
                elif roll < .9:
                    act = f'open {x} {y} {z - 2} ; ' + ' ; '.join(f'click {rng.randrange(63)} {rng.choice((0, 0, 1))} {rng.choice((0, 0, 1))}' for _ in range(6))
                elif roll < .96: act = 'close ; hold 2 ; use 0'
                elif roll < .985: act = 'respawn'
                else: act = 'drop'
                self.bots.send(f'{name} {act}')
            if rng.random() < .02:
                n = rng.randrange(PAIRS); x, y, z = 200 + n * 400, 120, 200
                self.server.send(f'fill {x - 6} {y} {z - 1} {x + 6} {y + 4} {z + 6} minecraft:air'); self.server.send(f'kill @e[type=minecraft:item,x={x},y={y},z={z},distance=..30]')
                self.server.send(f'data merge block {x} {y} {z - 2} {{Items:[]}}')
            time.sleep(.25)
    def end(self): self.over = True; self.thread.join(5); self.bots.process.kill()
rng = random.Random();''')
r("    server.drain()\nfirst = new", """    for n in range(PAIRS):
        x = 200 + n * 400; server.send(f'forceload add {x - 16} 184 {x + 16} 216')
        for _ in range(60):
            if server.query(f'fill {x - 14} 119 186 {x + 14} 119 214 minecraft:stone', r'(filled|not loaded|No blocks)', 10) != 'not loaded': break
            time.sleep(1)
        else: wrong('no platform')
        server.send(f'setblock {x} 120 198 minecraft:chest')
    server.drain()
first = new""")
r("    time.sleep(8); check(server, 'after the start,')", "    Mix.later.clear(); mix = Mix(server); time.sleep(8); check(server, 'after the start,')")
r("            table.writerow(row)", "            table.writerow(row + list(done.values()))")
r("    check(server, 'before the stop,')", "    mix.end(); say('mix', done)\n    check(server, 'before the stop,')")
exec(compile(src, 'mix', 'exec'))
