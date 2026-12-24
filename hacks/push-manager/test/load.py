#!/usr/bin/env python3
"""What Live feels while Push Manager writes. Linux only, as root. Takes 40 minutes a program.

  load.py [OPTIONS] OLD[:go] [NEW[:go]]   as measure.py, with the same second Push Manager
    --folder F        where the test files go, default /data
    --nobody-plays    Live runs, and we cannot ask it: you say that no Set plays or records
    --test-set-plays  a Set made for this test plays and records: look for dropouts. Never with a real Set

A second writer stands for a recording Set: 6 MB/s in small pieces, fsync once a second. For each
action of Push Manager: its longest write() and fsync(), and the most data that waited for the disk
(`Dirty`). A long write() is where Live would drop out. Also counts new XRUN lines in Live's own logs,
only by reading them.
ROUNDS (default 5): each action so often, in alternating order (old new, new old), each with a new
start. Shown as in measure.py, with the same exit codes. SCALE=0.1: smaller files, only to try this script.
"""
import glob
import os
import sys
import threading
import time

sys.dont_write_bytecode = True
from measure import MB, MUSIC, ROUNDS, SCALE, Manager, Peak, Watch, count, leftovers, options, plugins_possible, room, rounds, size, start, table  # noqa: E402

RATE = 6 * MB
PIECE = 64 * 1024
OTHERS = 16 * MB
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


def form(m, names, body):
    """One upload with many files."""
    parts = b"".join(b'--loadload\r\nContent-Disposition: form-data; name="file"; filename="%s"\r\n\r\n%s\r\n' % (n.encode(), body) for n in names)
    m.ask("/api/upload?overwrite=true&path=" + MUSIC, "POST", [parts + b"--loadload--\r\n"], {"Content-Type": "multipart/form-data; boundary=loadload"})


def others(m):
    """Data of another program that nobody syncs. An action must not write it out and hold everybody with it."""
    with open(m.folder + "/others", "wb") as f:
        f.write(os.urandom(OTHERS))


def replace(m, names):
    form(m, names, b"b" * 20000)
    for n in names:
        with open(m.music + "/" + n, "rb") as f:
            if f.read() != b"b" * 20000:
                sys.exit("%s is not the new file" % n)


def actions(m):
    """(what, prepare, do). Preparing does not count. With "others" in its name: they write just before it."""
    nothing = lambda: None
    many, folders = count(2000), count(4000)
    yield "nothing", nothing, lambda: time.sleep(max(3, 30 * SCALE))
    yield "%d MB up" % (size(512) // MB), nothing, lambda: m.upload(MUSIC, "up", size(512) // MB)
    yield "%d MB down" % (size(512) // MB), lambda: m.file("down", size(512)), lambda: m.download("down")
    yield "copy of %d MB" % (size(2048) // MB), lambda: [m.file("big/%d" % i, size(2048) // 4) for i in range(4)], lambda: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big2"})
    yield "copy of %d MB while 16 MB of others wait" % (size(2048) // MB), lambda: [m.file("big/%d" % i, size(2048) // 4) for i in range(4)], lambda: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big2"})
    names = ["r%d" % i for i in range(100)]
    yield "one upload that replaces 100 files, others wait", lambda: form(m, names, b"a" * 20000), lambda: replace(m, names)
    yield "ZIP of %d MB" % (size(500) // MB), lambda: [m.file("zip/%d" % i, size(500) // 10) for i in range(10)], lambda: m.download("zip")
    yield "%d small files up" % many, nothing, lambda: [m.upload(MUSIC + "/many", "%d" % i, b"x" * 20000) for i in range(many)]
    yield "delete of %d folders" % folders, lambda: [m.file("tree/%d/%d/f" % (i % 60, i), 100) for i in range(folders)], lambda: m.delete("tree")
    yield "install of a plugin of %d MB" % (size(250) // MB), lambda: m.recipe(size(250) // MB), lambda: m.install()
    yield "%d MB up to the page of plugins" % (size(500) // MB), lambda: m.ready(), lambda: m.add(size(500) // MB)
    yield "racks for %d plugins" % count(600), lambda: m.plugins(count(600)), lambda: m.racks("pluginracks", {"enabled": True})


def one(program, where, number):
    before = xruns()
    with Manager(program, where) as m:
        what, prepare, do = list(actions(m))[number]
        prepare()  # large files are on the disk after it, small ones are nothing
        writer = Writer(m.folder + "/recording")
        try:
            time.sleep(2)
            if "others" in what:
                others(m)
            writer.reset()
            peak, begin = Peak(dirty, 0.05), time.monotonic()
            do()
            took = time.monotonic() - begin
            time.sleep(2)  # the disk is still busy with it
            most = peak.stop()
        finally:
            writer.stop()
        if writer.error:
            sys.exit("the second writer: %s" % writer.error)
        return {what + ", ms": took * 1000, "   longest write() of the second writer, ms": writer.write * 1000, "   longest fsync() of it, ms": writer.sync * 1000,
                "   most data that waited for the disk, MB": most, "   new XRUN lines in Live's logs": xruns() - before}


def main():
    o = options(__doc__, [("--test-set-plays", {"action": "store_true"})])
    if len(o.programs) > 2:
        sys.exit(__doc__)
    plugins_possible()
    room(o.folder, 3072 + 1024 + 2 * size(2048) // MB + LIMIT // MB + 40)
    leftovers(o.folder)
    if not o.test_set_plays:
        Watch(o.nobody_plays)
    print("%-52s %s" % ("%d rounds: middle (smallest to largest)" % ROUNDS, "".join("%-34s" % ("  " + x[-30:]) for x in o.programs)), flush=True)
    for number in range(len(list(actions(None)))):
        table(lambda: rounds(o.programs, lambda p: one(p, o.folder, number)))
    return len(o.programs) == 2


if __name__ == "__main__":
    start(main)
