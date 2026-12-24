"""Everything around a death, with real bots: nothing twice, nothing lost. death.py BINARY PORT THREADS [ROUNDS]"""
import sys, time, tempfile, subprocess, os, re, json, random
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]); rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 40
P = Path(__file__).resolve().parent; d = Path(tempfile.mkdtemp(prefix='death-', dir=P))
c = bench.base_config(port, 5, 4); c['default_gamemode'] = 'Survival'; c['force_gamemode'] = False; c['world'] = {'chunk': {'type': 'anvil'}}
c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}
(d / 'phynix.toml').write_text(bench.to_toml(c)); boots = 0; bad = 0; done = 0
def boot():
    global s, b, boots
    boots += 1; s = bench.Server(binary, d, dict(os.environ), d / f'server{boots}.log'); assert s.wait_line('Server is now running', 120)
    b = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); b.read(b.process.stdout)
def bot(line): b.send(line)
def said(pattern, since, timeout=8): return b.wait_line(pattern, timeout, since)
def ask(command, pattern=None):
    since = len(s.lines); s.send(command); s.drain(); return [str(l[-1]) for l in s.lines[since:] if 'bench-marker' not in str(l[-1])]
X, Z = 200, 200; Y = 101
SPOT = (X, Y, Z)
def join(name):
    since = len(b.lines); bot(f'{name} join'); assert said(f'{name} joined', since, 30), name; s.send(f'op {name}')
def ground():
    items = {}; far = []
    for line in ask('execute as @e[type=minecraft:item] run data get entity @s'):
        m = re.search(r'Item: \{(.*?)\}(?:,|\})', line); i = re.search(r'Item: \{.*?id: "minecraft:(\w+)"', line); n = re.search(r'Item: \{.*?count: (\d+)', line); p = re.search(r'Pos: \[([-\d.]+)d?, ([-\d.]+)d?, ([-\d.]+)d?\]', line)
        if not i or i[1] not in ALL: continue
        items[i[1]] = items.get(i[1], 0) + int(n[1] if n else 1)
        if p and max(abs(float(p[1]) - X - .5), abs(float(p[3]) - Z - .5), abs(float(p[2]) - Y)) > 6: far.append((i[1], p[0]))
    return items, far
ALL = ('diamond', 'iron_ingot', 'stick', 'diamond_chestplate', 'shield', 'golden_sword', 'totem_of_undying')
def held(name):
    out = {}
    for item in ALL:
        for line in ask(f'clear {name} minecraft:{item} 0'):
            m = re.search(r'Found (\d+) matching', line)
            if m: out[item] = int(m[1])
    return out
def add(*dicts):
    out = {}
    for x in dicts:
        for k, v in x.items(): out[k] = out.get(k, 0) + v
    return out
class Any:
    def __eq__(self, other): return True
    def __repr__(self): return 'anything'
ANY = Any(); LOAD = {'diamond': 48, 'iron_ingot': 7, 'diamond_chestplate': 1, 'shield': 1}
def chest():
    out = {}
    for line in ask(f'data get block {X} {Y} {Z + 2} Items'):
        for i, n in re.findall(r'count: (\d+), id: "minecraft:(\w+)"', line): out[n] = out.get(n, 0) + int(i)
    return out
def ready(victim='V', load=True):
    bot(f'{victim} close'); time.sleep(.1)
    s.send('kill @e[type=minecraft:item]'); s.send('kill @e[type=minecraft:experience_orb]'); s.send('clear A'); s.send(f'clear {victim}'); s.send(f'effect clear {victim}')
    s.send(f'setblock {X} {Y} {Z + 2} minecraft:air'); s.send(f'setblock {X} {Y} {Z + 2} minecraft:chest')
    s.send(f'tp {victim} {X} {Y} {Z}'); s.send(f'tp A {X + 2} {Y} {Z}')
    if load:
        s.send(f'give {victim} minecraft:diamond 48'); s.send(f'give {victim} minecraft:iron_ingot 7')
        s.send(f'item replace entity {victim} armor.chest with minecraft:diamond_chestplate'); s.send(f'item replace entity {victim} weapon.offhand with minecraft:shield')
        s.send(f'item replace entity {victim} container.8 with minecraft:golden_sword[minecraft:enchantments={{"minecraft:vanishing_curse":1}}]')
    s.drain(); time.sleep(.3)
def back(victim='V'):
    since = len(b.lines); bot(f'{victim} respawn'); alive = said(f'{victim} respawned', since, 3); bot(f'{victim} close'); time.sleep(.15); return alive
def check(name, got, want, note=''):
    global bad, done; done += 1
    if got == want: print('ok   ', name, flush=True)
    else: bad += 1; print('WRONG', name, 'got', got, 'want', want, note, flush=True)
def death(name, kill, want=LOAD, on_ground=None, before=None, wait=1.0, protect=True, alive_after=True):
    """kill() ends V; everything of `want` is there once afterwards, on the ground where V died."""
    ready(); 
    if before: before()
    if protect: time.sleep(3.2)
    since = len(b.lines); kill(); died = said('V died', since, 10); time.sleep(wait)
    lying, far = ground(); lying = add(lying, held('A')); got = (bool(died), lying, held('V'), chest(), far)
    check(name + ', dead', got[1:3], (want if on_ground is None else on_ground, {}), got)
    if far: check(name + ', place', far, [])
    alive = back(); time.sleep(.6); lying, _ = ground(); after = add(lying, held('A'), held('V'), chest())
    after.pop('golden_sword', None) if on_ground is not None else None
    check(name + ', respawned', (bool(alive), after), (alive_after, want), (lying, held('V'), chest()))
def base():
    for g in ('spawn_mobs false', 'mob_drops true', 'send_command_feedback true', 'advance_time false'): s.send(f'gamerule minecraft:{g}')
    s.send('forceload add 160 160 240 240'); s.send('forceload add -16 -16 16 16'); time.sleep(5)
    for c in (f'fill {X - 14} {Y - 1} {Z - 14} {X + 14} {Y - 1} {Z + 14} minecraft:stone', 'fill -5 199 -5 5 199 5 minecraft:stone'):
        for _ in range(60):
            if 'filled' in str(ask(c)): break
            time.sleep(1)
        else: raise SystemExit('no platform')
    s.send(f'fill {X - 14} {Y - 1} {Z - 14} {X + 14} {Y - 1} {Z + 14} minecraft:stone'); s.send(f'fill {X - 14} {Y} {Z - 14} {X + 14} {Y + 9} {Z + 14} minecraft:air')
    s.send('fill -5 199 -5 5 199 5 minecraft:stone'); s.send('setworldspawn 0 200 0'); s.send('gamerule minecraft:respawn_radius 0'); s.drain()
boot(); base(); join('V'); join('A'); s.send('gamemode survival V'); s.send('gamemode survival A')
s.send('attribute A minecraft:attack_damage base set 1000'); s.drain()
hit = lambda: bot('A attack')
def click_cursor(): bot('V click 36 0 0'); time.sleep(.3)
def crafting(): bot('V click 36 0 0 ; V' if False else 'V click 36 0 0 ; click 1 1 0 ; click 2 1 0'); time.sleep(.3)
def open_chest(): since = len(b.lines); bot(f'V open {X} {Y} {Z + 2}'); assert said('V opened', since), 'no chest'; bot('V click 54 0 0'); time.sleep(.3)
part = {k: v for k, v in LOAD.items() if k != 'diamond'}
death('console /kill', lambda: s.send('kill V'))
death('chat /kill', lambda: bot('V cmd kill @s'))
death('killed by a player', hit)
s.send(f'effect clear V')
def fall(): s.send(f'tp V {X} {Y + 40} {Z}'); s.drain(); time.sleep(.5); bot('V fall 40')
death('fall', fall, wait=3.5)
death('chat /kill, respawn at once', lambda: bot('V cmd kill @s ; respawn'), wait=1.5, alive_after=ANY)
def hit_and_respawn(): bot('A attack'); bot('V respawn')
death('killed by a player, respawn at once', hit_and_respawn, wait=1.5, alive_after=ANY)
less = {**LOAD, 'diamond': 0}; less.pop('diamond')
death('cursor full in the inventory, /kill', lambda: s.send('kill V'), on_ground=ANY, before=click_cursor)
death('crafting grid and cursor, killed by a player', hit, on_ground=ANY, before=crafting)
death('chest open, cursor full, killed by a player', hit, on_ground=ANY, before=open_chest)
death('chest open, cursor full, chat /kill', lambda: bot('V cmd kill @s'), on_ground=ANY, before=open_chest)
def void(): s.send(f'tp V {X} -150 {Z}')
death('void', void, want={}, wait=2)
def gone(name, line, before=None):
    ready(); before and before(); time.sleep(3.2); since = len(b.lines); line(); said('V dropped', since); time.sleep(1.2)
    lying = add(ground()[0], held('A')); join('V'); time.sleep(.5); back(); time.sleep(.6)
    after = add(ground()[0], held('A'), held('V'), chest()); after.pop('golden_sword', None); check(name, after, LOAD, lying)
gone('chat /kill and disconnect at once', lambda: bot('V cmd kill @s ; drop'))
gone('killed by a player and disconnect at once', lambda: (bot('A attack'), bot('V drop')))
gone('disconnect and killed by a player at once', lambda: (bot('V drop'), bot('A attack')))
gone('cursor full, killed by a player, disconnect at once', lambda: (bot('A attack'), bot('V drop')), click_cursor)
gone('chest open, killed by a player, disconnect at once', lambda: (bot('A attack'), bot('V drop')), open_chest)
s.send('gamerule minecraft:keep_inventory true')
KEPT = {**LOAD, 'golden_sword': 1}
for name, kill in (('console /kill', lambda: s.send('kill V')), ('killed by a player', hit), ('chat /kill', lambda: bot('V cmd kill @s'))):
    ready(); time.sleep(3.2); since = len(b.lines); kill(); said('V died', since); time.sleep(.7); lying = ground()[0]; back(); time.sleep(.6); check('keepInventory, ' + name, (lying, held('V')), ({}, KEPT))
s.send('gamerule minecraft:keep_inventory false')
# Races: the victim clicks all the time while it is killed.
def race(name, clicks, kill):
    global bad, done
    wrong = {}
    for n in range(rounds):
        ready(); time.sleep(0 if n else 3.2)
        if clicks == 'chest': since = len(b.lines); bot(f'V open {X} {Y} {Z + 2}'); said('V opened', since)
        a = 54 if clicks == 'chest' else 36; to = lambda: random.randrange(0, 27) if clicks == 'chest' else random.choice([1, 2, 3, 4, *range(9, 35)])
        for _ in range(8):
            bot('V ' + ' ; '.join(f'click {a + random.randrange(2)} {random.randrange(2)} {random.choice([0, 0, 1])} ; click {to()} {random.randrange(2)} 0' for _ in range(6))); time.sleep(.012)
        time.sleep(random.random() * .05); since = len(b.lines); s.send('damage V 1 minecraft:generic') if False else None; kill()
        for _ in range(4): bot('V ' + ' ; '.join(f'click {a + random.randrange(2)} 0 {random.choice([0, 1])} ; click {to()} 0 0' for _ in range(6))); time.sleep(.008)
        said('V died', since, 6); time.sleep(.25); back(); time.sleep(.4)
        after = add(ground()[0], held('A'), held('V'), chest()); after.pop('golden_sword', None)
        if after != LOAD: wrong[n] = after
        time.sleep(3)
    check(f'{name}, {rounds} times', wrong, {})
race('clicks in the inventory, killed by a player', 'inventory', hit)
race('clicks in a chest, killed by a player', 'chest', hit)
race('clicks in a chest, console /kill', 'chest', lambda: s.send('kill V'))
# Armour, totem, mending, /enchant
def one(command, pattern):
    for line in ask(command):
        m = re.search(pattern, line)
        if m: return m[1]
s.send('attribute A minecraft:attack_damage base set 6'); ready(load=False); time.sleep(3.2)
s.send('item replace entity V armor.chest with minecraft:iron_chestplate'); s.send('give V minecraft:diamond 48'); s.drain(); time.sleep(.6); hit(); time.sleep(.6)
check('armor wears', one('data get entity V equipment.chest', r'damage"?: (\d+)'), '1', ask('data get entity V equipment'))
s.send('effect give V minecraft:instant_health 1 5'); s.send('item replace entity V armor.chest with minecraft:iron_chestplate[minecraft:damage=239]'); s.drain(); time.sleep(.8); hit(); time.sleep(.6)
check('armor breaks', (one('clear V minecraft:iron_chestplate 0', r'Found (\d+)'), held('V')), (None, {'diamond': 48}), ask('data get entity V equipment'))
s.send('attribute A minecraft:attack_damage base set 1000'); s.send('effect give V minecraft:instant_health 1 5'); s.send('item replace entity V weapon.offhand with minecraft:totem_of_undying'); s.drain(); time.sleep(.8)
since = len(b.lines); hit(); died = said('V died', since, 1.5); check('totem saves once', (bool(died), held('V'), ground()[0]), (False, {'diamond': 48}, {}))
print('   ', ask('data get entity V Health'), ask('data get entity V HurtTime')); time.sleep(.6); since = len(b.lines); hit(); died = said('V died', since, 3); print('   ', ask('data get entity V Health'), b.lines[-3:]); time.sleep(.5); check('and then no more', (bool(died), add(ground()[0], held('A'))), (True, {'diamond': 48})); back()
ready(load=False); time.sleep(.5); s.send('item replace entity V weapon.mainhand with minecraft:diamond_sword[minecraft:damage=500,minecraft:enchantments={"minecraft:mending":1}]')
s.send(f'summon minecraft:experience_orb {X} {Y} {Z} {{Value:10}}'); time.sleep(2)
check('mending', one('data get entity V Inventory[{Slot:0b}]', r'damage"?: (\d+)') in ('480', '498'), True, ask('data get entity V Inventory[{Slot:0b}]'))
s.send('item replace entity V weapon.mainhand with minecraft:golden_apple'); s.drain(); eaten = []
for k in range(2): s.send('effect clear V'); s.drain(); bot('V use 0'); time.sleep(2.4); eaten.append('regeneration' in str(ask('data get entity V active_effects')))
check('one apple is eaten once', eaten, [True, False])
s.send('item replace entity V weapon.mainhand with minecraft:diamond_sword'); s.drain(); bot('V cmd enchant @s sharpness 3'); time.sleep(.6)
check('/enchant', (one('data get entity V Inventory[{Slot:0b}]', r'sharpness"?: (\d+)'), one('clear V minecraft:diamond_sword 0', r'Found (\d+)')), ('3', '1'), ask('data get entity V Inventory[{Slot:0b}]'))
# A stop right after a death, and a start on the same world.
def stopped(name, kill, before=None, keep=False):
    global s, b
    s.send(f'gamerule minecraft:keep_inventory {str(keep).lower()}'); ready(); before and before(); time.sleep(3.2)
    kill(); ended = s.stop(); b.process.kill(); logs = [p for p in bench.problems(s) if 'ERROR' in str(p)]
    boot(); time.sleep(3); join('A'); join('V'); time.sleep(.6); back(); time.sleep(.6)
    lying = ground()[0]; after = add(lying, held('A'), held('V'), chest()); keep or after.pop('golden_sword', None)
    check(name, (ended['exit_code'], after, logs), (0, KEPT if keep else LOAD, []), (lying, held('V')))
s.send(f'tp A {X + 2} {Y} {Z}')
stopped('stop right after console /kill', lambda: s.send('kill V'))
s.send('attribute A minecraft:attack_damage base set 1000')
stopped('stop right after a player kills', lambda: (hit(), time.sleep(.02)))
stopped('stop right after chat /kill, chest open', lambda: (bot('V cmd kill @s'), time.sleep(.02)), open_chest)
stopped('stop right after console /kill, keepInventory', lambda: s.send('kill V'), keep=True)
print('stop', s.stop()); b.process.kill()
for p in bench.problems(s): print('   log', str(p)[:200])
print('DONE', done, 'checks', bad, 'wrong', d)
