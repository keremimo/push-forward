"""The way back, the part in the container. back.sh starts it: back.py GROUP. One group, one container.
Who answers is not asked but seen: a letter of the route as a percent sign gives 404 only in Rust (F30)."""
import contextlib
import ctypes
import glob
import hashlib
import http.client
import http.server
import io
import json
import os
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import zipfile

import drive
from drive import BOX, HACKS, MUSIC, OURS, PORT, SCREEN, is_part, processes, until

LOG, SHELF = BOX + "/log", OURS + "/files-tmp"
CONFIG = {"id": "push-manager", "name": "Push Manager", "version": "0.1.0", "port": PORT, "binary": "push-manager",
          "allowed_roots": [MUSIC, "/run/media"], "settings": {"max_upload_size_mb": 2000, "show_hidden_files": False, "read_only": False}}
SLICES = "files", "live", "picture", "plugins", "presets", "screen", "updates"
RUST, GO, FAILED, STARTING = (dict.fromkeys(SLICES, x) for x in ("rust", "go", "failed", "starting"))
BAD = []


def check(what, good, detail=""):
    print("ok   " + what if good else "BAD  %s: %s" % (what, detail), flush=True)
    if not good:
        BAD.append(what)


# --- asking ---

def ask(path, method="GET", body=None, headers=None, limit=60):
    """(status, body). Status "broken": the answer broke off, or none came."""
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=limit)
    try:
        c.request(method, path, body, headers or {})
        r = c.getresponse()
        return r.status, r.read()
    except (OSError, http.client.HTTPException) as e:
        return "broken", repr(e).encode()
    finally:
        c.close()


def post(route, **body):
    return ask("/api/" + route, "POST", json.dumps(body))


def form(name, data):
    head = b'--b\r\nContent-Disposition: form-data; name="file"; filename="%s"\r\n\r\n' % name.encode()
    return head + data + b"\r\n--b--\r\n", {"Content-Type": "multipart/form-data; boundary=b"}


def parts():
    with contextlib.suppress(ValueError):
        s, body = ask("/api/status", limit=5)
        return json.loads(body).get("parts", "no field") if s == 200 else None
    return None


def seen():
    """Who answers, not what /api/status says of it."""
    out = {}
    for part, path in ("files", "/api/%6cist"), ("picture", "/api/display/%73creenshot"), ("plugins", "/api/%70lugins"), ("updates", "/api/update/%73tatus"), ("presets", "/api/%70resets"), ("live", "/api/live/%74empo"), ("screen", "/api/midi/%63hords"):
        s = ask(path)[0]
        out[part] = {404: "rust", 200: "go"}.get(s, s)
    return out


def works():
    """Each route of the parts does its work. Returns what does not."""
    bad, at = [], MUSIC + "/works"
    shutil.rmtree(at, ignore_errors=True)
    os.mkdir(at)

    def must(what, got, status=200, good=lambda b: True):
        if got[0] != status or not good(got[1]):
            bad.append("%s: %s %r" % (what, got[0], got[1][:100]))
    must("roots", ask("/api/roots"))
    must("upload", ask("/api/upload?path=" + at, "POST", *form("a.wav", b"sound")))
    must("list", ask("/api/list?path=" + at), good=lambda b: b"a.wav" in b)
    must("download", ask("/api/download?path=%s/a.wav" % at), good=lambda b: b == b"sound")
    must("copy", post("copy", src=at + "/a.wav", dst=at + "/b.wav"))
    must("rename", post("rename", old=at + "/b.wav", new=at + "/c.wav"))
    must("delete", ask("/api/delete?path=%s/a.wav" % at, "DELETE"))
    must("ZIP", ask("/api/download?path=" + at), good=lambda b: zipfile.ZipFile(io.BytesIO(b)).read(zipfile.ZipFile(io.BytesIO(b)).namelist()[-1]) == b"sound")
    must("stats", ask("/api/stats"), good=lambda b: b"memory" in b)
    must("usbhid", ask("/api/input/usbhid/status"))
    must("unmount", ask("/api/unmount?path=/run/media/none", "POST"), 500)
    for route in "screenshot", "mirror", "mirror/frame":
        must(route, ask("/api/display/" + route))
    if os.listdir(at) != ["c.wav"]:
        bad.append("left: %s" % os.listdir(at))
    return bad


# --- the program ---

class Manager:
    def __init__(self, program="push-manager", go_parts=None, env=None):
        self.env = env or {}
        os.makedirs(OURS, exist_ok=True)
        json.dump(CONFIG, open(OURS + "/hack.json", "w"))
        if go_parts is not None:
            open(OURS + "/go-parts", "w").write(go_parts)
        self.program = BOX + "/" + program
        self.start()

    def start(self):
        self.log_at = os.path.getsize(LOG)
        self.began = time.time()
        # Not UTC, as on a Push
        env = {"PATH": drive.FAKE + ":/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "TZ": "America/St_Johns", **self.env}
        with open(LOG, "a") as log:
            self.p = subprocess.Popen([self.program, "-config", OURS + "/hack.json"], env=env, cwd="/", stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        until(lambda: parts() is not None, name="for the port")
        self.answered = time.time() - self.began

    def log(self):
        with open(LOG, errors="replace") as f:
            f.seek(self.log_at)
            return f.read()

    def state(self, want, limit=20):
        """Wait for this state. Returns the seconds since the start, or None."""
        with contextlib.suppress(RuntimeError):
            until(lambda: parts() == want, limit)
            return time.time() - self.began
        return None

    def part(self):
        return next((p[0] for p in processes() if p[1] == self.p.pid and is_part(p) and not p[4]), None)

    def kill_part(self, how=signal.SIGKILL):
        os.kill(self.part(), how)

    def end(self, how=signal.SIGTERM):
        self.p.send_signal(how)
        self.p.wait(10)


def left():
    """Rust parts that run, whoever started them."""
    return [p[0] for p in processes() if is_part(p) and not p[4]]


def gone_soon(what):
    """1 s is the limit of the plan."""
    began = time.time()
    with contextlib.suppress(RuntimeError):
        until(lambda: not left(), 1)
    check("%s: no pm-parts after 1 s" % what, not left(), left())
    return time.time() - began


def failed_and_works(m, what, limit, starts):
    s = m.state(FAILED, limit)
    check("%s: `failed` in /api/status" % what, s is not None, parts())
    check("%s: Go answers all routes" % what, not works() and seen() == GO, (works(), seen()))
    n = len(re.findall(r"parts: .*Next start in", m.log()))
    check("%s: %d starts" % (what, starts), n == starts - 1 and "Go answers until Push Manager starts again" in m.log(), m.log()[-1500:])
    time.sleep(4)
    check("%s: no other start" % what, not left() and parts() == FAILED, (left(), parts()))


# --- the groups: rows of the table ---

def go_parts():
    for text, want in ("files", {**RUST, "files": "go"}), ("picture\n", {**RUST, "picture": "go"}), ("plugins\n", {**RUST, "plugins": "go"}), ("screen\n", {**RUST, "screen": "go"}), ("all", GO), ("# mine\nfiles # why\npicture\nplugins\nlive\npresets\nscreen\nupdates\n", GO), ("nonsense\nfile\n\0\xff\n", RUST), ("\ufeffALL\r\n", GO), ("", RUST):
        m = Manager(go_parts=text)
        s = m.state(want, 20)
        check("go-parts %r: %s" % (text, want), s is not None and seen() == want, (parts(), seen()))
        check("go-parts %r: all routes work" % text, not works(), works())
        if want == GO:
            check("go-parts %r: no Rust part runs" % text, not left(), left())
        if "nonsense" in text:
            check("nonsense is in the log", "'nonsense' is not known" in m.log().replace('"', "'"), m.log()[-800:])
        check("go-parts %r: file is as before" % text, open(OURS + "/go-parts", newline="").read() == text)
        m.end()
    os.remove(OURS + "/go-parts")
    m = Manager()
    m.state(RUST)
    open(OURS + "/go-parts", "w").write("all")
    time.sleep(1)
    check("go-parts written while it runs: nothing changes before a restart", parts() == RUST and seen() == RUST, parts())
    m.end()
    m.start()
    check("after the restart: Go", m.state(GO, 5) is not None and seen() == GO, parts())
    m.end()
    os.remove(OURS + "/go-parts")
    os.mkdir(OURS + "/go-parts")  # root can read any file, but no folder
    m = Manager()
    check("go-parts not readable: Rust answers", m.state(RUST) is not None and seen() == RUST, parts())
    check("go-parts not readable: is in the log", "go-parts not read" in m.log(), m.log()[-800:])
    m.end()
    os.rmdir(OURS + "/go-parts")
    os.mkfifo(OURS + "/go-parts")
    m = Manager()
    check("go-parts is a pipe: it starts, Rust answers", m.state(RUST) is not None and seen() == RUST, parts())
    m.end()


def big(name, mb):
    """Data that does not shrink."""
    piece = os.urandom(1 << 20)
    with open(MUSIC + "/" + name, "wb") as f:
        for i in range(mb):
            f.write(i.to_bytes(4, "big") + piece[4:])


def in_shelf():
    with contextlib.suppress(OSError):
        return [n for n in os.listdir(SHELF)]
    return []


def shelf_size():
    n = 0
    for d, _, names in os.walk(SHELF):
        for f in names:
            with contextlib.suppress(OSError):
                n += os.path.getsize(d + "/" + f)
    return n


def killed(what, m, before):
    """After the end of the part: a new one, no leftover, all works."""
    s = m.state(RUST)
    check("%s: a new part is ready" % what, s is not None, parts())
    with contextlib.suppress(RuntimeError):  # the part clears up after it is ready
        until(lambda: not in_shelf(), 10)
    check("%s: no leftover" % what, not in_shelf() and sorted(os.listdir(MUSIC)) == before, (in_shelf(), os.listdir(MUSIC)))
    check("%s: the next requests work, in Rust" % what, not works() and seen() == RUST, (works(), seen()))
    shutil.rmtree(MUSIC + "/works")
    m.end()


def kill():
    os.makedirs(MUSIC + "/set")
    big("set/big", 300)
    big("one", 400)
    before = sorted(os.listdir(MUSIC))
    m = Manager()
    m.state(RUST)
    m.kill_part()
    check("kill -9 while idle: Go answers at once", not works(), works())
    shutil.rmtree(MUSIC + "/works")
    killed("kill -9 while idle", m, before)

    m.start()
    m.state(RUST)
    body, headers = form("new.wav", b"")
    with socket.create_connection(("127.0.0.1", PORT), 30) as s:
        s.sendall(("POST /api/upload?path=%s HTTP/1.1\r\nHost: x\r\nContent-Type: %s\r\nContent-Length: %d\r\n\r\n" % (MUSIC, headers["Content-Type"], 300 << 20)).encode() + body[:-len("\r\n--b--\r\n")])
        s.sendall(b"x" * (30 << 20))
        until(lambda: shelf_size() > 1 << 20, name="for the upload")
        m.kill_part()
        with contextlib.suppress(OSError):
            for _ in range(10):
                s.sendall(b"x" * (1 << 20))
        answer = b""
        with contextlib.suppress(OSError):
            answer = s.recv(4096)
    check("kill -9 during an upload: ends with an error", not answer or answer.startswith(b"HTTP/1.1 502 "), answer[:200])
    killed("kill -9 during an upload", m, before)

    for what, path, wants in ("a download of a file", "/one", "whole"), ("a download as ZIP", "/set", "broken"):
        m.start()
        m.state(RUST)
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
        c.request("GET", "/api/download?path=" + MUSIC + path)
        r = c.getresponse()
        got = r.read(1 << 20)
        m.kill_part()
        try:
            got += r.read()
            how = "whole" if path == "/one" and hashlib.sha256(got).digest() == hashlib.sha256(open(MUSIC + path, "rb").read()).digest() else "bad"
        except (OSError, http.client.HTTPException):
            how = "broken"
        # Go sends a plain file by itself: the end of the part does not touch it
        check("kill -9 during %s: %s" % (what, "comes to its end, whole" if wants == "whole" else "the client sees an error"), how == wants, how)
        del got
        c.close()
        killed("kill -9 during " + what, m, before)

    m.start()
    m.state(RUST)
    out = []
    t = threading.Thread(target=lambda: out.append(post("copy", src=MUSIC + "/one", dst=MUSIC + "/two")))
    t.start()
    until(lambda: shelf_size() > 1 << 20, name="for the copy")
    m.kill_part()
    t.join()
    check("kill -9 during a copy: 502", out[0][0] == 502 and b"restarted this part" in out[0][1], out)
    killed("kill -9 during a copy", m, before)


def five():
    m = Manager()
    for n in range(1, 6):
        check("end %d: it ran before" % n, m.state(RUST) is not None, parts())
        m.kill_part()
        until(lambda: parts() != RUST, 5)
    failed_and_works(m, "five ends", 10, 5)
    m.end()
    m.start()
    check("after a restart of Push Manager: Rust again", m.state(RUST) is not None and not works() and seen() == RUST, parts())
    m.end()


def from_the_start(program, limit, starts):
    m = Manager(program)
    # plugins have one owner: Go only after "failed", 503 until then
    now, plugins = parts(), seen()["plugins"]
    check("%s: Go answers before that, plugins and screen say 503" % program, not works() and {**seen(), "plugins": "go", "screen": "go"} == GO and (plugins == 503 or FAILED in (now, parts())), (works(), plugins, now))
    failed_and_works(m, program, limit, starts)
    m.end()
    gone_soon(program)


def hang():
    m = Manager()
    for n in range(1, 6):
        m.state(RUST)
        m.kill_part(signal.SIGSTOP)
        began = time.time()
        s, text = ask("/api/roots")
        check("hang %d: 502 by the limit of /ping (10 + 5 s)" % n, s == 502 and 13 < time.time() - began < 20, (s, text[:100], time.time() - began))
        until(lambda: parts() != RUST, 5)
        if n < 5:
            check("hang %d: Go answers meanwhile, or the new part" % n, ask("/api/roots")[0] == 200)
    failed_and_works(m, "five hangs", 10, 5)
    m.end()


def memfd():
    m = Manager()
    s = m.state(FAILED, 5)
    check("memfd refused: Go answers all routes", s is not None and not works() and seen() == GO, (parts(), works()))
    lines = [x for x in m.log().splitlines() if "parts:" in x]
    check("memfd refused: one line in the log", len(lines) == 1 and "memfd" in lines[0], lines)
    m.end()


INITD = "/etc/init.d/push-hack-push-manager"


def initd(id, action):
    subprocess.run(["/etc/init.d/push-hack-" + id, action], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def service():
    m = Manager()
    for how in signal.SIGKILL, signal.SIGTERM:
        m.state(RUST)
        m.end(how)
        gone_soon("Push Manager ended by %s" % how.name)
        m.start()
        s = m.state(RUST)
        check("start after %s: ready within 4 s" % how.name, s and s < 4, s)
        print("     Go answered after %.2f s, Rust after %.2f s" % (m.answered, s or -1))
    # In the middle of a copy: the new one waits for the lock of the old one
    big("one", 400)
    t = threading.Thread(target=lambda: post("copy", src=MUSIC + "/one", dst=MUSIC + "/two"))
    t.start()
    until(lambda: shelf_size() > 1 << 20, name="for the copy")
    m.p.kill()
    m.p.wait()
    m.start()
    s = m.state(RUST)
    t.join()
    with contextlib.suppress(RuntimeError):  # the part clears up after it is ready
        until(lambda: not in_shelf(), 10)
    check("start at once after kill -9 in a copy: ready within 4 s, no leftover", s and s < 4 and not in_shelf() and not os.path.exists(MUSIC + "/two"), (s, in_shelf(), os.listdir(MUSIC)))
    check("only one pm-parts", len(left()) == 1, left())
    m.end()
    gone_soon("after TERM")

    shutil.copy(BOX + "/push-manager", OURS + "/push-manager")
    shutil.copy(BOX + "/push-manager.initd", INITD)
    os.chmod(INITD, 0o755)
    initd("push-manager", "start")
    until(lambda: parts() == RUST, 10)
    for n in range(3):
        old = left()
        began = time.time()
        initd("push-manager", "restart")  # stop, 1 s, start
        until(lambda: parts() == RUST and left() and left() != old, 20)
        s = time.time() - began
        check("restart %d by the service script: ready within 4 s, one pm-parts" % (n + 1), s < 5 and len(left()) == 1, (s, left()))  # 1 s of it is the script
    check("after the restarts all routes work, in Rust", not works() and seen() == RUST, works())
    initd("push-manager", "stop")
    gone_soon("stopped by the service script")


def stuck():
    """The part hangs AND Go is killed (ruling to gap 3 of Task 2). The stuck one holds the lock."""
    m = Manager()
    m.state(RUST)
    old = m.part()
    m.kill_part(signal.SIGSTOP)
    m.end(signal.SIGKILL)
    time.sleep(2)
    check("the stuck part is still there", left() == [old], left())
    m.start()
    check("Go answers at once", not works(), works())
    other = []
    end = time.time() + 60
    while time.time() < end:
        if parts() != STARTING:
            other.append(parts())
        time.sleep(0.5)
    check("a minute later it is still `starting`", not other, other[:3])
    check("Go answers files and picture, nobody the plugins and the screen: the stuck one owns them", not works() and seen() == {**GO, "plugins": 503, "screen": 503}, (works(), seen()))
    pauses = re.findall(r"parts: the part before this one still runs .*Next start in (\w+)", m.log())
    check("pauses of 5 s, 10 s, then 30 s", pauses[:3] == ["5s", "10s", "30s"], m.log()[-1500:])
    os.kill(old, signal.SIGKILL)  # as when its drive answers again
    s = m.state(RUST, 45)
    check("without the stuck one: Rust again, by itself", s is not None and not works() and seen() == RUST, parts())
    check("one part, a new one", left() == [m.part()] and m.part() != old, (left(), old))
    print("     Rust after %.0f s" % (s or -1))
    m.end()


# --- updates: bench releases, from a server here ---

OFFER = []


class Releases(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/releases.json":
            data = json.dumps([{"tag_name": "v" + v, "prerelease": True, "draft": False, "html_url": "http://127.0.0.1:8099/", "assets": [
                {"name": os.path.basename(f), "browser_download_url": "http://127.0.0.1:8099/%s/%s" % (v, os.path.basename(f)), "size": os.path.getsize(f)}
                for f in glob.glob("%s/releases/%s/*" % (BOX, v))]} for v in OFFER]).encode()
        else:
            data = open(BOX + "/releases" + self.path, "rb").read()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


class Frozen(threading.Thread):
    """A drive with one file, `one`, whose driver can hang (FUSE)."""

    def __init__(self, at):
        super().__init__(daemon=True)
        os.makedirs(at, exist_ok=True)
        self.at, self.go = at, threading.Event()
        self.go.set()
        self.f = os.open("/dev/fuse", os.O_RDWR)
        if ctypes.CDLL(None, use_errno=True).mount(b"none", at.encode(), b"fuse", 0, b"fd=%d,rootmode=40000,user_id=0,group_id=0,allow_other" % self.f):
            raise OSError(ctypes.get_errno(), "mount")
        self.start()

    def run(self):
        def about(node):
            return struct.pack("<6Q10I", node, 0 if node == 1 else 3, 0, 10**9, 10**9, 10**9, 0, 0, 0, 0o40755 if node == 1 else 0o100644, 1, 0, 0, 0, 4096, 0)
        while True:
            try:
                b = os.read(self.f, 1 << 20)
            except OSError:
                return  # unmounted
            self.go.wait()
            _, what, number, node = struct.unpack_from("<2I2Q", b)
            at = struct.unpack_from("<Q", b, 48)[0] if what in (15, 28) else 0
            if what in (2, 36, 42):
                continue
            error, out = 0, b""
            if what == 26:
                out = struct.pack("<6I", 7, 22, 0, 0, 0, 65536)
            elif what == 1 and b[40:-1] == b"one":
                out = struct.pack("<5Q", 2, 0, 0, 0, 0) + about(2)
            elif what == 1:
                error = -2
            elif what == 3:
                out = struct.pack("<2Q", 0, 0) + about(node)
            elif what in (14, 27):
                out = bytes(16)
            elif what == 15:
                out = b"one"[at:]
            elif what == 28 and not at:
                out = struct.pack("<2Q2I", 2, 1, 3, 8) + b"one" + bytes(5)
            elif what == 17:
                out = struct.pack("<5Q4I", 9, 9, 9, 9, 9, 4096, 255, 4096, 0) + bytes(24)
            elif what not in (18, 25, 28, 29):
                error = -38
            with contextlib.suppress(OSError):
                os.write(self.f, struct.pack("<IiQ", 16 + len(out), error, number) + out)


def frozen():
    """A drive that hangs: all else answers as before. Go is in front, with its own limit of 256."""
    a, b = Frozen("/run/media/a"), Frozen("/run/media/b")
    os.symlink("/run/media/a", MUSIC + "/to-a")
    open(MUSIC + "/song", "w").write("song")
    m = Manager()
    check("Rust answers", m.state(RUST) is not None, parts())
    lists = ["/api/list?path=/run/media/a", "/api/list?path=" + MUSIC + "/to-a"]
    check("the drive is good", all(b"one" in ask(p)[1] for p in lists), [ask(p) for p in lists])
    others = ["/api/list?path=" + MUSIC, "/api/download?path=" + MUSIC + "/song", "/api/stats", "/api/display/screenshot", "/api/display/mirror/frame"]

    def rest(what):
        for path in others:
            began = time.time()
            s, took = ask(path)[0], time.time() - began
            check("%s: %s answers" % (what, path.split("?")[0]), s == 200 and took < 3, (s, took))

    def crowd(n, paths):
        out = []
        for i in range(n):
            threading.Thread(target=lambda p=paths[i % len(paths)]: out.append(ask(p)[0]), daemon=True).start()
        time.sleep(2)
        return out
    part = m.part()
    for n in 26, 200:
        a.go.clear()
        out = crowd(n, lists)
        rest("%d requests for a frozen drive" % n)
        until(lambda: len(out) >= n - 3, 40, "for the 503")
        check("%d requests: those that wait hear 503" % n, set(out) == {503}, out)
        rest("%d requests, 3 stay" % n)
        a.go.set()
        until(lambda: len(out) == n, 20, "for the thaw")
        check("%d requests: the drive is good again" % n, ask(lists[0])[0] == 200, out[-3:])
    a.go.clear()
    b.go.clear()
    out = crowd(60, lists + ["/api/list?path=/run/media/b", "/api/list?path=/run/media", "/api/roots"])
    rest("two frozen drives")
    out2 = []
    for src, dst in ("/run/media/a/one", MUSIC + "/copy"), (MUSIC + "/song", "/run/media/a/x"), ("/run/media/b/one", "/run/media/a/y"):
        threading.Thread(target=lambda s=src, d=dst: out2.append(post("copy", src=s, dst=d)[0]), daemon=True).start()
    time.sleep(1)
    rest("copies from and to them")
    check("a copy on /data works", post("copy", src=MUSIC + "/song", dst=MUSIC + "/song2")[0] == 200)
    a.go.set()
    b.go.set()
    until(lambda: len(out) == 60 and len(out2) == 3, 40, "for the thaw")
    check("all good after it", all(ask("/api/list?path=/run/media/" + d)[0] == 200 for d in "ab") and ask("/api/roots")[0] == 200)
    check("the Rust part has not ended", m.part() == part and parts() == RUST, (part, m.part(), parts()))
    m.end()
    for d in "ab":
        subprocess.run(["umount", "-l", "/run/media/" + d], check=False)


def version():
    with contextlib.suppress(ValueError):
        s, body = ask("/api/status", limit=5)
        return json.loads(body).get("hack_version") if s == 200 else None
    return None


def update(to):
    was = version()
    OFFER.insert(0, to)
    s = None
    until(lambda: ask("/api/update/check", "POST")[0] != 429 or time.sleep(2), 90, "for the minute between two checks")
    st = json.loads(ask("/api/update/status")[1])
    check("%s offers %s" % (was, to), st["available"] and st["latest"]["version"] == to, st)
    s, body = ask("/api/update/apply", "POST", json.dumps({"version": to}))
    check("%s starts the update" % was, s == 202, (s, body))
    pending = "/data/push-hack/update/pending.json"

    def over():
        with contextlib.suppress(ValueError):
            r = json.loads(ask("/api/update/status", limit=5)[1])
            return r.get("result") and r["result"]["version"] == to and not os.path.exists(pending)
    with contextlib.suppress(RuntimeError):
        until(over, 90)
    r = json.loads(ask("/api/update/status")[1])
    log = open("/data/push-hack/logs/update.log").read()
    check("update %s to %s, by the helper of %s" % (was, to, was), version() == to and r["result"]["ok"] and "update to %s works" % to in log, (version(), r, log[-1000:]))
    ask("/api/update/ack", "POST")


def ours():
    return sorted(n for n in os.listdir(OURS) if n != "presets.json")  # the index, also of the old one


def updates():
    os.makedirs("/etc/init.d", exist_ok=True)
    first = "9.0.1-bench"
    for id in "push-manager", "push-catalog":
        os.makedirs(HACKS + "/" + id, exist_ok=True)
        shutil.copy("%s/%s.initd" % (BOX, id), "/etc/init.d/push-hack-" + id)
        os.chmod("/etc/init.d/push-hack-" + id, 0o755)
    shutil.copy("/etc/init.d/push-hack-push-catalog", "/etc/init.d/push-hack-push-display")  # only its number is read
    json.dump(CONFIG, open(OURS + "/hack.json", "w"))
    json.dump({"id": "push-catalog", "name": "Catalog", "version": "0.1.0", "port": 7702, "binary": "push-catalog", "allowed_roots": [], "settings": {"registry": "file:///none"}}, open(HACKS + "/push-catalog/hack.json", "w"))
    subprocess.run("cd /tmp && tar -xzf %s/releases/%s/*.tar.gz && for p in push-manager push-catalog push-display; do mkdir -p %s/$p; cp */$p/* %s/$p/; done" % (BOX, first, HACKS, HACKS), shell=True, check=True)
    open(OURS + "/go-parts", "w").write("# mine\n")
    open(MUSIC + "/song", "w").write("song")
    threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 8099), Releases).serve_forever, daemon=True).start()
    initd("push-catalog", "start")
    initd("push-manager", "start")
    until(lambda: version() == first, 20)
    check("%s has no Rust part" % first, parts() == "no field" and not left(), parts())

    update("9.0.2-bench")
    until(lambda: parts() != STARTING, 20)
    check("after the update: Rust answers", parts() == RUST and not works() and seen() == RUST, (parts(), works()))

    update("9.0.3-bench")
    with contextlib.suppress(RuntimeError):
        until(lambda: parts() == FAILED, 30)
    check("a release whose Rust part ends at once stays, Go answers", version() == "9.0.3-bench" and parts() == FAILED and not works() and seen() == GO, (version(), parts(), works()))
    time.sleep(10)
    check("it stays installed", version() == "9.0.3-bench" and not left(), version())

    update("9.0.4-bench")
    check("back to a release without the Rust part: all works", parts() == "no field" and not left() and not works() and seen() == GO, (parts(), left(), works()))
    check("only an empty files-tmp/ is left", os.listdir(SHELF) == [] and ours() == ["files-tmp", "go-parts", "hack.json", "push-manager", "push-manager.prev"], (ours(), os.listdir(SHELF)))
    check("nothing is lost", open(OURS + "/go-parts").read() == "# mine\n" and open(MUSIC + "/song").read() == "song")
    initd("push-manager", "stop")
    initd("push-catalog", "stop")


# --- Live is stopped, and we die ---
# The made-up Push is in compare/push.py. Who owns the plugins is asked from /api/status: Rust, or Go

def plugins():
    s, body = ask("/api/plugins", limit=10)
    return json.loads(body) if s == 200 else None


def quiet(limit=120):
    """No job, no restart, and a change may begin."""
    def now():
        p = plugins()
        return p and not p["job"]["running"] and not p["restarting"] and post("plugins/remove", id="none")[0] == 404
    until(now, limit, "for the plugins")


def job(route, **body):
    s, text = post("plugins/" + route, **body)
    if s != 200:
        raise RuntimeError("%s: %s %r" % (route, s, text))
    quiet()
    if plugins()["job"]["error"]:
        raise RuntimeError(plugins()["job"]["error"])


def alive():
    """Go of before does not look: Live comes a moment after its start."""
    with contextlib.suppress(RuntimeError):
        until(push.live, 10)
    return push.live()


def rust_owns():
    return "plugins" in (parts() or {}) and (parts() or {})["plugins"] == "rust"


def machine():
    """A Push whose next restart does something of each kind: replaced, out, in, and the user's own copy."""
    drive.kill_all()
    drive.fresh("4g")
    os.makedirs(OURS, exist_ok=True)
    push.reset()
    t = drive.Case()
    cases.push_up(t, scan=False)
    cases.shuffle(t)
    return t


def bundles():
    """{name: hash of the whole bundle}"""
    return {n: push.tree_of(push.VST3 + "/" + n) for n in sorted(os.listdir(push.VST3))}


def cut_at(point, t, m):
    """Restart Live, and wait for this point. Leaves with the program stopped, or about to be killed."""
    held = {"3 the planned note": "guard", "4 in the stop": "stop", "8 in the start": "start"}.get(point)
    count = None
    who = [m.p.pid, *left()]
    if point.startswith("6"):
        count = push.Renames(who, 1, (push.CONFIGS + "/Live 12.4.17",))
    elif point.startswith("7"):
        count = push.Renames(who, int(point.split()[-1]))
    elif held:
        push.hold(held)
    elif point.startswith("8 between"):
        push.switch("start", "fail")
    if post("plugins/restart")[0] != 200:
        raise RuntimeError("no restart")
    if count:
        try:
            return count.stopped.wait(40)
        finally:
            count.end()
    if held:
        push.at(held)
    elif point.startswith("5"):
        push.at_end("stop")
        time.sleep(1)
    elif point.startswith("8 between"):
        until(lambda: push.calls().count("start") == 1, 40)
        time.sleep(1)
    elif point.startswith("9"):
        until(lambda: "start" in push.calls() and push.live(), 40)
    elif point.startswith("10"):
        until(lambda: "start" in push.calls() and push.live() and not os.path.exists(push.MARKER), 40)
    return True


POINTS = ["1 after the answer", "3 the planned note", "4 in the stop", "5 in the pause", "6 the scan flag", *("7 plugins, rename %d" % n for n in range(1, 31)),
          "8 in the start", "8 between two starts", "9 Live is there", "10 the marker is gone"]


def live():
    new, old = push.tree(push.alpha()), push.tree(push.alpha("1"))
    betas = [push.tree({k: v for k, v in b.items() if k.startswith("Beta.vst3")}) for b in (push.beta(), push.plugin("Beta", "B1" * 16, "the user's", kind="effect"))]
    fewer = False
    for point in POINTS:
        if fewer and point.startswith("7 "):
            continue
        for kill in "Go", "Rust", "both":
            t = machine()
            m = Manager(env=t.env)
            quiet()
            if kill != "Go" and not rust_owns():
                break  # only Go here
            job("install", id="alpha")
            job("install", id="beta")
            post("plugins/remove", id="user-lead")
            before = push.live()
            what = "%s, kill -9 of %s" % (point, kill)
            if not cut_at(point, t, m):
                check("%s: there are no more renames" % point, point.startswith("7 ") and int(point.split()[-1]) > 5, point)
                fewer = True
                m.end(signal.SIGKILL)
                break
            began = time.time()
            for pid in {"Go": [m.p.pid], "Rust": left(), "both": [m.p.pid, *left()]}[kill]:
                with contextlib.suppress(ProcessLookupError):
                    os.kill(pid, signal.SIGKILL)
            if kill != "Rust":
                m.p.wait()
            for pid in [m.p.pid] if kill == "Rust" else left():  # Renames froze it: only the other one is dead
                with contextlib.suppress(ProcessLookupError):
                    os.kill(pid, signal.SIGCONT)
            time.sleep(1)
            push.let_go()
            if point.startswith("1 "):
                time.sleep(3)  # nothing may happen
            with contextlib.suppress(RuntimeError):
                until(lambda: push.live() and not os.path.exists(push.MARKER) and not push.helpers(), 30)
            check("%s: Live runs within 30 s, nobody starts Push Manager" % what, push.live(), push.calls())
            check("%s: no marker" % what, not os.path.exists(push.MARKER))
            check("%s: no pm-live and no helper" % what, not push.helpers(), push.helpers())
            check("%s: Live was stopped once at most" % what, push.calls().count("stop") <= 1, push.calls())
            print("     Live was there after %.1f s" % (time.time() - began))
            if push.live():
                time.sleep(4)  # time for a second start, which must not come
                check("%s: one Live and one Push3" % what, len(push.live()) == 2, (push.live(), push.calls()))
            here = push.live()
            if point.startswith("1 "):
                check("%s: Live was never touched" % what, push.live() == before, push.calls())
            if kill != "Rust":
                m.start()
            quiet()
            has = bundles()
            check("%s: after the next start Live runs" % what, alive() and not os.path.exists(push.MARKER), push.calls())
            check("%s: the next start leaves a Live that runs alone" % what, not here or push.live() == here, (here, push.live(), push.calls()))
            check("%s: each plugin is old or new, none is lost" % what, has.get("Alpha.vst3") in (old, new) and has.get("Beta.vst3") in betas, has)
            post("plugins/restart")
            quiet()
            has = bundles()
            rows = {r["id"]: r["phase"] for r in plugins()["rows"]}
            check("%s: one more restart, and all is done" % what, has.get("Alpha.vst3") == new and "Lead.vst3" not in has and rows["alpha"] == rows["beta"] == "ready" and alive(), (has, rows, plugins()["error"]))
            check("%s: the user's files are as before" % what, all(cases.kept(p) == x for p, x in t.mine.items()) and len(os.listdir(push.REPLACED)) == 1, os.listdir(push.REPLACED))
            m.end()
    guard_rows()


def guard_rows():
    """The guard alone, no guard possible, and the service script in the middle."""
    if cases.REPAIRED:
        t = machine()
        m = Manager(env=t.env)
        quiet()
        push.hold("stop")
        post("plugins/restart")
        push.at("stop")
        guards = [p[0] for p in push.helpers()]
        check("one guard while Live is stopped", len(guards) == 1, push.helpers())
        for p in guards:
            os.kill(p, signal.SIGKILL)
        push.let_go()
        quiet()
        check("kill -9 of the guard alone: Live runs", alive() and not os.path.exists(push.MARKER), push.calls())
        rust = rust_owns()  # before the end: then nobody answers
        m.end()
        if not rust:
            t = machine()
            m = Manager(env=t.env)
            quiet()
            os.chmod(m.program, 0)  # /proc/self/exe cannot be started now
            before = push.live()
            post("plugins/restart")
            quiet()
            os.chmod(m.program, 0o755)
            check("no guard possible: Live is not stopped, and the page says why", push.live() == before and plugins()["error"], (push.calls(), plugins()["error"]))
            m.end()
    shutil.copy(BOX + "/push-manager.initd", INITD)
    os.chmod(INITD, 0o755)
    for action in "restart", "stop":
        t = machine()
        json.dump(CONFIG, open(OURS + "/hack.json", "w"))
        shutil.copy(BOX + "/push-manager", OURS + "/push-manager")
        initd("push-manager", "start")
        until(lambda: parts() is not None, 20)
        quiet()
        post("plugins/restart")
        push.at_end("stop")
        initd("push-manager", action)
        with contextlib.suppress(RuntimeError):
            until(lambda: push.live() and not os.path.exists(push.MARKER), 40)
        check("the service script says %s while Live is stopped: Live runs" % action, push.live() and not os.path.exists(push.MARKER), push.calls())
        initd("push-manager", "stop")


def no_windows(rows):
    """An older release does not have the field `windows`. Here it can only be false."""
    return [{k: v for k, v in r.items() if (k, v) != ("windows", False)} for r in rows]


def owners():
    """One owner stages, the next one applies. In all orders."""
    m = Manager()
    kinds = {"an older release": ("older", ""), "go-parts": ("push-manager", "plugins\n")}
    if "plugins" in (parts() or {}):
        kinds["Rust"] = ("push-manager", "")
    m.end()
    ends = {}
    for first in kinds:
        for then in kinds:
            what = "%s, then %s" % (first, then)
            t = machine()
            m = Manager(kinds[first][0], kinds[first][1], env=t.env)
            quiet()
            job("install", id="alpha")
            post("plugins/remove", id="user-lead")
            said = plugins()["rows"]
            m.end()
            m = Manager(kinds[then][0], kinds[then][1], env=t.env)
            quiet()
            now = plugins()["rows"]
            check("%s: the page shows the same" % what, no_windows(now) == no_windows(said), (said, now))
            check("%s: one owner at most" % what, len(push.holders(drive.LOCK)) <= 1, push.holders(drive.LOCK))
            job("install", id="beta")
            post("plugins/restart")
            quiet()
            rows, has = {r["id"]: r["phase"] for r in plugins()["rows"]}, bundles()
            check("%s: Restart Live does what the first one began" % what, has.get("Alpha.vst3") == push.tree(push.alpha()) and "Lead.vst3" not in has and rows["alpha"] == rows["beta"] == "ready" and alive(), (has, rows))
            m.end()
            m = Manager(kinds[first][0], kinds[first][1], env=t.env)  # and back
            quiet()
            check("%s, and back: all is ready" % what, plugins()["rows"] and all(r["phase"] in ("", "ready") for r in plugins()["rows"]) and bundles() == has, plugins()["rows"])
            m.end()
            ends[what] = drive.by_value(push.STATE), has
            check("%s: the user's files are as before" % what, all(cases.kept(p) == x for p, x in t.mine.items()), "")
    one = next(iter(ends.values()))
    check("state.json is the same at the end of each order", all(x == one for x in ends.values()), ends)


def turns():
    """An update and something else at the same moment. The rest of the pairs is in compare/: only a bench
    build knows an address for updates."""
    for name in ("add", "restart", "scan", "Prepare") * 2:
        t = machine()
        for id in "push-manager", "push-catalog":
            os.makedirs(HACKS + "/" + id, exist_ok=True)
            shutil.copy("%s/%s.initd" % (BOX, id), "/etc/init.d/push-hack-" + id)
            os.chmod("/etc/init.d/push-hack-" + id, 0o755)
        shutil.copy("/etc/init.d/push-hack-push-catalog", "/etc/init.d/push-hack-push-display")
        json.dump(CONFIG, open(OURS + "/hack.json", "w"))
        json.dump({"id": "push-catalog", "name": "Catalog", "version": "0.1.0", "port": 7702, "binary": "push-catalog", "allowed_roots": [], "settings": {"registry": "file:///none"}}, open(HACKS + "/push-catalog/hack.json", "w"))
        subprocess.run("cd /tmp && tar -xzf %s/releases/9.0.2-bench/*.tar.gz && for p in push-manager push-catalog push-display; do mkdir -p %s/$p; cp */$p/* %s/$p/; done" % (BOX, HACKS, HACKS), shell=True, check=True)
        shutil.move(push.CATALOG, "/data/catalog")  # the real one, behind one that waits when told
        push.script(push.CATALOG, "#!/bin/sh\ncase $1 in -suspend) WHAT=catalog NAME=catalog\n%s;; esac\nexec /data/catalog \"$@\"\n" % push.SHELL)
        push.script(push.GUARD, push.NOTE)
        OFFER[:] = ["9.0.4-bench"]
        initd("push-catalog", "start")
        initd("push-manager", "start")
        until(lambda: version() == "9.0.2-bench", 20)
        quiet()
        until(lambda: ask("/api/update/check", "POST")[0] != 429 or time.sleep(2), 90)
        check("update and %s: it is offered" % name, json.loads(ask("/api/update/status")[1])["available"])
        push.hold("catalog")
        go, gate, got = threading.Event(), threading.Barrier(2), {}
        body, headers = form("One.vital", push.vital("One"))

        def slowly():
            yield body[:60]
            go.wait(30)
            yield body[60:]

        def other():
            gate.wait()
            got[name] = {"add": lambda: ask("/api/plugins/add", "POST", slowly(), {**headers, "Content-Length": str(len(body))}), "restart": lambda: post("plugins/restart"),
                         "scan": lambda: post("vst3", enabled=True), "Prepare": lambda: post("safestart/prepare")}[name]()

        def new():
            gate.wait()
            got["update"] = ask("/api/update/apply", "POST", json.dumps({"version": "9.0.4-bench"}))
        both = [threading.Thread(target=f) for f in (other, new)]
        for x in both:
            x.start()
        with contextlib.suppress(RuntimeError):  # both got the turn: one of them waits for us
            until(lambda: any(v[0] not in (200, 202) for v in list(got.values())), 10)
        go.set()
        push.let_go()
        for x in both:
            x.join()
        s = {k: v[0] for k, v in got.items()}
        check("update and %s: one gets the turn" % name, s["update"] == 202 and s[name] in (409, "broken") or s["update"] == 409 and s[name] == 200, got)
        print("     %s" % s)
        if s["update"] == 202:
            with contextlib.suppress(RuntimeError):
                until(lambda: version() == "9.0.4-bench" and not os.path.exists("/data/push-hack/update/pending.json"), 90)
            check("update and %s: the update is in" % name, version() == "9.0.4-bench", version())
        else:
            quiet()
        check("update and %s: Live runs, no marker" % name, alive() and not os.path.exists(push.MARKER), push.calls())
        check("update and %s: Live was not stopped by an update" % name, s["update"] != 202 or "stop" not in push.calls(), push.calls())
        initd("push-manager", "stop")
        initd("push-catalog", "stop")


def main(group):
    drive.only_in_box()
    if group in ("live", "owners", "turns"):
        global push, cases
        import push
        push.begin([BOX + "/push-manager", BOX + "/older"])
        drive.PROGRAM = BOX + "/push-manager"
        drive.GO = drive.NEW = False
    os.umask(0o022)
    drive.fresh("2500m")
    os.makedirs(OURS)
    import cases
    cases.framebuf(cases.flat(1))
    cases.mirror(cases.flat(1), seq=2)
    if group == "turns":
        threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 8099), Releases).serve_forever, daemon=True).start()
    try:
        {"go-parts": go_parts, "kill": kill, "five": five, "never": lambda: from_the_start("never", 60, 5), "list": lambda: from_the_start("list", 10, 1),
         "ends": lambda: from_the_start("ends", 20, 5), "hang": hang, "memfd": memfd, "service": service, "stuck": stuck, "frozen": frozen, "updates": updates, "live": live, "owners": owners, "turns": turns}[group]()
    except Exception:
        print(open(LOG, errors="replace").read()[-3000:])
        raise
    panics = re.findall(r".*(?:panic|SIGSEGV).*", open(LOG, errors="replace").read())
    check("no panic", not panics, panics)
    return 1 if BAD else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
