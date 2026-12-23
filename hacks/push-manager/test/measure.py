#!/usr/bin/env python3
"""What Push Manager costs: memory, processor, time. Linux only, as root. Takes 25 minutes.

  measure.py PROGRAM[:go] [FOLDER]   :go: with a file go-parts that says "all"
                                     FOLDER: where the test files go, default /data

Runs a second Push Manager beside the installed one, on its own port. It sees other disks: its
/data and /run/media are a new folder in FOLDER, /dev/snd is empty, /tmp is a new one of the same
kind. So it touches no file of Live, of the hook or of the installed one, and the folder is removed
at the end. IDLE=seconds (default 600) and SCALE=0.1 (default 1: the sizes of the plan) make it
shorter, to try this script.
"""
import contextlib
import ctypes
import http.client
import json
import mmap
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

TICK = os.sysconf("SC_CLK_TCK")
IDLE = int(os.environ.get("IDLE", "600"))
SCALE = float(os.environ.get("SCALE", "1"))
MB = 1 << 20
MUSIC = "/data/Music"  # as the program sees it
FRAME = 327680


def size(mb):
    return max(1, int(mb * SCALE)) * MB


def count(n):
    return max(20, int(n * SCALE))


def show(what, value, unit):
    print("%-62s %9.2f %s" % (what, value, unit), flush=True)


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
        self.where, self.process = where, None

    def __enter__(self):
        if sys.platform != "linux" or os.getuid():
            sys.exit("only on Linux, as root")
        if not os.access(self.program, os.X_OK):
            sys.exit("no program: " + self.program)
        free = os.statvfs(self.where)
        need = size(2048) * 2 + size(512) * 2 + 1500 * MB
        if free.f_bavail * free.f_frsize < need:
            sys.exit("%s: %d MB must be free" % (self.where, need // MB))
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
        # its file may be hidden by our /data: opened here, started by its number
        program = os.open(self.program, os.O_RDONLY)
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

    def __exit__(self, *_):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        if self.process:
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
            for p in pieces:
                c.send(p)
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
        path = self.music + "/" + name
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            piece = os.urandom(min(MB, bytes_) or 1)
            for _ in range(bytes_ // len(piece)):
                f.write(piece)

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

    def memory(self):
        """Pss of all in MB: what the kernel can drop and share does not count twice."""
        kb = 0
        for pid in self.pids():
            with contextlib.suppress(OSError):
                with open("/proc/%d/smaps_rollup" % pid) as f:
                    kb += next((int(x.split()[1]) for x in f if x.startswith("Pss:")), 0)
        return kb / 1024

    def used(self):
        """Processor time in ms, with children that have ended."""
        ticks = 0
        for pid in self.pids():
            with contextlib.suppress(OSError):
                with open("/proc/%d/stat" % pid) as f:
                    ticks += sum(map(int, f.read().rpartition(")")[2].split()[11:15]))
        return ticks * 1000 / TICK

    def wakes(self):
        """How often a thread went to sleep: {program: times}."""
        out = {}
        for pid in self.pids():
            for t in glob_tasks(pid):
                with contextlib.suppress(OSError, StopIteration):
                    with open(t + "/status") as f:
                        lines = f.read().splitlines()
                    with open("/proc/%d/comm" % pid) as f:
                        name = "the Rust part" if f.read().strip() == "pm-parts" else "Go"
                    out[name] = out.get(name, 0) + next(int(x.split()[1]) for x in lines if x.startswith("voluntary_ctxt"))
        return out


def glob_tasks(pid):
    with contextlib.suppress(OSError):
        return ["/proc/%d/task/%s" % (pid, t) for t in os.listdir("/proc/%d/task" % pid)]
    return []


class Peak(threading.Thread):
    """Highest value of look(), asked every `gap` s."""

    def __init__(self, look, gap=0.1):
        super().__init__(daemon=True)
        self.look, self.gap, self.top, self.done = look, gap, look(), threading.Event()
        self.start()

    def run(self):
        while not self.done.wait(self.gap):
            self.top = max(self.top, self.look())

    def stop(self):
        self.done.set()
        self.join()
        return self.top


def lines(m):
    """(what, how to prepare, what to do): the lines of the plan."""
    def many(n, f):
        return lambda: [f(i) for i in range(n)]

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
    nothing = lambda: None
    yield "/api/stats 100 times", nothing, many(count(100), lambda i: m.ask("/api/stats"))
    yield "list of 1,000 files, 100 times", lambda: [m.file("list/%04d.wav" % i, 10) for i in range(1000)], many(count(100), lambda i: m.ask("/api/list?path=" + MUSIC + "/list"))
    yield "roots 1,000 times", nothing, many(count(1000), lambda i: m.ask("/api/roots"))
    yield "a small folder 1,000 times", lambda: [m.file("small/%d.wav" % i, 10) for i in range(10)], many(count(1000), lambda i: m.ask("/api/list?path=" + MUSIC + "/small"))
    yield "the page opened 100 times", nothing, many(count(100), page)
    yield "%d MB up" % (size(512) // MB), nothing, lambda: m.upload(MUSIC, "up", size(512) // MB)
    yield "%d MB down" % (size(512) // MB), nothing, lambda: m.download("up")
    yield "ZIP of %d MB" % (size(500) // MB), lambda: [m.file("zip/%d" % i, size(500) // 10) for i in range(10)], lambda: m.download("zip")
    yield "copy of %d MB" % (size(2048) // MB), lambda: (m.delete("zip"), m.delete("up"), [m.file("big/%d" % i, size(2048) // 4) for i in range(4)]), lambda: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big2"})
    yield "delete of it", nothing, lambda: (m.delete("big"), m.delete("big2"))
    yield "picture of the screen, one viewer for %d s" % max(3, 60 * SCALE), nothing, viewer


def main(program, where="/data"):
    rest = min(60, IDLE)
    with Manager(program, where) as m:
        show("time to the first answer", m.first * 1000, "ms")
        with contextlib.suppress(ValueError):  # Go answers before the Rust part is there
            until = time.monotonic() + 15
            while "starting" in (json.loads(m.ask("/api/status")[1]).get("parts") or {}).values() and time.monotonic() < until:
                time.sleep(0.05)
        print("who answers: %s" % (json.loads(m.ask("/api/status")[1]).get("parts") or "Go, no Rust part"), flush=True)
        time.sleep(rest)
        show("memory %d s after the start" % rest, m.memory(), "MB")
        for what, prepare, do in lines(m):
            prepare()
            before, peak, begin = m.used(), Peak(m.memory), time.monotonic()
            do()
            took = time.monotonic() - begin
            time.sleep(0.3)  # what is left to do after the answer
            show(what, took * 1000, "ms")
            show("   processor time", m.used() - before, "ms")
            show("   memory at its peak", peak.stop(), "MB")
            time.sleep(rest)
            show("   memory %d s after it" % rest, m.memory(), "MB")
        before, wakes = m.used(), m.wakes()
        time.sleep(IDLE)
        show("processor time of %d s idle" % IDLE, m.used() - before, "ms")
        for name, n in m.wakes().items():
            show("   %s wakes up" % name, n - wakes.get(name, 0), "times")


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    main(*sys.argv[1:])
