#!/usr/bin/env python3
"""What Push Manager costs: memory, processor, time. Linux only, as root.

  measure.py [OPTIONS] OLD[:go] [NEW[:go]]   compares two programs. :go: with a file go-parts that says "all"
    --folder F      where the test files go, default /data
    --only TEXT     only lines with this text in their name. "idle": the first ones, "plugin": those of the Plugins page. SCALE does not change the names
    --nobody-plays  Live runs, and we cannot ask it: you say that no Set plays or records

Each line gets a new start of each program, ROUNDS times (default 5), in alternating order: old new,
new old, old new. The requests are as many as fill 0.7 s. Shown: the middle, and from the
smallest to the largest. Then what the middle of NEW says, if it rises by more than 5 % and 10 ms, memory 3 MB:
  WORSE     all of NEW are above all of OLD, and a second measurement says the same: one of 70 is apart by chance
  NOT SURE  they overlap, or the second one does not say the same. Measure again, with more ROUNDS
A broken limit of the plan is measured a second time too, and must be broken again.
"sees +N": a rise of the middle by N or less is called "same". Takes about 4 hours for two programs.
Exit code: 0 nothing found, 3 NOT SURE somewhere, 4 WORSE or a limit of the plan broken, 1 it did not end.
As soon as a Set plays or records, all stops. Ctrl-C leaves nothing behind.

The programs run beside the installed one, on their own ports. They see other disks: /data and
/run/media are a new folder in F, /dev/snd is empty, /tmp is a new one of the same kind. So they touch
no file of Live, of the hook or of the installed one, and the folder is removed at the end. We write
at most 200 MB/s, uploads too: a program that is slower but still so fast looks the same in the time of
an upload. "time the program held us up" is that time without our waits: only shown, a pause in it often
costs nothing. (A copy by the program itself is as fast as the program is: that is measured.)
/api/stats waits about 250 ms by design, and its time is mostly that: look at its processor time. The time
of "the page opened" is without it, all else there is with it.
REST=s after each large line (60, small ones a sixth), IDLE=s for the idle line (600), SCALE=0.1 (1: the sizes of the plan):
shorter, to try this script. Such numbers are good for nothing else.
"""
import argparse
import collections
import contextlib
import ctypes
import fcntl
import glob
import http.client
import json
import math
import mmap
import os
import pwd
import shutil
import signal
import socket
import statistics
import struct
import secrets
import subprocess
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path += [HERE, HERE + "/compare"]  # made.py
import made  # noqa: E402

TICK = os.sysconf("SC_CLK_TCK")
REST = float(os.environ.get("REST", "60"))
IDLE = float(os.environ.get("IDLE", "600"))
ROUNDS = int(os.environ.get("ROUNDS", "5"))
SCALE = float(os.environ.get("SCALE", "1"))
MB = 1 << 20
LONG, LONG_CPU = 0.7, 100  # s, ms: a round of a line. The try can be twice too slow: then still 0.35 s
NOT_SURE, UP, HELD, VIEWER = "NOT SURE", "512 MB up", "   time the program held us up, ms", "picture of the screen, one viewer for 20 s"
BROKEN = "BROKEN"
SPEED = 200 * MB  # a second: more could make Live wait
MUSIC = "/data/Music"  # as the program sees it
FRAME = 327680
OF_PLUGINS = "plugin", "vst3", "racks"  # lines with these words need more: see plugins_possible()
PREFIX = "push-manager-measure-"
BOUNDARY = b"----WebKitFormBoundary7MA4YWxkTrZu0gW3"  # as long as a browser's: a short one is dear to find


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


def live_plays():
    """True, False, or None: Live runs, and nobody can say it. Recording is playing too. The installed Push Manager knows."""
    if not live_runs():
        return False
    with contextlib.suppress(OSError, ValueError, AttributeError, http.client.HTTPException):
        c = http.client.HTTPConnection("127.0.0.1", 7701, timeout=5)
        try:
            c.request("GET", "/api/live/playing")
            return json.loads(c.getresponse().read()).get("playing")
        finally:
            c.close()
    return None


PLAYS = "Live plays or records. Stop it first."
UNKNOWN = "Live runs, and does not say if it plays. If it does not: --nobody-plays"


class Watch(threading.Thread):
    """Asks once a second. As soon as a Set plays or records, all of ours is killed."""

    def __init__(self, sure):
        super().__init__(daemon=True)
        self.sure, now = sure, live_plays()
        if now or now is None and not sure:
            sys.exit(PLAYS if now else UNKNOWN)
        self.start()

    def run(self):
        silent = 0
        while not End.why:
            time.sleep(1)
            now = live_plays()
            silent = silent + 1 if now is None and not self.sure else 0
            if now or silent > 4:  # one lost answer is no reason
                End.why = "Live began to play or record. Stopped, nothing is left." if now else UNKNOWN
                for m in list(Manager.all):
                    m.kill()
                os.kill(os.getpid(), signal.SIGTERM)


class End:
    """Ctrl-C, TERM, HUP: the first one ends us, all others are too late to disturb the cleaning."""
    begun, why = False, None

    @classmethod
    def signal(cls, *_):
        if not cls.begun:
            cls.begun = True
            raise SystemExit(cls.why or 1)


def leftovers(where):
    """Folders of an earlier start that was killed with -9, or lost its power. Only named: they are yours."""
    for path in glob.glob(glob.escape(where) + "/" + PREFIX + "*"):
        with contextlib.suppress(OSError):
            f = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)  # its script runs: it is locked
                print("Left by an earlier start, you can delete it: " + path, flush=True)
            except BlockingIOError:
                pass
            finally:
                os.close(f)


def start(main):
    """Runs main(). Whatever happens, no program and no folder of ours stays."""
    for sig in signal.SIGINT, signal.SIGTERM, signal.SIGHUP:
        signal.signal(sig, End.signal)
    try:
        two = main()
    except (Exception, SystemExit):
        if End.why:  # the rest only follows from it
            sys.exit(End.why)
        raise
    finally:
        End.begun = True
        for m in list(Manager.all):
            m.close()
    if two:
        sys.exit(summary())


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
    all = set()

    def __init__(self, program, where="/data"):
        self.go = program.endswith(":go")
        self.program = os.path.abspath(program[:-3] if self.go else program)
        self.process, self.log, self.lock = None, None, None
        self.waited, self.apart = 0, 0  # s: we held an upload back; requests that are not timed
        self.folder = where + "/" + PREFIX + secrets.token_hex(4)

    def __enter__(self):
        if sys.platform != "linux" or os.getuid():
            sys.exit("only on Linux, as root")
        if not os.access(self.program, os.X_OK):
            sys.exit("no program: " + self.program)
        Manager.all.add(self)  # before anything is there
        try:
            os.mkdir(self.folder, 0o700)
            self.lock = os.open(self.folder, os.O_RDONLY)
            fcntl.flock(self.lock, fcntl.LOCK_EX)
            self.start()
        except BaseException:
            self.close()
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
        # An own copy: Pss would share the pages of a file with the installed one, and look too small
        shutil.copyfile(self.program, self.folder + "/program")
        os.chmod(self.folder + "/program", 0o755)
        self.run()

    def run(self):
        env = dict(os.environ)
        if os.path.exists(self.folder + "/data/ca.pem"):
            env["SSL_CERT_FILE"] = "/data/ca.pem"
        # Our /data can hide it: opened here, started by its number
        program = os.open(self.folder + "/program", os.O_RDONLY)
        os.fsync(program)  # else it waits for the disk while we measure
        self.log = open(self.folder + "/log", "w+")
        begin = time.monotonic()
        try:
            self.process = subprocess.Popen(
                [self.program, "-config", "/data/push-hack/hacks/push-manager/hack.json"], executable="/proc/self/fd/%d" % program, pass_fds=[program],
                cwd="/", env=env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=lambda: own_disks(self.folder))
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
        self.close()

    def kill(self):
        if self.process:
            with contextlib.suppress(OSError):
                for pid in self.pids():
                    os.kill(pid, signal.SIGKILL)

    def end(self):
        if self.process:
            all = self.pids()
            if End.begun:
                self.kill()
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(10)
                except subprocess.TimeoutExpired:
                    self.kill()
                    self.process.wait()
            end = time.monotonic() + 3  # the Rust part may write for 1 s more
            while any(os.path.exists("/proc/%d" % p) for p in all) and time.monotonic() < end:
                time.sleep(0.05)
        if self.log:
            self.log.close()

    def again(self):
        """After files were put in its place."""
        self.end()
        self.run()

    def close(self):
        """Can be called again, also when it was stopped in the middle."""
        self.end()
        if os.path.isdir(self.folder):
            shutil.rmtree(self.folder)
        if self.lock is not None:
            os.close(self.lock)
            self.lock = None
        Manager.all.discard(self)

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

    def clock(self):
        """Without the requests that are not timed."""
        return time.monotonic() - self.apart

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
            self.waited += pace.waited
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
        head = b'--%s\r\nContent-Disposition: form-data; name="file"; filename="%s"\r\n\r\n' % (BOUNDARY, name.encode())
        self.ask("/api/upload?path=" + urllib.parse.quote(folder), "POST", [head, *data, b"\r\n--%s--\r\n" % BOUNDARY], {"Content-Type": "multipart/form-data; boundary=" + BOUNDARY.decode()})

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

    # -- plugins, made here. Nothing here ever restarts Live --

    def answer(self, path):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            c.request("GET", "/api/" + path)
            return json.loads(c.getresponse().read())
        finally:
            c.close()

    def job(self, says=""):
        """Until the job has ended. says: a note or an error that must come."""
        while True:
            job = self.answer("plugins")["job"]
            if not job["running"]:
                break
            time.sleep(0.2)
        words = " ".join([job["error"], *(job["notes"] or [])])
        if says not in words or job["error"] and not says:
            sys.exit("the job ended with: %r" % words)

    def ready(self):
        """The clean-up of the start is over: a change may begin."""
        until = time.monotonic() + 60
        while True:
            c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
            try:
                c.request("POST", "/api/plugins/remove", b'{"id": "none"}')
                if c.getresponse().status == 404:
                    return
            finally:
                c.close()
            if time.monotonic() > until:
                sys.exit("the plugins do not get ready")
            time.sleep(0.05)

    def plugins(self, n, big=0, racks=False):
        """n plugins on the disk, in Live's list, and in state.json. big: bytes more in the first one,
        which is the one of the recipe."""
        made.S, vst3, rows, entries, first = self.folder + "/data", self.folder + "/data/.vst3", [], [], None
        os.makedirs(made.S + "/classes", exist_ok=True)
        for i in range(n):
            name, id = "Many %03d" % i, "%032X" % (0xA0000000 + i)
            for path, (data, mode) in made.plugin(name, id, kind="instrument", params=20).items():
                to = vst3 + "/" + path
                os.makedirs(os.path.dirname(to), exist_ok=True)
                if path.endswith(".so") and first:
                    os.link(first, to)  # all the same: 600 of them take no room
                    continue
                first = first or to if path.endswith(".so") else first
                with open(to, "wb") as f:
                    f.write(data)
                os.chmod(to, mode)
            if big and not i:
                self.file("../.vst3/%s.vst3/big" % name, big)
            at = "/data/.vst3/%s.vst3" % name
            rows.append((id, name, "Maker %d" % (i % 9), at, "instr"))
            entries.append({"id": "many-%d" % i, "name": name, "version": "1", "phase": "ready", "bundles": {at: made.tree_of(vst3 + "/%s.vst3" % name)}, "classes": {id: name + ".vst3"}})
        for path, data in ("push-hack/plugins/state.json", json.dumps({"version": 1, "plugins": entries, "packs": []}).encode()), (".local/share/Ableton/Live Database/Live-plugins-1.db", made.list_of_plugins(made.S + "/made.db", rows)[""]), \
                ("push-hack/pluginracks/settings.json", json.dumps({"enabled": racks}).encode()):
            os.makedirs(os.path.dirname(self.folder + "/data/" + path), exist_ok=True)
            with open(self.folder + "/data/" + path, "wb") as f:
                f.write(data)
        for d in "Instruments", "Audio Effects":
            os.makedirs(self.music + "/Ableton/User Library/Presets/" + d, exist_ok=True)
        self.again()
        self.ready()
        self.racks_done()

    def racks_done(self):
        time.sleep(0.1)
        while self.answer("pluginracks")["running"]:
            time.sleep(0.2)
        said = self.answer("pluginracks")["last"]
        if said["err"] or said["errors"] or said["failed"]:
            sys.exit("racks: %s" % str(said)[:300])

    def racks(self, route, body):
        self.json(route, body)
        self.racks_done()

    def recipe(self, mb=0, id="alpha", name="Alpha", speed=SPEED // MB, there=False):
        """One recipe in our copy of the program, with a server here. there: plugin 0 of plugins() is it."""
        made.S = self.folder + "/data"
        os.makedirs(made.S + "/classes", exist_ok=True)
        uid = "%032X" % 0xA0000000
        made.FILES["a.zip"] = b"none" if there else made.zipped(made.plugin(name, uid, kind="instrument", more={"big": os.urandom(MB) * mb}))
        made.HOW["a.zip"] = "speed %d" % speed
        made.certificate()
        made.serve(0)
        self.end()
        made.recipes([self.folder + "/program"], [{"id": id, "name": name, "kind": "synth", "homepage": "", "presets": [],
                                                   "package": {"url": "@/a.zip", "version": "1", "sha256": "", "size": 0, "bundles": [name + ".vst3"], "class_ids": [uid]}}])
        self.run()
        self.ready()

    def install(self, id="alpha", says=""):
        self.json("plugins/install", {"id": id})
        self.job(says)

    def add(self, mb):
        """To the Plugins page: one file that is no plugin."""
        head = b'--%s\r\nContent-Disposition: form-data; name="relativePath"\r\n\r\nbig.bin\r\n--%s\r\nContent-Disposition: form-data; name="file"; filename="big.bin"\r\n\r\n' % (BOUNDARY, BOUNDARY)
        self.ask("/api/plugins/add", "POST", [head, *[os.urandom(MB)] * mb, b"\r\n--%s--\r\n" % BOUNDARY], {"Content-Type": "multipart/form-data; boundary=" + BOUNDARY.decode()})
        self.job("No plugin or known preset")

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
        self.begin, self.n, self.waited = time.monotonic(), 0, 0

    def wait(self, n):
        self.n += n
        if self.n > 4 * MB:
            begin = time.monotonic()
            time.sleep(max(0, self.begin + self.n / SPEED - begin))
            self.waited += time.monotonic() - begin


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


class Line(collections.namedtuple("Line", "what prepare do least small once", defaults=(1, False, False))):
    """what: the name, also for --only, with the sizes of SCALE=1. do(i) is the request, at least `least` times.
    small: leaves nothing big behind, so a short rest. once: cannot be repeated, or takes its time by itself."""


def lines(m):
    """The lines of the plan. m None: only the names."""
    def page(_):  # what the page asks when it opens
        for p in "/", "/app.css", "/app.js", "/api/roots", "/api/list?path=" + MUSIC + "/small", "/api/stats", "/api/status", "/api/display/status", "/api/ui/tabs", "/api/hacks/installed", "/api/live/script", "/api/update/status", "/api/safestart":
            begin = time.monotonic()
            m.ask(p)
            if p == "/api/stats":  # its wait would hide all the others
                m.apart += time.monotonic() - begin

    def viewer(_):
        end, n, since = time.monotonic() + max(3, 20 * SCALE), 1, 0
        while time.monotonic() < end:
            m.draw(n)
            m.ask("/api/display/mirror/frame?since=%d" % since, good=(200, 204))
            since, n = 2 * n + 2, n + 1
            time.sleep(0.016)

    def small():
        for i in range(10):
            m.file("small/%d.wav" % i, 10)
    nothing = lambda: None
    yield Line("/api/stats", nothing, lambda i: m.ask("/api/stats"), count(100), True)
    yield Line("list of 1,000 files", lambda: [m.file("list/%04d.wav" % i, 10) for i in range(1000)], lambda i: m.ask("/api/list?path=" + MUSIC + "/list"), count(100), True)
    yield Line("roots", nothing, lambda i: m.ask("/api/roots"), count(1000), True)
    yield Line("a small folder", small, lambda i: m.ask("/api/list?path=" + MUSIC + "/small"), count(1000), True)
    yield Line("the page opened", small, page, count(100), True)
    yield Line(UP, nothing, lambda i: m.upload(MUSIC, "up", size(512) // MB))
    yield Line("512 MB down", lambda: m.file("down", size(512)), lambda i: m.download("down"))
    yield Line("ZIP of 500 MB", lambda: [m.file("zip/%d" % i, size(500) // 10) for i in range(10)], lambda i: m.download("zip"))
    yield Line("copy of 2048 MB", lambda: [m.file("big/%d" % i, size(2048) // 4) for i in range(4)], lambda i: m.json("copy", {"src": MUSIC + "/big", "dst": MUSIC + "/big copy %d" % i}))
    yield Line(VIEWER, nothing, viewer, once=True)

    def page_of_plugins(_):  # as app.js: each second while a job runs
        seconds = max(3, 60 * SCALE)
        m.json("plugins/install", {"id": "alpha"})
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            m.ask("/api/plugins")
            time.sleep(1)
        m.ask("/api/plugins/cancel", "POST", b"")
        m.job("The job was stopped.")
    yield Line("/api/plugins, 30 plugins", lambda: m.plugins(30), lambda i: m.ask("/api/plugins"), count(100), True)
    yield Line("/api/vst3, 30 plugins", lambda: m.plugins(30), lambda i: m.ask("/api/vst3"), count(100), True)
    yield Line("the page of plugins for 60 s, a job runs", lambda: [m.plugins(30), m.recipe(64, speed=1)], page_of_plugins, small=True, once=True)
    yield Line("install of a plugin of 250 MB", lambda: m.recipe(size(250) // MB), lambda i: m.install(), once=True)
    yield Line("a plugin of 1 GB is hashed", lambda: [m.plugins(1, size(1024)), m.recipe(id="many-0", name="Many 000", there=True)], lambda i: m.install("many-0"))
    yield Line("racks for 600 plugins, the first time", lambda: m.plugins(count(600)), lambda i: m.racks("pluginracks", {"enabled": True}), small=True, once=True)
    yield Line("racks for 600 plugins, again", lambda: m.plugins(count(600), racks=True), lambda i: m.racks("pluginracks/rebuild", {}), small=True)


def times(program, where, number):
    """How often one round asks: so that it takes LONG s and LONG_CPU ms. In shorter ones chance hides a lot.
    Tried with the first program, and then the same for both."""
    with Manager(program, where) as m:
        line = list(lines(m))[number]
        if line.once:
            return 1
        line.prepare()

        def room():  # each copy is a new folder. 1 GiB stays free
            return (mb_free(where) - 1100) // (size(2048) // MB) if line.what.startswith("copy") else 1 << 30
        n, i, took, used, real = 1, 0, 0, 0, time.monotonic()
        while took < LONG / 2 and time.monotonic() - real < 5 and room() > 0:
            if i > 1:
                n = max(n + 1, int(n * min(10, LONG / max(took, 0.001))))
            n = min(n, room())
            used, begin = m.used(), m.clock()
            for _ in range(n):
                line.do(i)
                i += 1
            took, used = m.clock() - begin, m.used() - used
            if i == 1 and took < 2 * LONG:
                took = 0  # the first one is slower
        most = max(1, int(10 * i / (time.monotonic() - real)))  # 10 s
        out = max(line.least, min(most, math.ceil(n * LONG / max(took, 0.001))))
        if used * out / n < LONG_CPU:
            out = max(out, min(most, math.ceil(n * LONG_CPU / max(used, 1000 / TICK))))
        out = max(1, min(out, room() + i))
        return out


IDLES = {"idle": None, "idle with 30 plugins, racks off": False, "idle with 30 plugins, racks on": True}


def idle(where, programs, name):
    """All at the same time: they do nothing, so they do not disturb each other."""
    label = name[5:] + (": " if IDLES[name] is not None else "")
    with contextlib.ExitStack() as stack:
        all = []
        for n in range(ROUNDS):
            for i in range(len(programs))[::-1 if n % 2 else 1]:
                all.append((i, stack.enter_context(Manager(programs[i], where))))
                if IDLES[name] is not None:
                    all[-1][1].plugins(30, racks=IDLES[name])
        time.sleep(REST)
        begin = [(m.memory(), m.used(), m.wakes()) for _, m in all]
        time.sleep(IDLE)
        out = [{} for _ in programs]
        for (i, m), (memory, used, wakes) in zip(all, begin):
            now = m.wakes()
            for what, v in (("time to the first answer, ms", m.first * 1000), ("memory %g s after the start, MB" % REST, memory), ("processor time of %g s idle, ms" % IDLE, m.used() - used),
                            ("   Go wakes up, times", now[0] - wakes[0]), ("   the Rust part wakes up, times", now[1] - wakes[1])):
                out[i].setdefault(label + what if what[0] != " " else what, []).append(v)
    return out


def one(program, where, number, n):
    """One line, once, with a new start: n requests."""
    with Manager(program, where) as m:
        line = list(lines(m))[number]
        line.prepare()
        time.sleep(1)
        before, peak, waited, begin = m.used(), Peak(m.memory), m.waited, m.clock()
        for i in range(n):
            line.do(i)
        took = m.clock() - begin
        time.sleep(0.3)  # what is left to do after the answer
        out = {line.what + (", %d times" % n if n > 1 else "") + ", ms": took * 1000}
        if line.what == UP:
            out[HELD] = (took - m.waited + waited) * 1000
        out |= {"   processor time, ms": m.used() - before, "   memory at its peak, MB": peak.stop()}
        rest = round(REST / 6, 1) if line.small else REST
        time.sleep(rest)
        out["   memory %g s after it, MB" % rest] = m.memory()
        return out


def middle(v):
    return "%9.1f (%.1f to %.1f)" % (statistics.median(v), min(v), max(v))


def least(what, old):
    """The smallest difference that counts, above what chance does with one program on both sides."""
    if "XRUN" in what:
        return 1
    if "memory" in what:
        return 3  # Go's garbage collection
    return max(statistics.median(old) * 0.05, 8 if "waited" in what else 2 if "write()" in what or "fsync()" in what else 10)


def look(what, old, new):
    """One set of ROUNDS. WORSE: all values of NEW are above all of OLD, and the middle rises by more than least()."""
    if statistics.median(new) - statistics.median(old) > least(what, old):
        return "WORSE" if min(new) > max(old) else NOT_SURE
    return "better" if min(old) - max(new) >= least(what, old) else "same"


def limit(what, old, new):
    """(the limit of the plan, what one set says about it), or None."""
    for name, most, of_old, of_new in ("memory", 20, 0, statistics.median(new) - statistics.median(old)), ("write()", 50, max(old), max(new)), ("waited", 64, max(old), max(new)):
        if name in what:
            return "+20" if name == "memory" else most, "kept" if of_new <= most else BROKEN if of_old <= most else BROKEN + ", by OLD too"


def verdict(what, old, new):
    """(what counts at the end, text). Of two sets, both must say the same."""
    if what == HELD:  # most of it is no loss: we would have waited anyway
        return set(), "only shown"
    sets = [(what, old[i:i + ROUNDS], new[i:i + ROUNDS]) for i in range(0, len(old), ROUNDS)]
    words = {look(*x) for x in sets}
    # WORSE once stays open: a second set with much noise must not wipe it out
    doubt = "WORSE" in words or NOT_SURE in words and statistics.median(new) > statistics.median(old)
    word = words.pop() if len(words) == 1 else NOT_SURE if doubt else "same"
    rise = ", then".join(" %+.1f" % (statistics.median(n) - statistics.median(o)) for _, o, n in sets)
    found, out = {word}, word + (rise if word in ("WORSE", NOT_SURE) else "") + ", sees +%.1f" % least(what, old)
    if limit(*sets[0]):
        most, says = limit(*sets[0])[0], {limit(*x)[1] for x in sets}
        says = says.pop() if len(says) == 1 else NOT_SURE if BROKEN in says else BROKEN + ", by OLD too"
        found.add("LIMIT " + says if says == BROKEN else says)
        out += ", limit %s: %s" % (most, says)
    return found & {"WORSE", "LIMIT BROKEN", NOT_SURE}, out


FOUND = {}  # "WORSE", "LIMIT BROKEN", NOT_SURE: the lines


def table(measure):
    """measure() gives {line: values} for each program. Is a line WORSE or a limit broken, all is measured
    once more: of about 70 lines, one is often apart by chance. Not twice."""
    results = measure()
    if len(results) == 2 and any(verdict(what, *(r[what] for r in results))[0] - {NOT_SURE} for what in results[0]):
        for r, more in zip(results, measure()):
            for what, values in more.items():
                r[what] += values
    first = next(iter(results[0]))
    for what in results[0]:
        all, text = [r[what] for r in results], ""
        if len(all) == 2:
            found, text = verdict(what, *all)
            for x in found:
                FOUND.setdefault(x, []).append(what.strip() if what == first else "%s: %s" % (first, what.strip()))
        print("%-52s %s" % (what, "".join("%-34s" % middle(v) for v in all) + text), flush=True)


def summary():
    """The end of the output, and the exit code."""
    for x in "WORSE", "LIMIT BROKEN", NOT_SURE:
        print("%s: %d lines%s" % (x, len(FOUND.get(x, [])), "".join("\n  " + y for y in FOUND.get(x, []))))
    return 4 if FOUND.keys() - {NOT_SURE} else 3 if FOUND else 0


def rounds(programs, one):
    results = [{} for _ in programs]
    for n in range(ROUNDS):
        for i in range(len(programs))[::-1 if n % 2 else 1]:
            for what, v in one(programs[i]).items():
                results[i].setdefault(what, []).append(v)
    return results


def plugins_possible():
    """For the lines about plugins: what is there on a Push, and three files beside this one."""
    for d in HERE, HERE + "/compare":
        if os.path.exists(d + "/livedevice.so") and os.path.exists(d + "/recipes-real.json"):
            made.FROM, made.CLASSES = d, "/data/classes"
            break
    else:
        sys.exit("livedevice.so and recipes-real.json must be beside measure.py: README.md, \"What it costs\"")
    try:
        pwd.getpwnam("ableton")
    except KeyError:
        sys.exit("no user ableton, as on a Push")
    if not shutil.which("openssl"):
        sys.exit("no program openssl: it makes the certificate of the server here")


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
    names = [x.what for x in lines(None)]
    if not any(o.only in x for x in (*IDLES, *names)):
        sys.exit("--only %s: no such line. There are: %s" % (o.only, "; ".join((*IDLES, *names))))
    if any(o.only in x and any(w in x for w in OF_PLUGINS) for x in (*IDLES, *names)):
        plugins_possible()
        room(o.folder, 1024 + 3072 + 2 * size(1024) // MB)  # Push Manager itself wants 3 GB for an install
    # The largest: both folders of the copy. 1 GiB stays free, Live may need it
    room(o.folder, 1024 + 2 * size(2048) // MB + 40)
    with open("/proc/meminfo") as f:
        if next(int(x.split()[1]) for x in f if x.startswith("MemAvailable:")) < 1500 * 1024:
            sys.exit("1500 MB of memory must be free")
    leftovers(o.folder)
    Watch(o.nobody_plays)
    for p in o.programs:
        with Manager(p, o.folder) as m:
            print("%s: %s" % (p, m.parts() or "Go, no Rust part"))
    if SCALE != 1:
        print("SCALE=%g: all is smaller and shorter than the names say" % SCALE)
    print("%-52s %s" % ("%d rounds: middle (smallest to largest)" % ROUNDS, "".join("%-34s" % ("  " + x[-30:]) for x in o.programs)), flush=True)
    for name in IDLES:
        if o.only in name:
            table(lambda: idle(o.folder, o.programs, name))
    for number, name in enumerate(names):
        if o.only not in name:
            continue
        n = times(o.programs[0], o.folder, number)
        table(lambda: rounds(o.programs, lambda p: one(p, o.folder, number, n)))
    return len(o.programs) == 2


if __name__ == "__main__":
    start(main)
