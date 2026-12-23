#!/usr/bin/env python3
"""What Live feels while Push Manager writes. Linux only, as root. Takes 15 minutes.

  load.py PROGRAM[:go] [FOLDER]   as measure.py, with the same second Push Manager

A second writer stands for a recording Set: 6 MB/s in small pieces, fsync once a second. For each
action of Push Manager: its longest write() and fsync(), and the most data that waited for the disk
(`Dirty`). A long write() is where Live would drop out. Also counts new XRUN lines in Live's own logs,
only by reading them: on a Push with a playing Set.
SCALE=0.1: smaller files. ROUNDS=3: each action so often, the longest counts.
"""
import glob
import os
import sys
import threading
import time

sys.dont_write_bytecode = True
from measure import MB, MUSIC, SCALE, Manager, Peak, count, show, size  # noqa: E402

ROUNDS = int(os.environ.get("ROUNDS", "3"))
RATE = 6 * MB
PIECE = 64 * 1024
LIMIT = 256 * MB  # then from the start again: the disk must not fill


class Writer(threading.Thread):
    """Like a recording: a piece every 10 ms, all of it on the disk once a second."""

    def __init__(self, path):
        super().__init__(daemon=True)
        self.path, self.done, self.error = path, threading.Event(), None
        self.reset()
        self.start()

    def reset(self):
        self.write, self.sync, self.bytes, self.since = 0, 0, 0, time.monotonic()

    def run(self):
        try:
            self.loop()
        except OSError as e:
            self.error = e

    def loop(self):
        piece = os.urandom(PIECE)
        f = os.open(self.path, os.O_CREAT | os.O_WRONLY, 0o600)
        next_piece = next_sync = time.monotonic()
        at = 0
        try:
            while not self.done.is_set():
                begin = time.monotonic()
                os.write(f, piece)
                now = time.monotonic()
                self.write, self.bytes, at = max(self.write, now - begin), self.bytes + PIECE, at + PIECE
                if at >= LIMIT:
                    at = os.lseek(f, 0, os.SEEK_SET)
                if now >= next_sync:
                    os.fsync(f)
                    self.sync = max(self.sync, time.monotonic() - now)
                    next_sync = now + 1
                # Late: catch up, as a recording does. Not more than 1 s
                next_piece = max(next_piece + PIECE / RATE, time.monotonic() - 1)
                time.sleep(max(0, next_piece - time.monotonic()))
        finally:
            os.close(f)

    def stop(self):
        self.done.set()
        self.join()


def dirty():
    """MB that wait for the disk."""
    with open("/proc/meminfo") as f:
        return sum(int(x.split()[1]) for x in f if x.startswith(("Dirty:", "Writeback:"))) / 1024


def xruns():
    n = 0
    for p in glob.glob("/data/.config/Ableton/Live */Log.txt"):
        with open(p, "rb") as f:
            n += sum(b"XRUN" in x for x in f)
    return n


def actions(m):
    """(what, prepare, do, clean up). Preparing does not count."""
    nothing = lambda: None
    many, folders = count(2000), count(4000)
    yield "nothing", nothing, lambda: time.sleep(max(3, 30 * SCALE)), nothing
    yield "%d MB up" % (size(512) // MB), nothing, lambda: m.upload(MUSIC, "up", size(512) // MB), lambda: m.delete("up")
    yield "%d MB down" % (size(512) // MB), lambda: m.file("down", size(512)), lambda: m.download("down"), lambda: m.delete("down")
    yield "copy of %d MB" % (size(2048) // MB), lambda: [m.file("big/%d" % i, size(2048) // 4) for i in range(4)], lambda: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big2"}), lambda: (m.delete("big"), m.delete("big2"))
    yield "ZIP of %d MB" % (size(500) // MB), lambda: [m.file("zip/%d" % i, size(500) // 10) for i in range(10)], lambda: m.download("zip"), lambda: m.delete("zip")
    yield "%d small files up" % many, nothing, lambda: [m.upload(MUSIC + "/many", "%d" % i, b"x" * 20000) for i in range(many)], lambda: m.delete("many")
    yield "delete of %d folders" % folders, lambda: [m.file("tree/%d/%d/f" % (i % 60, i), 100) for i in range(folders)], lambda: m.delete("tree"), nothing


def calm():
    """What was prepared must be on the disk before the next action."""
    os.sync()
    time.sleep(1)


def main(program, where="/data"):
    before = xruns()
    with Manager(program, where) as m:
        for what, prepare, do, clean in actions(m):
            longest = sync = most = took = 0
            for _ in range(ROUNDS):
                prepare()
                calm()
                writer = Writer(m.folder + "/recording")
                try:
                    time.sleep(1)
                    writer.reset()
                    peak, begin = Peak(dirty, 0.05), time.monotonic()
                    do()
                    took = max(took, time.monotonic() - begin)
                    time.sleep(2)  # the disk is still busy with it
                    most = max(most, peak.stop())
                finally:
                    writer.stop()
                if writer.error:
                    sys.exit("the second writer: %s" % writer.error)
                longest, sync = max(longest, writer.write), max(sync, writer.sync)
                clean()
            show(what, took * 1000, "ms")
            show("   longest write() of the second writer", longest * 1000, "ms")
            show("   longest fsync() of it", sync * 1000, "ms")
            show("   most data that waited for the disk", most, "MB")
    show("new XRUN lines in Live's logs", xruns() - before, "")


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    main(*sys.argv[1:])
