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

file = d / 'phynix.toml'; file.write_text('# My server, 1st line\n' + file.read_text().replace('seed', '# about the seed\nseed', 1).rstrip() + '\n# the last line\n'); old = file.read_text()
def comments(): return [l for l in file.read_text().splitlines() if l.startswith('#')]
mine = comments()
def join(name, wait=15): since = len(b.lines); bot(f'{name} join'); return bool(said(f'{name} joined', since, wait))
def check(name, got, want):
    global bad, done; done += 1; bad += got != want; print('ok   ' if got == want else 'WRONG', name, '' if got == want else (got, want), flush=True)
def again():
    ended = s.stop(); b.process.kill(); check('stop', ended['exit_code'], 0); boot()
def listed(): return [l for l in file.read_text().splitlines() if 'white_list' in l]
boot(); s.send('whitelist add Friend'); check('stranger before', join('Stranger'), True)
print(ask('whitelist on')); time.sleep(1); print('   ', [str(l[-1]) for l in b.lines[-2:]]); check('in the file', listed(), ['white_list = true']); check('comments stay', comments()[:len(mine)], mine)
check('stranger after /whitelist on', join('Stranger2', 4), False); check('friend after /whitelist on', join('Friend'), True)
again(); check('stranger after the restart', join('Stranger', 4), False); print('   ', [str(l[-1]) for l in b.lines[-2:]]); check('friend after the restart', join('Friend'), True); print(ask('whitelist on'))
print(ask('whitelist off')); check('in the file', listed(), ['white_list = false']); check('stranger after /whitelist off', join('Stranger3'), True)
again(); check('stranger after the second restart', join('Stranger'), True); print(ask('whitelist off')); check('comments stay', comments()[:len(mine)], mine)
new = file.read_text().replace('white_list = false\n', ''); print('the rest of the file is as it was:', new.split() == old.split())
print('stop', s.stop()); b.process.kill()
for p in bench.problems(s): print('   log', str(p)[:200])
print('DONE', done, 'checks', bad, 'wrong', d)
