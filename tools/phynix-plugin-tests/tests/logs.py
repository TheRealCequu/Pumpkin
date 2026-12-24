"""What Java writes into its log is in the log of the server, once and with its level."""

import re

from testing import test

# How a plugin writes it, the level, and the line without the word at its end.
LINES = {
    "java.util.logging with arguments": ("INFO", "[Probe] jul with arguments"),
    "java.util.logging without arguments": ("INFO", "[Probe] braces {} {0}"),
    "a warning": ("WARN", "[Probe] jul warning"),
    "an error": ("ERROR", "[Probe] jul severe"),
    "slf4j of the plugin": ("INFO", "[Probe] slf4j plugin"),
    "slf4j of another name": ("WARN", "[Other] slf4j other"),
    "log4j": ("ERROR", "[some.package.Class] log4j"),
    "Bukkit.getLogger()": ("INFO", "bukkit"),
    "the console as a sender": ("INFO", "console sender"),
    "System.out": ("INFO", "[Probe] [STDOUT] out"),
    "System.err": ("ERROR", "[Probe] [STDERR] err"),
}
LEVEL = re.compile(r"\b(INFO|WARN|ERROR|DEBUG)\b[\]:]* ")


def entry(line):
    """Level and text of a line of the console, or of the log file."""
    level = LEVEL.search(line)
    return (level[1], line[level.end():].strip()) if level else ("none", line)


@test(broken={"the log has another word": "java.util.logging with arguments"})
def log_lines(t):
    word = f"word{t.number}"
    since = t.server.mark()
    t.server.probe(f"log {'other' if t.broken_by('the log has another word') else word}")
    t.console("list")
    said = [entry(line) for line in t.server.said(since) if line.endswith(" " + word)]
    for way, (level, text) in LINES.items():
        t.equal(way, [(level, f"{text} {word}")], [line for line in said if line[1].startswith(text)])
    t.equal("nothing else", len(LINES), len(said))
    file = (t.server.directory / "logs/latest.log").read_text()
    t.equal("the file has the same lines", said, [entry(line) for line in file.split("\n") if line.endswith(" " + word)])


@test(broken={"there is no exception": "the whole stack"})
def log_stack(t):
    word = f"word{t.number}"
    since = t.server.mark()
    if not t.broken_by("there is no exception"):
        t.server.probe(f"log-stack {word}")
    t.console("list")
    for name, lines in {
        "the console": t.server.said(since),
        "the file": (t.server.directory / "logs/latest.log").read_text().split("\n"),
    }.items():
        start = next((index for index, line in enumerate(lines) if line.endswith(f"[Probe] stack {word}")), len(lines))
        stack = "\n".join(lines[start:start + 60])
        step = "the whole stack" if name == "the console" else f"the whole stack in {name}"
        t.like(step, r"(?s)RuntimeException: outer\n\s+at .*phynix\.probe.*Caused by: .*IllegalStateException: the cause", stack)
        if not t.server.is_paper:
            t.equal(f"no line of {name} can be forged", [], [line for line in lines if line.startswith("[INFO] forged")])


@test(alone=True, broken={"nobody logs": "every line at the stop"})
def log_at_stop(t):
    lines = 0 if t.broken_by("nobody logs") else 500
    t.server.probe(f"log-at-stop {lines}")
    t.server.stop()
    said = [int(found[1]) for line in t.server.said(0) if (found := re.search(r"\[Probe\] last words (\d+)$", line))]
    t.equal("every line at the stop", list(range(1, 501)), said)
