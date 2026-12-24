#!/usr/bin/env python3
"""Runs plugins on Phynix or Paper with bots, and compares what the bots see with what is expected.

See README.md for the parts, and `run.py --help` for the options.
"""

import argparse
import fnmatch
import importlib
import json
import shutil
import sys
import tempfile
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import testing
from bots import BotError
from server import Server

HERE = Path(__file__).resolve().parent
PROBE = "Probe"


def arguments():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tests", nargs="*", help="names or patterns, all but the slow ones without")
    parser.add_argument("--server", choices=["bridge", "phynix", "paper"], default="phynix")
    parser.add_argument("--binary", help="the phynix binary or Paper's jar")
    parser.add_argument("--bridge", help="libpatchbukkit.so for --server bridge")
    parser.add_argument("--paper-cache", help="a folder with Paper's unpacked cache, libraries and versions")
    parser.add_argument("--plugin-libraries", help="a folder that is copied into the plugin folder first")
    parser.add_argument("--eula", help="an eula.txt whose owner has agreed to Minecraft's EULA")
    parser.add_argument("--jars", action="append", default=[], help="folders with plugin jars, the first one wins")
    parser.add_argument("--probe", help="the probe plugin that probe/build.sh made")
    parser.add_argument("--bots", help="the bot program phynix-test-bots")
    parser.add_argument("--java", default="/usr/lib/jvm/java-25-openjdk-amd64")
    parser.add_argument("--work", default=tempfile.gettempdir(), help="where the server folders go")
    parser.add_argument("--keep", action="store_true", help="keep the folders of runs without a failure too")
    parser.add_argument("--baseline", help="results of a run on Paper to compare with")
    parser.add_argument("--results", help="write the results to this JSON file")
    parser.add_argument("--prove", action="store_true", help="also run the broken cases, each has to be noticed")
    parser.add_argument("--together", action="store_true", help="give every server the plugins of all chosen tests")
    parser.add_argument("--plugin", action="append", default=[], help="one more plugin for every server, may be repeated")
    parser.add_argument("--whole-world", action="append", default=[], help="a world that is not split, may be repeated")
    parser.add_argument("--parallel", type=int, default=1, help="servers at the same time")
    parser.add_argument("--minutes", type=float, default=2, help="length of the load tests, 30 before a release")
    parser.add_argument("--players", type=int, default=6, help="bots of the load tests, 20 before a release")
    parser.add_argument("--list", action="store_true")
    return parser.parse_args()


def find_jar(options, name):
    if name == PROBE:
        return Path(options.probe)
    for folder in options.jars:
        found = [jar for jar in Path(folder).glob("*.jar") if jar.name.lower().startswith(name.lower() + "-")]
        if found:
            return max(found, key=lambda jar: jar.stat().st_mtime)
    return None


class Run:
    """One test or one of its broken cases."""

    def __init__(self, function, number, case, plugins):
        self.function = function
        self.name = function.__name__
        self.settings = function.settings
        self.number = number
        self.case = case
        without = self.settings["broken"][case].without if case else ()
        self.plugins = tuple(sorted(set(plugins) - set(without)))
        self.result = None

    def group(self):
        """Runs of the same group share a server."""
        if self.settings["alone"]:
            return self.number
        return self.plugins, repr(self.settings["files"]), repr(self.settings["functions"])


class Runner:
    def __init__(self, options):
        self.options = options
        self.work = Path(tempfile.mkdtemp(prefix=f"plugin-tests-{options.server}-", dir=options.work))
        self.baseline = json.loads(Path(options.baseline).read_text()) if options.baseline else {}
        self.printing = threading.Lock()

    def say(self, text):
        with self.printing:
            print(text, flush=True)

    def start(self, runs):
        """A server for these runs, or None and why there is none."""
        settings, plugins = runs[0].settings, runs[0].plugins
        jars = {name: find_jar(self.options, name) for name in plugins}
        if missing := [name for name, jar in jars.items() if jar is None]:
            return None, f"no jar of {', '.join(missing)}"
        files = {
            path: text(jars) if callable(text) else text for path, text in settings["files"].items()
        }
        directory = Path(tempfile.mkdtemp(prefix=f"{runs[0].name}-", dir=self.work)) / "server"
        server = Server(self.options, directory, jars.values(), files, settings["functions"], settings["tty"],
                        settings["nether"])
        if not server.start():
            server.kill()
            return None, "the server did not start: " + " | ".join(server.said(-5))
        if not plugins:
            return server, server.bad_lines()
        enabled = server.probe("plugins", seconds=60)
        if not isinstance(enabled, dict) or not all(enabled.get(name) for name in plugin_names(jars.values())):
            bad = server.bad_lines()[:3]
            server.stop()
            return None, f"not enabled: {enabled}, wanted {sorted(plugin_names(jars.values()))}, log: {bad}"
        return server, server.bad_lines()

    def run_group(self, runs):
        server, bad = None, []
        for run in runs:
            if server is None or not server.running():
                server, bad = self.start(runs)
            run.result = {"rows": [], "facts": {}}
            if server is None:
                run.result["rows"] = [
                    {"step": "server and plugins start", "expected": "started", "got": bad, "ok": False}
                ]
            else:
                row = {"step": "server and plugins start", "expected": "no bad line", "got": bad[:3], "ok": not bad}
                self.run_one(run, server)
                run.result["rows"].insert(0, row)
                run.result["folder"] = str(server.directory)
            self.report(run)
        if server is not None and server.running():
            server.stop()
        if server is not None and not self.options.keep and all(good(run) for run in runs):
            shutil.rmtree(server.directory.parent)

    def run_one(self, run, server):
        baseline = self.baseline.get(run.name, {}).get("facts")
        t = testing.Test(server, self.options, run.name, run.number, run.case, baseline)
        since, started, crashed = server.mark(), time.monotonic(), False
        try:
            run.function(t)
        except testing.Stopped:
            pass
        except Exception as error:
            crashed = not isinstance(error, BotError)
            place = traceback.extract_tb(error.__traceback__)
            place = next((frame for frame in reversed(place) if frame.name == run.name), place[-1])
            t.check(f"line {place.lineno}: {place.line}", "goes on", f"{type(error).__name__}: {error}", False)
            if crashed and not isinstance(error, (OSError, RuntimeError)):
                self.say(traceback.format_exc())
        finally:
            t.end()
        if server.starts == 1:
            bad = server.bad_lines(since)
            t.check("nothing bad in the log", "no bad line", bad[:3], not bad)
        if server.running() and not server.answers():
            server.kill()
            t.check("the server answers after the test", "an answer", "none", False)
        run.result = {"rows": t.rows, "facts": t.facts, "seconds": round(time.monotonic() - started, 1)}

    def report(self, run):
        title = run.name + (f", broken: {run.case}" if run.case else "")
        lines = [f"{'ok  ' if good(run) else 'FAIL'} {title} ({run.result.get('seconds', 0)} s)"]
        for row in run.result["rows"]:
            if not row["ok"]:
                lines.append(f"       {row['step']}\n         expected {row['expected']}\n         got      {str(row['got'])[:600]}")
        self.say("\n".join(lines))


def plugin_names(jars):
    """The names that the jars give themselves."""
    import re
    import zipfile

    names = set()
    for jar in jars:
        with zipfile.ZipFile(jar) as content:
            file = "paper-plugin.yml" if "paper-plugin.yml" in content.namelist() else "plugin.yml"
            names.add(re.search(r"^name:\s*['\"]?([\w.-]+)", content.read(file).decode(), re.MULTILINE)[1])
    return names


def good(run):
    return all(row["ok"] for row in run.result["rows"])


def chosen(options):
    for file in sorted((HERE / "tests").glob("*.py")):
        importlib.import_module(f"tests.{file.stem}")
    kind = "paper" if options.server == "paper" else "phynix"
    for function in testing.TESTS:
        named = any(fnmatch.fnmatch(function.__name__, pattern) for pattern in options.tests)
        slow = function.settings["slow"]
        if (named or not options.tests and not slow) and function.settings["only"] in (None, kind):
            yield function


def main():
    options = arguments()
    functions = list(chosen(options))
    if options.list:
        for function in functions:
            print(f"{function.__name__}: {(function.__doc__ or '').strip()}")
            for case, broken in function.settings["broken"].items():
                print(f"    broken: {case} -> {broken.step}")
        return 0
    if options.server == "bridge" and not options.bridge:
        sys.exit("--server bridge needs --bridge")
    needed = [function for function in functions if function.settings["plugins"] is not None]
    for name in ("binary", "bots", *(("probe", "paper_cache") if needed else ())):
        if not getattr(options, name):
            sys.exit(f"--{name.replace('_', '-')} is missing")
    everything = {name for function in needed for name in function.settings["plugins"]}
    runs = []
    for function in functions:
        plugins = ()
        if function in needed:
            plugins = {PROBE, *options.plugin, *(everything if options.together else function.settings["plugins"])}
        cases = [None, *(function.settings["broken"] if options.prove else [])]
        for case in cases:
            runs.append(Run(function, len(runs), case, plugins))
    groups = {}
    for run in runs:
        groups.setdefault(run.group(), []).append(run)
    runner = Runner(options)
    print(f"{len(runs)} runs on {len(groups)} servers in {runner.work}", flush=True)
    with ThreadPoolExecutor(options.parallel) as pool:
        list(pool.map(runner.run_group, groups.values()))
    results = {run.name: run.result for run in runs if run.case is None}
    proofs = prove(runs)
    if options.results:
        Path(options.results).write_text(json.dumps({**results, "broken cases": proofs}, indent=1))
    failed = [name for name, result in results.items() if not all(row["ok"] for row in result["rows"])]
    print(f"\n{len(results) - len(failed)} of {len(results)} tests passed. Failed: {', '.join(failed) or 'none'}")
    unnoticed = [proof for proof in proofs if proof["result"] == "NOT noticed"]
    return 1 if failed or unnoticed else 0


def prove(runs):
    """For each broken case whether the step that is meant for it has failed, and only because of it."""
    proofs = []
    whole = {run.name: run for run in runs if run.case is None}
    for run in runs:
        if run.case is None:
            continue
        step = run.settings["broken"][run.case].step

        def passed(result):
            rows = [row["ok"] for row in result["rows"] if row["step"] == step]
            return all(rows) if rows else None

        normal = whole[run.name].result
        if passed(normal) is not True:
            result = "says nothing, the step fails without it too"
        elif passed(run.result) is False:
            result = "noticed"
        elif not all(row["ok"] for row in normal["rows"]):
            result = "says nothing, the test fails without it too"
        else:
            result = "NOT noticed"
        proofs.append({"test": run.name, "broken": run.case, "step": step, "result": result})
        print(f"{result:12} {run.name}: {run.case} -> {step}")
    return proofs


if __name__ == "__main__":
    sys.exit(main())
