"""python3 -m unittest discover tools/pumpkin-load-test/bench"""
import contextlib
import io
import json
import os
import tempfile
import unittest
from argparse import Namespace
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import crowd
import report
from harness import CORES
from servers import Phynix

PLAYERS, GROUPS = 8, 2


def bots(**changes):
    """The report of bots that all saw a perfect server. `changes` are for the ones of group 0."""
    per_bot = []
    for index, (x, y, z) in enumerate(crowd.places(PLAYERS, GROUPS)):
        bot = {
            "disconnect": None,
            "position": [x, y, z],
            "tps": 20.0,
            "clock_tps": 20.0,
            "tick_interval_ms": {"p50": 50, "p95": 50, "p99": 50},
            "client_tps": 20.0,
            "view_chunks": 1000,
        }
        per_bot.append(bot | changes if index % GROUPS == 0 else bot)
    return {
        "per_bot": per_bot,
        "disconnected": sum(bot["disconnect"] is not None for bot in per_bot),
        "client_tps": {"mean": 20.0},
        "client_tick_interval_ms": {"p99": 52},
        "tick_interval_ms": {"p50": 50, "p95": 50, "p99": 50},
        "received_bytes_per_second": 0,
        "received_packets_per_second": 0,
        "received_moves_per_second": 0,
        "join_seconds": 1,
    }


def region(group):
    x, z = crowd.group_center(group)
    return {"at": [x - 9, z - 9], "tps": 20.0, "mspt": 5.0, "players": PLAYERS // GROUPS}


def result(bots, regions):
    result = {
        "groups": GROUPS,
        "bots": bots,
        "cores": {
            "server": 1.0,
            "server_kinds": {"regions": [0.3, 0.1], "helpers of regions": [0.2], "network": [0.1]},
            "bots": 0.1,
            "other": 0.0,
            "steal": 0.0,
        },
        "server_cores": len(CORES),
        "view_distance": 8,
        "ticking": {"regions": regions},
        "tick_kinds": Phynix.tick_kinds,
        "mspt": [],
        "memory": {"rss_mb": 1},
        "heap_mb": None,
    }
    result["per_group"] = crowd.per_group(result)
    return result


class Results(unittest.TestCase):
    def test_what_limited_a_run(self):
        both = [region(0), region(1)]
        merged = [region(0) | {"at": [1792, 1280], "players": PLAYERS}]
        lost = {"disconnect": "gone", "tps": 0.0, "client_tps": None, "view_chunks": 0}
        starved = bots(tps=15.0) | {"client_tps": {"mean": 15.0}}
        for expected, found in {
            "": result(bots(), both),
            "server": result(bots(tps=15.0), both),
            "bots": result(starved, both),
            "lost": result(bots(**lost), both),
            "places": result(bots(position=[0, -60, 0]), both),
            "regions": result(bots(), merged),
        }.items():
            with self.subTest(expected):
                self.assertEqual(",".join(crowd.limits(found)), expected)

    def test_a_lost_group_and_all_cpu_time_are_in_the_table(self):
        row = report.crowd_row(result(bots(disconnect="gone", tps=0.0), [region(1)]))
        self.assertEqual(row["tps_worst"], 0)
        # Threads that ended before the measurement did are only in the sum of the process.
        times = [round(row[kind], 2) for kind in ("ticks", "network", "chunk_cores", "rest")]
        self.assertEqual(times, [0.6, 0.1, 0, 0.3])

    def test_a_server_that_hangs_has_a_result(self):
        """And the players only leave when the server has been asked about its regions."""
        events = []

        def ask(command):
            events.append(command)
            raise RuntimeError("the console did not answer")

        process = SimpleNamespace(wait=lambda timeout: 0)
        session = SimpleNamespace(
            server=SimpleNamespace(pid=os.getpid(), send=lambda line: None, ask=ask, lines=[]),
            bots=SimpleNamespace(
                pid=os.getpid(), send=events.append, wait_line=lambda *_: True, lines=[], process=process
            ),
            bot_output=[json.dumps(bots(tps=0.0))],
            bot_reader=SimpleNamespace(join=lambda timeout: None),
            server_cores=CORES,
            start_seconds=1,
            directory="/nowhere",
            join_at=lambda *_, **__: None,
            wait_for_chunks=lambda *_: True,
            close=lambda: None,
        )
        args = Namespace(
            label="test", trial=True, java_args="", bot_cores=0, simulation_distance=6, view_distance=8,
            warm_up=0, set=[], env=[], mobs=False, join_rate=1, behaviour="walk", duration=1, keep=False,
            server="server",
        )  # fmt: skip
        with (
            tempfile.TemporaryDirectory() as directory,
            mock.patch.object(crowd, "RESULTS", Path(directory)),
            mock.patch.object(crowd, "Session", lambda *_: session),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            found = crowd.measure(args, Phynix(args), PLAYERS, GROUPS, 1)
        self.assertNotIn("error", found)
        self.assertEqual(crowd.worst_tps(found), 0)
        self.assertEqual(events, ["start", "tps 100000", "leave"])


if __name__ == "__main__":
    unittest.main()
