#!/usr/bin/env python3
"""Prints markdown tables of the results of one or more labels: report.py [--groups] [LABEL ...]

With --groups, also every group of players of every crowd run.
"""
import json
import statistics
import sys

from harness import RESULTS


def load(labels):
    for path in sorted(RESULTS.glob("*.json")):
        result = json.loads(path.read_text())
        if not labels or result["label"] in labels:
            yield result


def mean(values):
    values = [value for value in values if value is not None]
    return statistics.mean(values) if values else float("nan")


def row(result):
    name = (result["scenario"], result["label"], result["run"])
    if "error" in result:
        return name, None
    bots, cores = result["bots"], result["cores"]
    per_bot = bots["per_bot"]
    # In the lag scenario bot 0 stands at the load; the others are what counts.
    others = per_bot[1:] if result["scenario"].startswith("lag") else per_bot
    mspt = [tick for tick in result["mspt"] if tick and "avg" in tick]
    return name, {
        "tps_min": min(bot["tps"] for bot in others),
        "tps_mean": mean(bot["tps"] for bot in others),
        "tps_lag": per_bot[0]["tps"] if others is not per_bot else None,
        "server_tps": result.get("game_time_tps"),
        "lat_p50": mean(bot["tick_latency_ms"]["p50"] for bot in others),
        "lat_p95": mean(bot["tick_latency_ms"]["p95"] for bot in others),
        "lat_max": max(bot["tick_latency_ms"]["max"] for bot in others),
        "interval_p95": mean(bot["tick_interval_ms"]["p95"] for bot in others),
        "mspt": mean(tick["avg"] for tick in mspt),
        "mspt_p95": mean(tick["p95"] for tick in mspt),
        "mspt_p99": max((tick["p99"] for tick in mspt), default=float("nan")),
        "server_cores": cores["server"],
        "bot_cores": cores["bots"],
        "other_cores": cores["other"],
        "client_tps": min((bot["client_tps"] for bot in per_bot if bot["client_tps"]), default=None),
        "rss": result["memory"]["rss_mb"],
        "entities": int(result["entities"]) if result.get("entities") else None,
        "load": int(result.get("load", {}).get("entities") or 0) or None,
        "region": max((region[1] for region in result.get("regions", [])), default=None),
        "missing": result.get("chunks_missing"),
        "lost": bots["disconnected"],
    }


COLUMNS = [
    ("tps_mean", "TPS mean", ".1f"),
    ("tps_min", "TPS worst bot", ".1f"),
    ("tps_lag", "TPS lag bot", ".1f"),
    ("server_tps", "Server TPS", ".1f"),
    ("mspt", "MSPT avg", ".1f"),
    ("mspt_p95", "MSPT P95", ".1f"),
    ("mspt_p99", "MSPT P99 max", ".1f"),
    ("lat_p50", "Latency P50 ms", ".0f"),
    ("lat_p95", "Latency P95 ms", ".0f"),
    ("lat_max", "Latency max ms", ".0f"),
    ("server_cores", "Server cores", ".2f"),
    ("bot_cores", "Bot cores", ".2f"),
    ("other_cores", "Other cores", ".2f"),
    ("client_tps", "Bot client TPS min", ".1f"),
    ("rss", "RSS MB", ".0f"),
    ("entities", "Entities", ".0f"),
    ("load", "Load entities", ".0f"),
    ("region", "Slowest region ms", ".1f"),
    ("missing", "Missing chunks", ".0f"),
    ("lost", "Lost bots", ".0f"),
]


def cells(values):
    return " | ".join(
        "-" if values[key] is None else format(values[key], spec) for key, _, spec in COLUMNS
    )


# --- crowds ---------------------------------------------------------------------------------


def median(values):
    values = [value for value in values if value is not None]
    return statistics.median(values) if values else None


def crowd_row(result):
    bots, cores, ticking = result["bots"], result["cores"], result["ticking"] or {}
    kinds = {kind: sum(threads) for kind, threads in cores["server_kinds"].items()}
    ticks = sum(kinds.get(kind, 0) for kind in result["tick_kinds"])
    network, chunks = kinds.get("network", 0), kinds.get("chunks", 0)
    groups = result["per_group"]
    own = [group["region"]["tps"] if "region" in group else group["clock_tps"] for group in groups]
    playing = [group["players"] - group["lost"] for group in groups]
    pairs = sum(players * (players - 1) for players in playing)
    server_groups = [group["region"] for group in groups if "region" in group]
    whole_server = median(tick.get("avg") for tick in result["mspt"] if tick)
    return {
        "tps": median(group["tps"] for group in groups),
        "tps_worst": min(group["tps"] for group in groups),
        "own": median(own),
        "own_worst": min(own),
        "p50": bots["tick_interval_ms"]["p50"],
        "p95": bots["tick_interval_ms"]["p95"],
        "p99": bots["tick_interval_ms"]["p99"],
        "work": median(region["mspt"] for region in server_groups) if server_groups else whole_server,
        "work_worst": max((region["mspt"] for region in server_groups), default=None),
        "busy": ticking.get("busy_threads"),
        "threads": ticking.get("threads"),
        "cores": cores["server"],
        "ticks": ticks,
        "network": network,
        "chunk_cores": chunks,
        "rest": cores["server"] - ticks - network - chunks,
        "bots": cores["bots"],
        "other": cores["other"] + cores["steal"],
        "memory": result["memory"]["rss_mb"],
        "heap": result["heap_mb"],
        "bytes": bots["received_bytes_per_second"] / 1e6,
        "packets": bots["received_packets_per_second"] / 1000,
        "updates": bots["received_moves_per_second"] / pairs if pairs else None,
        "chunks": ticking.get("ticking_chunks"),
        "join": bots["join_seconds"],
        "lost": bots["disconnected"],
    }


def pair(left, right, spec):
    return f"{number(left, spec)} / {number(right, spec)}"


def number(value, spec):
    return "-" if value is None else format(value, spec)


CROWD_COLUMNS = {
    "TPS of the players, median / worst group": lambda row: pair(row["tps"], row["tps_worst"], ".1f"),
    "TPS the server counts": lambda row: pair(row["own"], row["own_worst"], ".1f"),
    "Tick to tick, P50 / P95 / P99": lambda row: f"{row['p50']:.0f} / {row['p95']:.0f} / {row['p99']:.0f} ms",
    "Work per tick, median / worst region": lambda row: pair(row["work"], row["work_worst"], ".1f") + " ms",
    "Busy tick threads": lambda row: f"{number(row['busy'], '.2f')} of {row['threads'] or '-'}",
    "Server cores": lambda row: f"{row['cores']:.2f}",
    "Ticks / network / chunks / rest": lambda row: " / ".join(
        f"{row[kind]:.2f}" for kind in ("ticks", "network", "chunk_cores", "rest")
    ),
    "Memory": lambda row: f"{row['memory'] / 1024:.1f} GB"
    + (f" ({row['heap'] / 1024:.1f} GB used)" if row["heap"] else ""),
    "Sent to the players": lambda row: f"{row['bytes']:.2f} MB/s, {row['packets']:.0f}k packets/s",
    "Updates of every neighbour": lambda row: number(row["updates"], ".1f") + "/s",
    "Ticking chunks": lambda row: number(row["chunks"], ".0f"),
    "Joined in": lambda row: f"{row['join']:.0f} s",
    "Lost": lambda row: f"{row['lost']:.0f}",
    "Bot cores": lambda row: f"{row['bots']:.2f}",
    "Other cores": lambda row: f"{row['other']:.2f}",
}


def crowd_table(results):
    runs, failed = {}, []
    for result in results:
        key = (result["label"], result["server"], result["players"], result["groups"])
        if "error" in result:
            failed.append((key, result["run"], result["error"]))
        else:
            runs.setdefault(key, []).append(result)
    print("| Label | Server | Players | Groups | Runs | " + " | ".join(CROWD_COLUMNS) + " | Limited by |")
    print("|---" * (len(CROWD_COLUMNS) + 6) + "|")
    for (label, server, players, groups), same in sorted(runs.items()):
        rows = [crowd_row(result) for result in same]
        average = {key: median(row[key] for row in rows) for key in rows[0]}
        found = sorted({limit for result in same for limit in result["limits"]})
        trial = " (trial)" if any(result["trial"] for result in same) else ""
        cells = [label + trial, server, players, groups, len(rows)]
        cells += [column(average) for column in CROWD_COLUMNS.values()]
        print("| " + " | ".join(map(str, [*cells, ", ".join(found) or "-"])) + " |")
    for (label, server, players, groups), run, error in failed:
        print(f"\n{label}, {players} players in {groups} groups on {server}, run {run} failed: {error}")


def group_table(result):
    scene = f"{result['players']} players in {result['groups']} groups on {result['server']}"
    print(f"\n{result['label']}, {scene}, run {result['run']}:\n")
    print("| Group at | Players | TPS | P50 | P95 | P99 | TPS of the region | Work per tick | Load | Chunks | Entities |")
    print("|---" * 11 + "|")
    for group in sorted(result["per_group"], key=lambda group: group["tps"]):
        region = group.get("region", {})
        cells = [f"{group['at'][0]}, {group['at'][1]}", group["players"] - group["lost"]]
        cells += [number(group.get(key), spec) for key, spec in (("tps", ".1f"), ("p50", ".0f"), ("p95", ".0f"), ("p99", ".0f"))]
        cells += [number(region.get(key), spec) for key, spec in (("tps", ".1f"), ("mspt", ".1f"), ("utilisation", ".0f"))]
        cells += [region.get("chunks", "-"), region.get("entities", "-")]
        print("| " + " | ".join(map(str, cells)) + " |")


def main():
    labels = [argument for argument in sys.argv[1:] if argument != "--groups"]
    results = list(load(labels))
    crowds = [result for result in results if result["scenario"] == "crowd"]
    if crowds:
        crowd_table(crowds)
        if "--groups" in sys.argv:
            for result in crowds:
                if "error" not in result:
                    group_table(result)
    if len(crowds) < len(results):
        scenario_table(result for result in results if result["scenario"] != "crowd")


def scenario_table(results):
    rows = [row(result) for result in results]
    print("| Scenario | Label | Run | " + " | ".join(title for _, title, _ in COLUMNS) + " |")
    print("|---" * (len(COLUMNS) + 3) + "|")
    groups = {}
    for (scenario, label, run), values in sorted(rows, key=lambda item: item[0]):
        if values is None:
            print(f"| {scenario} | {label} | {run} | failed |")
            continue
        groups.setdefault((scenario, label), []).append(values)
        print(f"| {scenario} | {label} | {run} | {cells(values)} |")
    for (scenario, label), runs in groups.items():
        average = {
            key: None if all(run[key] is None for run in runs) else mean(run[key] for run in runs)
            for key, _, _ in COLUMNS
        }
        print(f"| **{scenario}** | **{label}** | mean of {len(runs)} | {cells(average)} |")


if __name__ == "__main__":
    main()
