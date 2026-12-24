"""Long run: bots of all kinds, regions on, one whole world, memory every minute, a stop and start every CYCLE seconds.
long.py BINARY PORT DIRECTORY SECONDS CYCLE. The same directory goes on with its world."""
import sys, time, subprocess, os, random, threading, re, csv
sys.path.insert(0, os.environ['CHECKS'] + '/bench')
sys.path.insert(0, os.environ['CHECKS'] + '/tools')
import bench
from herd import herd
from pathlib import Path
S = Path(os.environ['CHECKS']); P = Path(__file__).resolve().parent
binary, port, directory, total, cycle = Path(sys.argv[1]), int(sys.argv[2]), Path(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5])
new = not directory.exists(); directory.mkdir(parents=True, exist_ok=True)
COWS, KEEPERS, ITEMS, LOOPS = 40, 4, 48, 6
spots = [(x * 400, z * 400) for x in range(3) for z in range(2)]
config = bench.base_config(port, 8, 6); config['allow_nether'] = True; config['world'] = {'chunk': {'type': 'anvil'}, 'autosave_ticks': 2400}
config['region_threading'] = {'enabled': True, 'threads': 2, 'whole_worlds': ['minecraft:the_nether']}
if new: (directory / 'phynix.toml').write_text(bench.to_toml(config))
report = open(directory / 'report.txt', 'a'); table = csv.writer(open(directory / 'minutes.csv', 'a', buffering=1))
def say(*text):
    line = ' '.join(map(str, (time.strftime('%H:%M:%S'), *text))); print(line, flush=True); print(line, file=report, flush=True)
bad = 0
def wrong(*text):
    global bad; bad += 1; say('WRONG', *text)
def start():
    n = len(list(directory.glob('server*.log')))
    if os.environ.get('TURNS'):
        whole = [['world'], []][n % 2]; config['region_threading']['whole_worlds'] = whole; (directory / 'phynix.toml').write_text(bench.to_toml(config)); say('whole worlds', whole)
    began = time.monotonic(); server = bench.Server(binary, directory, dict(os.environ), directory / f'server{n:03}.log')
    if not server.wait_line('Server is now running', 180): wrong('no start'); sys.exit(1)
    say('started in', round(time.monotonic() - began, 1), 's'); return server
def group(prefix, count, behaviour, radius, seconds):
    bots = bench.Process([str(S / 'bench/pumpkin-load-test'), f'--address=127.0.0.1:{port}', f'--bots={count}', f'--name-prefix={prefix}', f'--duration={seconds}',
        f'--behaviour={behaviour}', f'--radius={radius}', '--view-distance=6', '--wait-for-start'], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    bots.read(bots.process.stderr); threading.Thread(target=bots.process.stdout.read, daemon=True).start()
    if not bots.wait_line(f'joined={count} lost=0', 90): wrong(prefix, 'did not join', bots.lines[-1:] )
    bots.send('start'); return bots
def number(server, command):
    found = server.query(command, r'(?:Count: (\d+)|failed|No entity|not loaded)', 20)
    return int(found) if found and str(found).isdigit() else 0
def count(server):
    """Every cow and every counted item, with the world standing still."""
    server.send('tick freeze'); time.sleep(1); server.drain()
    result = {'cows': number(server, 'execute if entity @e[tag=herd]')}
    for n in range(KEEPERS): result[f'Keep{n}'] = int(server.query(f'clear Keep{n} minecraft:diamond 0', rf'(?:Found (\d+) matching .* Keep{n}\b|No items were found on player Keep{n}\b|No player)', 20) or 0)
    for n in range(LOOPS):
        x, z = spots[n]; found = 0
        for dx in (8, 9):
            data = server.query(f'data get block {x + dx} 119 {z} Items', rf'{x + dx}, 119, {z} has the following block data: (.*)|(?:not a block entity|not loaded|Found no)', 20)
            found += sum(map(int, re.findall(r'count: (\d+)', data or '')))
        result[f'loop{n}'] = found
    server.send('tick unfreeze'); return result
want = {'cows': COWS, **{f'Keep{n}': ITEMS for n in range(KEEPERS)}, **{f'loop{n}': ITEMS for n in range(LOOPS)}}
def check(server, when):
    got = count(server); differ = {k: (got[k], want[k]) for k in want if got[k] != want[k]}
    wrong(when, 'counted, wanted', differ) if differ else say(when, 'all there:', COWS, 'cows,', ITEMS * (KEEPERS + LOOPS), 'items')
rng = random.Random(); began = time.monotonic(); server = start()
if new:
    for c in ('gamerule minecraft:send_command_feedback true', 'gamerule minecraft:max_block_modifications 1000000', 'gamerule minecraft:keep_inventory true',
              'gamerule minecraft:max_entity_cramming 0', 'gamerule minecraft:mob_griefing false'): server.send(c)
    for x, z in spots: server.send(f'forceload add {x - 32} {z - 32} {x + 32} {z + 32}')
    time.sleep(15); server.drain()
    for n in range(COWS):
        x, z = spots[n % len(spots)]
        server.send(f'summon minecraft:cow {x + n % 7} 121 {z} {{Tags:["herd","c{n}"],PersistenceRequired:1b,NoGravity:1b,Invulnerable:1b}}')
    for n in range(LOOPS):
        x, z = spots[n]; server.send(f'setblock {x + 8} 119 {z} minecraft:hopper[facing=east]'); server.send(f'setblock {x + 9} 119 {z} minecraft:hopper[facing=west]')
        server.send(f'item replace block {x + 8} 119 {z} container.0 with minecraft:emerald {ITEMS}')
    server.drain()
first = new; stops = 0
while time.monotonic() - began < total:
    until = time.monotonic() + min(cycle, total - (time.monotonic() - began)); left = int(until - time.monotonic()) + 60
    groups = [group('Keep', KEEPERS, 'stand', 10, left), group('Walk', 6, 'walk', 120, left), group('Ring', 4, 'circle', 40, left)]
    names = [f'Walk{n}' for n in range(6)] + [f'Ring{n}' for n in range(4)] + [f'Keep{n}' for n in range(KEEPERS)]
    for i, name in enumerate(names): x, z = spots[i % len(spots)]; server.send(f'tp {name} {x} 120 {z}')
    if first:
        for n in range(KEEPERS): server.send(f'clear Keep{n}'); server.send(f'give Keep{n} minecraft:diamond {ITEMS}')
        first = False
    time.sleep(8); check(server, 'after the start,')
    guests = None; minute = time.monotonic(); since = len(server.lines); pid = server.process.pid
    while time.monotonic() < until - 15 and server.process.poll() is None:
        for _ in range(3):
            roll = rng.random(); name = rng.choice(names); x, z = rng.choice(spots)
            if roll < .3: server.send(f'tp {name} {rng.choice(names)}')
            elif roll < .55: server.send(f'execute in minecraft:overworld run tp {name} {x + rng.randint(-60, 60)} 120 {z + rng.randint(-60, 60)}')
            elif roll < .75: server.send(f'execute in minecraft:overworld positioned {x} 121 {z} run tp @e[tag=c{rng.randrange(COWS)}] ~ ~ ~')
            elif roll < .85: server.send(f'execute in minecraft:{rng.choice(["the_nether", "overworld"])} run tp {name} {x // 8} 120 {z // 8}')
            elif roll < .95: server.send(f'execute at {name} run fill ~-3 ~4 ~-3 ~3 ~6 ~3 minecraft:{rng.choice(["glass", "air", "sand"])} keep')
            else: server.send(f'execute at {name} run summon minecraft:{rng.choice(["zombie", "skeleton", "pig", "creeper", "boat"])}')
        if guests is None or guests.process.poll() is not None: guests = group('Guest', 3, 'walk', 30, rng.randint(5, 40))
        if time.monotonic() - minute >= 60:
            minute += 60; mark = len(server.lines); server.send('tps'); time.sleep(.5)
            tps = re.search(r'lowest: ([\d.]+)', ' '.join(str(l[-1]) for l in server.lines[mark:]))
            tasks = f'/proc/{pid}/task'; fds = f'/proc/{pid}/fd'
            row = [time.strftime('%H:%M:%S'), bench.memory_mb(pid)['rss_mb'], len(os.listdir(tasks)), len(os.listdir(fds)), tps and tps[1],
                   number(server, 'execute if entity @e')]
            table.writerow(row)
        for bots, size in zip(groups, (KEEPERS, 6, 4)):
            if bots.process.poll() is not None: wrong('bots ended early', bots.lines[-2:]); until = 0
        time.sleep(1)
    if server.process.poll() is not None: wrong('the server ended by itself', server.process.returncode, [str(l[-1]) for l in server.lines[-8:]]); break
    check(server, 'before the stop,')
    ended = server.stop(); stops += 1; say('stop', stops, ended)
    for bots in (*groups, guests): bots and bots.process.kill()
    if ended['exit_code'] != 0 or ended['seconds'] > 20: wrong('stop', ended)
    saved = herd(directory / 'world'); twice = {k: v for k, v in saved.items() if len(v) > 1}; lost = [n for n in range(COWS) if n not in saved]
    if twice or lost: wrong('on disk twice', twice, 'lost', lost)
    for problem in bench.problems(server): say('log', problem)
    if time.monotonic() - began < total: server = start()
if server.process.poll() is None: say('last stop', server.stop())
say('END', stops, 'stops,', bad, 'wrong')
