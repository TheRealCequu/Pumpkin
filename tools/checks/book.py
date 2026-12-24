"""Books of a player without rights that show themselves over and over. book.py BINARY PORT THREADS"""
import sys, time, tempfile, os, re, subprocess
sys.path.insert(0, os.environ['CHECKS'] + '/bench'); import bench
from pathlib import Path
binary, port, threads = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
P = Path(__file__).resolve().parent; d = Path(tempfile.mkdtemp(prefix='book-'))
c = bench.base_config(port, 5, 4); c['default_gamemode'] = 'Creative'; c['region_threading'] = {'enabled': threads > 0, 'threads': max(threads, 1)}
(d / 'phynix.toml').write_text(bench.to_toml(c)); s = bench.Server(binary, d, dict(os.environ), d / 'server.log'); assert s.wait_line('Server is now running', 120)
b = bench.Process([str(P / 'bots/target/release/mixbot'), f'127.0.0.1:{port}'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); b.read(b.process.stdout)
b.send('F00 join'); assert b.wait_line('F00 joined', 40, 0); time.sleep(2)
def ask(c):
    n = len(s.lines); t = time.monotonic(); s.send(c); s.drain(); return round(time.monotonic() - t, 2), [str(l[-1])[:200] for l in s.lines[n:] if 'bench-marker' not in str(l[-1])]
A = "{nbt:\"Inventory[].components.'minecraft:custom_data'.x\",entity:'F00',interpret:1b}"
cases = {'plain': "'hello'", 'deep list': '[' * 200 + A + ']' * 200, 'twice': f'[{A},{A}]', 'chain': A, 'chain in lists': '[' * 20 + A + ']' * 20, 'big twice': "[{text:'" + 'x' * 3000 + "'}," + A + ',' + A + ']'}
print(ask('deop F00'))
for name, x in cases.items():
    ask('clear F00'); time.sleep(.3)
    print(name, ask(f"give F00 minecraft:written_book[written_book_content={{title:'b',author:'x',pages:[{A}]}},custom_data={{x:{x}}}]")[1][:1])
    b.send('F00 hold 0 ; use 0'); time.sleep(1); t = time.monotonic()
    print('   answer after', ask('data get entity F00 Pos'), 'alive', s.process.poll() is None)
    print('   page', [re.search(r'pages: (.{0,120})', l)[1] for l in ask('data get entity F00 Inventory[0]')[1] if 'pages: ' in l])
    if s.process.poll() is not None: break
for c in ("summon text_display 0 120 0 {text:{selector:'@s'},Tags:[t]}", 'data get entity @e[tag=t,limit=1] text', 'scoreboard objectives add k dummy', 'scoreboard players set F00 k 5',
  "execute as F00 run bossbar add a:30 {score:{name:'*',objective:k}}", "data modify storage a:c x set value " + '[' * 20 + "{nbt:x,storage:'a:c',interpret:1b}" + ']' * 20, "bossbar add a:3 {nbt:x,storage:'a:c',interpret:1b}",
  "data modify storage a:c x set value [{nbt:x,storage:'a:c',interpret:1b},{nbt:x,storage:'a:c',interpret:1b}]", "bossbar add a:4 {nbt:x,storage:'a:c',interpret:1b}", 'data merge block 0 100 0 {}'):
    print(c[:70], '->', ask(c))
print(s.stop(), bench.problems(s)); b.process.kill()
