"""Child processes whose output is kept and can be waited for."""

import ctypes
import re
import signal
import subprocess
import threading
import time

ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|\r")
LIBC = ctypes.CDLL(None)


def die_with_parent():
    PR_SET_PDEATHSIG = 1
    LIBC.prctl(PR_SET_PDEATHSIG, signal.SIGKILL)


class Process:
    def __init__(self, command, log_path, **options):
        self.lines = []
        self.changed = threading.Condition()
        self.process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            errors="replace",
            bufsize=1,
            preexec_fn=die_with_parent,
            **options,
        )
        self.writing = threading.Lock()
        self.reader = threading.Thread(target=self._read, args=(log_path,), daemon=True)
        self.reader.start()

    def _read(self, log_path):
        with open(log_path, "a") as log:
            for line in self.process.stdout:
                line = ANSI.sub("", line.rstrip("\n"))
                self.received(line)
                log.write(line + "\n")
                log.flush()
        with self.changed:
            self.changed.notify_all()

    def received(self, line):
        with self.changed:
            self.lines.append(line)
            self.changed.notify_all()

    def running(self):
        return self.process.poll() is None

    def send(self, line):
        with self.writing:
            self.process.stdin.write(line + "\n")
            self.process.stdin.flush()

    def wait_until(self, find, seconds):
        """The first true value of `find`, asked again after each line. The last value on timeout."""
        deadline = time.monotonic() + seconds
        with self.changed:
            while True:
                left = deadline - time.monotonic()
                if (found := find()) or left <= 0 or not self.reader.is_alive():
                    return found
                self.changed.wait(min(left, 0.5))

    def wait_line(self, pattern, seconds, since=0):
        """The match of the first such line from index `since` on, None on timeout or exit."""
        regex, position = re.compile(pattern), since

        def find():
            nonlocal position
            while position < len(self.lines):
                position += 1
                if match := regex.search(self.lines[position - 1]):
                    return match
            return None

        return self.wait_until(find, seconds)

    def kill(self):
        if self.running():
            self.process.kill()
        self.process.wait()
        self.reader.join(5)
