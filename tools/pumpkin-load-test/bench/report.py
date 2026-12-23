#!/usr/bin/env python3
"""Prints a markdown table of the results of one or more labels: report.py [LABEL ...]"""
import json
import statistics
import sys
from pathlib import Path

RESULTS = Path(__file__).resolve().parents[3] / "target/bench/results"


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
        "client_tps": min(bot["client_tps"] for bot in per_bot),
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


def main():
    rows = [row(result) for result in load(sys.argv[1:])]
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
