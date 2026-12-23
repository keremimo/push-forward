#!/usr/bin/env python3
"""What Push Manager costs: memory, processor, time. Linux only, as root.

  measure.py [OPTIONS] OLD[:go] [NEW[:go]]   compares two programs. :go: with a file go-parts that says "all"
    --folder F      where the test files go, default /data
    --only TEXT     only lines with this text in their name
    --nobody-plays  Live runs, and we cannot ask it: you say that no Set plays or records

Each line gets a new start of each program, ROUNDS times (default 3), in alternating order: old new,
new old, old new. Shown: the middle, and from the smallest to the largest. WORSE only if the smallest
of NEW is above the largest of OLD. Takes about 1 hour for two programs.

The programs run beside the installed one, on their own ports. They see other disks: /data and
/run/media are a new folder in F, /dev/snd is empty, /tmp is a new one of the same kind. So they touch
no file of Live, of the hook or of the installed one, and the folder is removed at the end. We write
at most 200 MB/s. (A copy by the program itself is as fast as the program is: that is measured.)
REST=s after each line (60), IDLE=s for the idle line (600), SCALE=0.1 (1: the sizes of the plan):
shorter, to try this script. Such numbers are good for nothing else.
"""
import argparse
import contextlib
import ctypes
import http.client
import json
import mmap
import os
import shutil
import signal
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

TICK = os.sysconf("SC_CLK_TCK")
REST = float(os.environ.get("REST", "60"))
IDLE = float(os.environ.get("IDLE", "600"))
ROUNDS = int(os.environ.get("ROUNDS", "3"))
SCALE = float(os.environ.get("SCALE", "1"))
MB = 1 << 20
SPEED = 200 * MB  # a second: more could make Live wait
MUSIC = "/data/Music"  # as the program sees it
FRAME = 327680


def size(mb):
    return max(1, int(mb * SCALE)) * MB


def count(n):
    return max(20, int(n * SCALE))


def mb_free(where):
    s = os.statvfs(where)
    return s.f_bavail * s.f_frsize // MB


def live_runs():
    for pid in filter(str.isdigit, os.listdir("/proc")):
        with contextlib.suppress(OSError):
            with open("/proc/%s/cmdline" % pid, "rb") as f:
                if f.read().startswith((b"/opt/push3/Live", b"/opt/push3/Push3")):
                    return True
    return False


def nobody_plays(sure):
    """Ends the script if a Set plays or records (recording is playing too). The installed Push Manager knows."""
    if not live_runs():
        return
    answer = {}
    with contextlib.suppress(OSError, ValueError, http.client.HTTPException):
        c = http.client.HTTPConnection("127.0.0.1", 7701, timeout=5)
        c.request("GET", "/api/live/playing")
        answer = json.loads(c.getresponse().read())
    if answer.get("playing") is True:
        sys.exit("Live plays or records. Stop it first.")
    if answer.get("playing") is not False and not sure:
        sys.exit("Live runs, and does not say if it plays. If it does not: --nobody-plays")


def own_disks(folder):
    """In the child, before the program: a view of the disks that only it has."""
    libc = ctypes.CDLL(None, use_errno=True)

    def call(what, *a):
        if what(*a):
            raise OSError(ctypes.get_errno(), "no disks of its own: " + os.strerror(ctypes.get_errno()))

    def mount(a, b, kind, flags, data=None):
        call(libc.mount, a.encode(), b.encode(), kind, ctypes.c_ulong(flags), data)
    bind, private, all = 4096, 1 << 18, 16384
    libc.prctl(1, signal.SIGKILL)  # ends with us, also after kill -9
    call(libc.unshare, 0x20000)  # CLONE_NEWNS
    mount("none", "/", None, private | all)
    kind = ""
    for line in open("/proc/mounts"):
        if line.split()[1] == "/tmp":
            kind = line.split()[2]
    if kind == "tmpfs":
        mount("tmpfs", "/tmp", b"tmpfs", 0, b"mode=1777")
    else:
        mount(folder + "/tmp", "/tmp", None, bind)
    if os.path.isdir("/dev/snd"):
        mount("tmpfs", "/dev/snd", b"tmpfs", 0, b"size=4k")
    if not os.path.isdir("/run/media"):  # no drive since the start: a /run of our own
        mount("tmpfs", "/run", b"tmpfs", 0, b"size=1m")
        os.mkdir("/run/media")
    mount(folder + "/media", "/run/media", None, bind)
    mount(folder + "/data", "/data", None, bind)  # last: folder can be below /data


class Manager:
    """A second Push Manager. with Manager(program, folder) as m"""

    def __init__(self, program, where="/data"):
        self.go = program.endswith(":go")
        self.program = os.path.abspath(program[:-3] if self.go else program)
        self.where, self.process, self.log = where, None, None

    def __enter__(self):
        if sys.platform != "linux" or os.getuid():
            sys.exit("only on Linux, as root")
        if not os.access(self.program, os.X_OK):
            sys.exit("no program: " + self.program)
        for sig in signal.SIGTERM, signal.SIGHUP:  # so that the folder goes too
            signal.signal(sig, lambda *_: sys.exit(1))
        self.folder = tempfile.mkdtemp(prefix="push-manager-measure-", dir=self.where)
        try:
            self.start()
        except BaseException:
            self.__exit__()
            raise
        return self

    def start(self):
        for d in "tmp", "media", "data/Music", "data/push-hack/hacks/push-manager", "data/push-hack/hacks/push-display":
            os.makedirs(self.folder + "/" + d)
        os.chmod(self.folder + "/tmp", 0o1777)
        self.music = self.folder + "/data/Music"
        ours = self.folder + "/data/push-hack/hacks/push-manager"
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        with open(ours + "/hack.json", "w") as f:
            json.dump({"id": "push-manager", "name": "Measured", "port": self.port, "allowed_roots": [MUSIC, "/run/media"],
                       "settings": {"max_upload_size_mb": 1024}}, f)
        if self.go:
            with open(ours + "/go-parts", "w") as f:
                f.write("all\n")
        self.draw(0)
        # An own copy: Pss would share the pages of a file with the installed one, and look too small.
        # Our /data can hide it: opened here, started by its number
        shutil.copyfile(self.program, self.folder + "/program")
        os.chmod(self.folder + "/program", 0o755)
        program = os.open(self.folder + "/program", os.O_RDONLY)
        self.log = open(self.folder + "/log", "w+")
        begin = time.monotonic()
        try:
            self.process = subprocess.Popen(
                [self.program, "-config", "/data/push-hack/hacks/push-manager/hack.json"], executable="/proc/self/fd/%d" % program, pass_fds=[program],
                cwd="/", stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=lambda: own_disks(self.folder))
        except subprocess.SubprocessError:
            sys.exit("cannot give it disks of its own, so it does not start (a container needs SYS_ADMIN)")
        finally:
            os.close(program)
        while True:
            with contextlib.suppress(OSError):
                self.ask("/api/roots")
                break
            if self.process.poll() is not None or time.monotonic() - begin > 60:
                self.log.seek(0)
                sys.exit("does not answer:\n" + self.log.read())
            time.sleep(0.002)
        self.first = time.monotonic() - begin
        until = time.monotonic() + 15  # Go answers before the Rust part is there
        while "starting" in self.parts().values() and time.monotonic() < until:
            time.sleep(0.05)

    def parts(self):
        return json.loads(self.ask("/api/status")[1]).get("parts") or {}

    def __exit__(self, *_):
        if self.process:
            all = self.pids()
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(10)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait()
            end = time.monotonic() + 3  # the Rust part may write for 1 s more
            while any(os.path.exists("/proc/%d" % p) for p in all) and time.monotonic() < end:
                time.sleep(0.05)
        if self.log:
            self.log.close()
        shutil.rmtree(self.folder)

    def draw(self, n):
        """The hook's file with the picture of the screen, made up: a part changes."""
        path = self.folder + "/data/push-hack/hacks/push-display/mirror"
        if not n:
            with open(path, "wb") as f:
                f.write(struct.pack("<IIII", 0x4D495252, 1, 2, 0) + bytes(range(256)) * (FRAME // 256))
        with open(path, "r+b") as f, mmap.mmap(f.fileno(), 0) as m:
            m[8:12] = struct.pack("<I", 2 * n + 1)
            m[16 + 40 * 2048:16 + 60 * 2048] = os.urandom(2048) * 20
            m[8:12] = struct.pack("<I", 2 * n + 2)

    # -- requests --

    def ask(self, path, method="GET", body=None, headers=None, good=(200,)):
        """Answer as (bytes read, last piece). body: bytes, or a list of pieces."""
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=600)
        try:
            c.putrequest(method, path)
            for k, v in (headers or {}).items():
                c.putheader(k, v)
            pieces = [body] if isinstance(body, bytes) else body or []
            if body is not None:
                c.putheader("Content-Length", str(sum(map(len, pieces))))
            c.endheaders()
            pace = Pace()
            for p in pieces:
                c.send(p)
                pace.wait(len(p))
            r = c.getresponse()
            n, last, room = 0, b"", bytearray(MB)
            while True:
                got = r.readinto(room)
                if not got:
                    break
                n, last = n + got, bytes(room[:got]) if got < 65536 else b""
            if r.status not in good:
                sys.exit("%s %s: %d %s" % (method, path, r.status, last[:300]))
            return n, last
        finally:
            c.close()

    def json(self, path, body):
        self.ask("/api/" + path, "POST", json.dumps(body).encode(), {"Content-Type": "application/json"})

    def upload(self, folder, name, mb):
        """mb: bytes, or a number of MB."""
        piece = os.urandom(MB)
        data = [mb] if isinstance(mb, bytes) else [piece] * mb
        head = b'--b\r\nContent-Disposition: form-data; name="file"; filename="%s"\r\n\r\n' % name.encode()
        self.ask("/api/upload?path=" + urllib.parse.quote(folder), "POST", [head, *data, b"\r\n--b--\r\n"], {"Content-Type": "multipart/form-data; boundary=b"})

    def download(self, name):
        return self.ask("/api/download?path=" + urllib.parse.quote(MUSIC + "/" + name))[0]

    def delete(self, name):
        self.ask("/api/delete?recursive=true&path=" + urllib.parse.quote(MUSIC + "/" + name), "DELETE")

    # -- files, made here and not by the program --

    def file(self, name, bytes_):
        """Large ones: in steps, on the disk when we are done, and not in memory."""
        path = self.music + "/" + name
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            piece, pace = os.urandom(min(MB, bytes_) or 1), Pace()
            for n in range(bytes_ // len(piece)):
                f.write(piece)
                if n % 16 == 15:
                    f.flush()
                    os.fdatasync(f.fileno())
                pace.wait(len(piece))
            if bytes_ >= MB:  # never sync(): that would write what Live has waiting too
                f.flush()
                os.fdatasync(f.fileno())
                os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)

    # -- costs --

    def pids(self):
        """The program and all below it."""
        below = {}
        for pid in filter(str.isdigit, os.listdir("/proc")):
            with contextlib.suppress(OSError):
                with open("/proc/%s/stat" % pid) as f:
                    below.setdefault(int(f.read().rpartition(")")[2].split()[1]), []).append(int(pid))
        out = [self.process.pid]
        for pid in out:
            out += below.get(pid, [])
        return out

    def each(self, read):
        """read(pid) of all. One that has just ended is left out, any other error ends us: no false 0."""
        out = []
        for pid in self.pids():
            try:
                out.append(read(pid))
            except (OSError, IndexError, ValueError, StopIteration) as e:
                time.sleep(0.01)
                if pid == self.process.pid or os.path.exists("/proc/%d" % pid):
                    sys.exit("cannot measure process %d: %r" % (pid, e))
        return out

    def memory(self):
        """Pss of all in MB: what the kernel can drop and share does not count twice."""
        def read(pid):
            with open("/proc/%d/smaps_rollup" % pid) as f:
                return next(int(x.split()[1]) for x in f if x.startswith("Pss:"))
        return sum(self.each(read)) / 1024

    def used(self):
        """Processor time in ms, with children that have ended."""
        def read(pid):
            with open("/proc/%d/stat" % pid) as f:
                return sum(map(int, f.read().rpartition(")")[2].split()[11:15]))
        return sum(self.each(read)) * 1000 / TICK

    def wakes(self):
        """How often a thread went to sleep: (Go, the Rust part)."""
        def read(pid):
            n = 0
            for t in os.listdir("/proc/%d/task" % pid):
                with contextlib.suppress(FileNotFoundError):
                    with open("/proc/%d/task/%s/status" % (pid, t)) as f:
                        n += next(int(x.split()[1]) for x in f if x.startswith("voluntary_ctxt"))
            return n if pid == self.process.pid else 0, n if pid != self.process.pid else 0
        return tuple(map(sum, zip(*self.each(read))))


class Pace:
    """At most SPEED."""

    def __init__(self):
        self.begin, self.n = time.monotonic(), 0

    def wait(self, n):
        self.n += n
        if self.n > 4 * MB:
            time.sleep(max(0, self.begin + self.n / SPEED - time.monotonic()))


class Peak(threading.Thread):
    """Highest value of look(), asked every `gap` s."""

    def __init__(self, look, gap=0.1):
        super().__init__(daemon=True)
        self.look, self.gap, self.top, self.done, self.error = look, gap, look(), threading.Event(), None
        self.start()

    def run(self):
        try:
            while not self.done.wait(self.gap):
                self.top = max(self.top, self.look())
        except SystemExit as e:
            self.error = e

    def stop(self):
        self.done.set()
        self.join()
        if self.error:
            raise self.error
        return self.top


def lines(m):
    """(what, how to prepare, what to do): the lines of the plan. m None: only the names."""
    def many(n, f):
        return "%d times" % n, lambda: [f(i) for i in range(n)]

    def page(_):  # what the page asks when it opens
        for p in "/", "/app.css", "/app.js", "/api/roots", "/api/list?path=" + MUSIC + "/small", "/api/stats", "/api/status", "/api/display/status", "/api/ui/tabs", "/api/hacks/installed", "/api/live/script", "/api/update/status", "/api/safestart":
            m.ask(p)

    def viewer():
        end, n, since = time.monotonic() + max(3, 60 * SCALE), 1, 0
        while time.monotonic() < end:
            m.draw(n)
            m.ask("/api/display/mirror/frame?since=%d" % since, good=(200, 204))
            since, n = 2 * n + 2, n + 1
            time.sleep(0.016)

    def small():
        for i in range(10):
            m.file("small/%d.wav" % i, 10)

    def line(what, prepare, times):
        return "%s, %s" % (what, times[0]), prepare, times[1]
    nothing = lambda: None
    yield line("/api/stats", nothing, many(count(100), lambda i: m.ask("/api/stats")))
    yield line("list of 1,000 files", lambda: [m.file("list/%04d.wav" % i, 10) for i in range(1000)], many(count(100), lambda i: m.ask("/api/list?path=" + MUSIC + "/list")))
    yield line("roots", nothing, many(count(1000), lambda i: m.ask("/api/roots")))
    yield line("a small folder", small, many(count(1000), lambda i: m.ask("/api/list?path=" + MUSIC + "/small")))
    yield line("the page opened", small, many(count(100), page))
    yield "%d MB up" % (size(512) // MB), nothing, lambda: m.upload(MUSIC, "up", size(512) // MB)
    yield "%d MB down" % (size(512) // MB), lambda: m.file("down", size(512)), lambda: m.download("down")
    yield "ZIP of %d MB" % (size(500) // MB), lambda: [m.file("zip/%d" % i, size(500) // 10) for i in range(10)], lambda: m.download("zip")
    yield "copy of %d MB" % (size(2048) // MB), lambda: [m.file("big/%d" % i, size(2048) // 4) for i in range(4)], lambda: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big2"})
    yield "picture of the screen, one viewer for %d s" % max(3, 60 * SCALE), nothing, viewer


def idle(where, programs):
    """All at the same time: they do nothing, so they do not disturb each other."""
    with contextlib.ExitStack() as stack:
        all = []
        for n in range(ROUNDS):
            for i in range(len(programs))[::-1 if n % 2 else 1]:
                all.append((i, stack.enter_context(Manager(programs[i], where))))
        time.sleep(REST)
        begin = [(m.memory(), m.used(), m.wakes()) for _, m in all]
        time.sleep(IDLE)
        out = [{} for _ in programs]
        for (i, m), (memory, used, wakes) in zip(all, begin):
            now = m.wakes()
            for what, v in (("time to the first answer, ms", m.first * 1000), ("memory %g s after the start, MB" % REST, memory), ("processor time of %g s idle, ms" % IDLE, m.used() - used),
                            ("   Go wakes up, times", now[0] - wakes[0]), ("   the Rust part wakes up, times", now[1] - wakes[1])):
                out[i].setdefault(what, []).append(v)
    return out


def one(program, where, number):
    """One line, once, with a new start."""
    with Manager(program, where) as m:
        what, prepare, do = list(lines(m))[number]
        prepare()
        time.sleep(1)
        before, peak, begin = m.used(), Peak(m.memory), time.monotonic()
        do()
        took = time.monotonic() - begin
        time.sleep(0.3)  # what is left to do after the answer
        out = {what + ", ms": took * 1000, "   processor time, ms": m.used() - before, "   memory at its peak, MB": peak.stop()}
        time.sleep(REST)
        out["   memory %g s after it, MB" % REST] = m.memory()
        return out


def middle(v):
    return "%9.1f (%.1f to %.1f)" % (statistics.median(v), min(v), max(v))


def verdict(old, new):
    more = statistics.median(new) - statistics.median(old)
    if min(new) > max(old):
        return "WORSE by %.1f" % more
    return "better" if max(new) < min(old) else "no difference to see"


def table(results):
    for what in results[0]:
        all = [r[what] for r in results]
        print("%-52s %s" % (what, "".join("%-34s" % middle(v) for v in all) + (verdict(*all) if len(all) == 2 else "")), flush=True)


def options(text, more=()):
    p = argparse.ArgumentParser(usage=text, add_help=False)
    p.add_argument("programs", nargs="+")
    p.add_argument("--folder", default="/data")
    p.add_argument("--nobody-plays", action="store_true")
    for name, how in more:
        p.add_argument(name, **how)
    return p.parse_args()


def room(where, need):
    if mb_free(where) < need:
        sys.exit("%s: %d MB must be free, %d are" % (where, need, mb_free(where)))


def main():
    o = options(__doc__, [("--only", {"default": ""})])
    if len(o.programs) > 2:
        sys.exit(__doc__)
    names = [x[0] for x in lines(None)]
    # The largest: both folders of the copy. 1 GiB stays free, Live may need it
    room(o.folder, 1024 + 2 * size(2048) // MB + 40)
    with open("/proc/meminfo") as f:
        if next(int(x.split()[1]) for x in f if x.startswith("MemAvailable:")) < 1500 * 1024:
            sys.exit("1500 MB of memory must be free")
    nobody_plays(o.nobody_plays)
    for p in o.programs:
        with Manager(p, o.folder) as m:
            print("%s: %s" % (p, m.parts() or "Go, no Rust part"))
    print("%-52s %s" % ("%d rounds: middle (smallest to largest)" % ROUNDS, "".join("%-34s" % ("  " + x[-30:]) for x in o.programs)), flush=True)
    if o.only in "idle":
        table(idle(o.folder, o.programs))
    for number, name in enumerate(names):
        if o.only not in name:
            continue
        results = [{} for _ in o.programs]
        for n in range(ROUNDS):
            for i in range(len(o.programs))[::-1 if n % 2 else 1]:
                nobody_plays(o.nobody_plays)  # somebody may have started meanwhile
                for what, v in one(o.programs[i], o.folder, number).items():
                    results[i].setdefault(what, []).append(v)
        table(results)


if __name__ == "__main__":
    main()
