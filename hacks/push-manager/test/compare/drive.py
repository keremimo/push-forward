"""Comparison test, the part in the container. run.sh starts it:
drive.py run SIDE GO GROUP.I.N  does the I. of N parts of the cases with /box/SIDE, writes what happened
                                as JSON. GO "go": with a file go-parts that says "all"
drive.py compare PART...        compares out/old-PART.json and out/new-PART.json
"""
import concurrent.futures
import contextlib
import datetime
import errno
import hashlib
import http.client
import io
import json
import os
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import time
import traceback
import zipfile
import zlib

BOX = "/box"
MUSIC, MEDIA, OUTSIDE = "/data/Music", "/run/media", "/outside"
HACKS = "/data/push-hack/hacks"
OURS = HACKS + "/push-manager"
SCREEN = HACKS + "/push-display"
ROOTS = ("/data", MEDIA, "/tmp", OUTSIDE)
SYS = ("/sys/module", "/sys/class")
LOG = BOX + "/log"
FAKE = "/fake"  # first in PATH: modprobe
PORT = 7701
OLD_TIME = 1750000000123456789  # of all files the cases make
SHELF = "files-tmp"  # work folder of the Rust part. Itself not compared, what lies in it is
# Say nothing about the answer, or differ for the same JSON
PLAIN = {"date", "content-length", "transfer-encoding", "connection"}
REASONS = {os.strerror(n).lower() for n in errno.errorcode}


def only_in_box():
    """Cases delete, mount and fill disks: never outside a container of run.sh."""
    name = os.environ.get("MANAGER_COMPARE_BOX", "")
    if not (sys.platform == "linux" and os.getuid() == 0 and os.path.exists("/.dockerenv") and os.path.isdir(BOX + "/test")
            and re.match(r"manager-compare-\d+-", name) and name == socket.gethostname()):
        sys.exit("only for run.sh: this deletes files")


# --- cleaning before comparing. Nothing else is cleaned ---

def moment(ns, began):
    return "now" if ns >= began * 1e9 - 2e9 else ns


def parse_time(text):
    m = re.fullmatch(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.(\d{1,9}))?(Z|[+-]\d\d:\d\d)", text)
    if not m:
        return None
    whole = datetime.datetime.fromisoformat(m[1] + m[3].replace("Z", "+00:00"))
    return int(whole.timestamp()) * 10**9 + int((m[2] or "0").ljust(9, "0"))


def same_value(v, began):
    """JSON by value, mod_time as a moment."""
    if isinstance(v, dict):
        out = {k: same_value(x, began) for k, x in v.items()}
        if isinstance(v.get("mod_time"), str):
            ns = parse_time(v["mod_time"])
            out["mod_time"] = "no time: " + v["mod_time"] if ns is None else moment(ns, began)
        return out
    if isinstance(v, list):
        return [same_value(x, began) for x in v]
    return int(v) if isinstance(v, float) and v.is_integer() else v


def error_text(text):
    """System errors count by their status only."""
    reason = re.sub(r" \(os error \d+\)$", "", text.strip()).rpartition(": ")
    # the port of a client is chance
    return "(system error)" if reason[1] and reason[2].lower() in REASONS else short(re.sub(r"->127\.0\.0\.1:\d+", "->client", text))


def short(v):
    text = v if isinstance(v, str) else json.dumps(v, sort_keys=True)
    if len(text) <= 3000:
        return v
    return "%d %s, sha256 %s" % (len(v), "letters" if isinstance(v, str) else "entries", hashlib.sha256(text.encode("utf-8", "surrogateescape")).hexdigest())


def in_range(what, good, value):
    return "there" if good else "%s out of range: %r" % (what, value)


def clean_stats(v):
    """Numbers that change all the time: there, and sensible."""
    def number(x):
        return isinstance(x, (int, float)) and not isinstance(x, bool)
    out = dict(v)
    if "cpu_percent" in v:
        out["cpu_percent"] = in_range("cpu_percent", number(v["cpu_percent"]) and 0 <= v["cpu_percent"] <= 100, v["cpu_percent"])
    if isinstance(v.get("top_procs"), list):
        out["top_procs"] = [dict(p, cpu=in_range("cpu", number(p.get("cpu")) and 0 <= p["cpu"] <= 100, p.get("cpu"))) for p in v["top_procs"]]
    for k in "memory", "disk":  # total stays
        m = v.get(k)
        if isinstance(m, dict) and all(number(m.get(x)) for x in ("total", "used", "free")):
            good = 0 <= m["used"] <= m["total"] and m["used"] + m["free"] == m["total"]
            out[k] = dict(m, used=in_range("used", good, m), free=in_range("free", good, m))
    if "uptime_seconds" in v:
        now = float(open("/proc/uptime").read().split()[0])
        out["uptime_seconds"] = in_range("uptime", number(v["uptime_seconds"]) and now - 30 < v["uptime_seconds"] <= now + 1, v["uptime_seconds"])
    return out


def zip_content(data):
    """Names and contents, sorted."""
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            all = sorted((i.filename, i.file_size, "%08x" % zlib.crc32(z.read(i))) for i in z.infolist())
    except (zipfile.BadZipFile, zlib.error, EOFError, NotImplementedError) as e:
        return "a bad ZIP: %s" % type(e).__name__
    return {"zip": short([" ".join(map(str, x)) for x in all])}


def png(data):
    """(width, height, rows of RGB). Only what Go and Rust write: 8 bit, RGB or RGBA, not interlaced."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("no PNG")
    at, packed, head, ended = 8, [], None, False
    while at < len(data):
        size, kind = int.from_bytes(data[at:at + 4], "big"), data[at + 4:at + 8]
        body = data[at + 8:at + 8 + size]
        if zlib.crc32(kind + body) != int.from_bytes(data[at + 8 + size:at + 12 + size], "big"):
            raise ValueError("wrong sum")
        head = body if kind == b"IHDR" else head
        packed += [body] if kind == b"IDAT" else []
        ended = ended or kind == b"IEND"
        at += 12 + size
    w, h, depth, color = int.from_bytes(head[:4], "big"), int.from_bytes(head[4:8], "big"), head[8], head[9]
    if not ended or depth != 8 or color not in (2, 6) or head[12]:
        raise ValueError("another kind of PNG")
    n = 3 if color == 2 else 4
    raw, line = zlib.decompress(b"".join(packed)), w * n + 1
    if len(raw) != line * h:
        raise ValueError("wrong size")
    rows, before, known = [], bytes(w * n), {}
    for y in range(h):
        how, row = raw[y * line], raw[y * line + 1:(y + 1) * line]
        key = (how, row, before)
        if key not in known:  # most rows come again
            known[key] = unfilter(how, row, before, n)
        before = known[key]
        rows.append(before)
    if n == 4:
        flat = {}
        for r in set(rows):
            if r[3::4].strip(b"\xff"):
                raise ValueError("not opaque")
            out = bytearray(w * 3)
            out[0::3], out[1::3], out[2::3] = r[0::4], r[1::4], r[2::4]
            flat[r] = bytes(out)
        rows = [flat[r] for r in rows]
    return w, h, rows


def unfilter(how, row, up, n):
    if how == 0 or how == 2 and not row.strip(b"\0"):
        return row if how == 0 else up
    out = bytearray(row)
    for i, x in enumerate(row):
        a, b, c = out[i - n] if i >= n else 0, up[i], up[i - n] if i >= n else 0
        if how == 1:
            x += a
        elif how == 2:
            x += b
        elif how == 3:
            x += (a + b) // 2
        else:
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            x += a if pa <= pb and pa <= pc else b if pb <= pc else c
        out[i] = x & 255
    return bytes(out)


def picture(data):
    try:
        w, h, rows = png(data)
    except (ValueError, zlib.error, IndexError, TypeError) as e:
        return "a bad PNG: %s" % e
    return {"picture": "%dx%d" % (w, h), "pixels": hashlib.sha256(b"".join(rows)).hexdigest()}


# --- looking ---

HASHES = {}


def content(path, s):
    key = (s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
    if key not in HASHES:
        sum, first = hashlib.sha256(), b""
        with open(path, "rb") as f:
            at = 0
            while at < s.st_size:  # holes of a big file: not read
                try:
                    at = os.lseek(f.fileno(), at, os.SEEK_DATA) // 65536 * 65536
                except OSError:
                    break
                f.seek(at)
                block = f.read(65536)
                if not block:
                    break
                if block.strip(b"\0"):
                    sum.update(b"%d " % at + block)
                    first = first or block[:80]
                at += len(block)
        HASHES[key] = "sha256 %s" % sum.hexdigest() + (" " + repr(first) if s.st_size <= 80 else "")
    return HASHES[key]


def describe(path, began, parent):
    s = os.lstat(path)
    own = "%d:%d" % (s.st_uid, s.st_gid)
    if stat.S_ISLNK(s.st_mode):
        return "link %s to %s" % (own, os.readlink(path)), s
    kind = {stat.S_IFDIR: "dir", stat.S_IFREG: "file", stat.S_IFIFO: "pipe", stat.S_IFSOCK: "socket",
            stat.S_IFCHR: "char device", stat.S_IFBLK: "block device"}[stat.S_IFMT(s.st_mode)]
    text = "%s %o %s" % (kind, stat.S_IMODE(s.st_mode), own)
    if kind == "dir":
        return text + (" mounted" if parent is not None and s.st_dev != parent else ""), s
    if kind != "file":
        return text, s
    if s.st_nlink > 1:
        text += " names=%d" % s.st_nlink
    return "%s %d bytes time %s %s" % (text, s.st_size, moment(s.st_mtime_ns, began), content(path, s)), s


def files(began, roots=ROOTS):
    """Every path under roots."""
    out, todo = {}, [(r, None) for r in roots if os.path.lexists(r)]
    while todo:
        path, parent = todo.pop()
        try:
            what, s = describe(path, began, parent)
            if path != OURS + "/" + SHELF:
                out[path] = what
            if stat.S_ISDIR(s.st_mode):
                todo += [(path + "/" + n, s.st_dev) for n in os.listdir(path)]
        except (FileNotFoundError, NotADirectoryError):  # just gone
            pass
        except OSError as e:  # a name too long: copy into itself
            out[path] = type(e).__name__ + " %d" % e.errno
    return out


def processes():
    """[pid, parent, name, arguments, zombie] of all but this test."""
    mine, p = {1}, os.getpid()
    while p > 1:
        mine.add(p)
        p = int(open("/proc/%d/stat" % p).read().rsplit(")", 1)[1].split()[1])
    out = []
    for d in filter(str.isdigit, os.listdir("/proc")):
        if int(d) in mine:
            continue
        with contextlib.suppress(OSError):
            args = open("/proc/%s/cmdline" % d, "rb").read().decode("utf-8", "replace").rstrip("\0").replace("\0", " ")
            name, _, rest = open("/proc/%s/stat" % d).read().rpartition(")")
            state, parent = rest.split()[:2]
            out.append((int(d), int(parent), name.partition("(")[2], args, state == "Z"))
    return out


def open_files(top):
    """What the program and all below it keep open under ROOTS."""
    pids, all, out = [top], processes(), []
    for pid in pids:
        pids += [x[0] for x in all if x[1] == pid]
        with contextlib.suppress(OSError):
            for n in os.listdir("/proc/%d/fd" % pid):
                with contextlib.suppress(OSError):
                    f = os.readlink("/proc/%d/fd/%s" % (pid, n))
                    if f.startswith(tuple(r + "/" for r in ROOTS) + ROOTS) and f != OURS + "/" + SHELF:
                        out.append(f)
    return sorted(out)


def until(what, seconds=20, name=""):
    end = time.time() + seconds
    while not what():
        if time.time() > end:
            raise RuntimeError(("waited too long " + name).strip())
        time.sleep(0.01)


# --- doing ---

class Case:
    def __init__(self):
        self.began = time.time()
        self.steps, self.unexpected, self.notes, self.daemon, self.seen, self.ends = [], [], [], None, {}, []
        self.parts, self.part_pid, self.part_ends = {}, None, []
        self.config = {"id": "push-manager", "name": "Push Manager", "version": "0.1.0", "port": PORT, "binary": "push-manager",
                       "allowed_roots": [MUSIC, MEDIA],
                       "settings": {"max_upload_size_mb": 512, "show_hidden_files": False, "read_only": False}}
        # Not UTC: a time without its offset is seen
        self.env = {"PATH": FAKE + ":/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "TZ": "America/St_Johns"}

    # -- files of the case --

    def write(self, path, data=b"", mode=0o644, owner=(1000, 100), when=OLD_TIME):
        self.folder(os.path.dirname(path))
        with open(path, "wb") as f:
            f.write(data if isinstance(data, bytes) else data.encode())
        self.finish(path, mode, owner, when)

    def finish(self, path, mode=0o644, owner=(1000, 100), when=OLD_TIME):
        os.chown(path, *owner)
        os.chmod(path, mode)
        os.utime(path, ns=(when, when))

    def folder(self, path, mode=0o755, owner=(1000, 100)):
        if not os.path.isdir(path):
            self.folder(os.path.dirname(path))
            os.mkdir(path)
            os.chown(path, *owner)
            os.chmod(path, mode)

    def link(self, path, to):
        self.folder(os.path.dirname(path))
        os.symlink(to, path)

    def drive(self, name, size="64m"):
        """A USB drive that is plugged in."""
        path = MEDIA + "/" + name
        os.mkdir(path)
        mount(path, size, 0o755)
        return path

    # -- records --

    def expect(self, good, what):
        """What every good program does, else the case does not test what it says."""
        if not good:
            self.unexpected.append(what)

    def must(self, what, good, detail="", part=None):
        """A rule that holds however the times fall. The old program may break it, the new one never.
        part: a rule that only the Rust part keeps. Go breaks it by chance, so it is a note there."""
        if not good:
            self.notes.append("%s: NO %s" % (what, detail))
        self.steps.append({"step": "must: " + what, "holds": "yes" if good or part and self.parts.get(part) != "rust" else "no"})

    def changed(self):
        """Files that are not as at the last look."""
        before, self.seen = self.seen, files(self.began)
        out = {p: self.seen.get(p, "gone") for p in sorted({*before, *self.seen}) if self.seen.get(p) != before.get(p)}
        if len(out) <= 150:
            return out
        text = json.dumps(out, sort_keys=True).encode()
        return {"%d paths" % len(out): "sha256 " + hashlib.sha256(text).hexdigest(), **dict(list(out.items())[:5])}

    def calm(self):
        """Wait until the program has closed and removed what belongs to an answer. A handed over file
        that nobody fetched closes after 5 s."""
        end = time.time() + 7
        while time.time() < end and self.daemon and self.daemon.poll() is None and (
                open_files(self.daemon.pid) or any(n.startswith("multipart-") for n in os.listdir("/tmp")) or self.shelf()):
            time.sleep(0.02)

    def shelf(self):
        try:
            return os.listdir(OURS + "/" + SHELF)
        except OSError:
            return []

    def add(self, name, record, says=(), lacks=(), **want):
        self.calm()
        record = dict(record, step=name)
        record["files changed"] = self.changed()
        record["open files"] = open_files(self.daemon.pid) if self.daemon else []
        self.steps.append(record)
        for k, v in want.items():
            self.expect(record.get(k) == v, "%s: %s is %r, not %r" % (name, k, record.get(k), v))
        text = json.dumps(record.get("body"), ensure_ascii=False)
        for x in [says] if isinstance(says, str) else says:
            self.expect(x in text, "%s: does not say %r" % (name, x))
        for x in [lacks] if isinstance(lacks, str) else lacks:
            self.expect(x not in text, "%s: says %r" % (name, x))
        return record

    def together(self, *todo):
        """(name, function) at the same time, noted in this order."""
        with concurrent.futures.ThreadPoolExecutor(len(todo)) as pool:
            for (name, _), r in list(zip(todo, [pool.submit(f) for _, f in todo])):
                self.add(name, r.result())

    # -- requests --

    def connect(self, limit=20):
        if not self.daemon:
            self.start()
        return socket.create_connection(("127.0.0.1", PORT), limit)

    def head(self, path, method="GET", headers=None, length=None):
        lines = {"Host": "push.local:%d" % PORT, **({} if length is None else {"Content-Length": length}), **(headers or {})}
        path = path if isinstance(path, bytes) else path.encode()
        return method.encode() + b" " + path + b" HTTP/1.1\r\n" + "".join("%s: %s\r\n" % x for x in lines.items()).encode() + b"\r\n"

    def answer(self, s, method="GET", path="", raw=False):
        """Read one answer. raw: (status, headers, bytes) and nothing cleaned."""
        end = time.time() + 100
        try:
            r = http.client.HTTPResponse(s, method=method)
            r.begin()
        except socket.timeout:
            return "no answer" if raw else {"status": "no answer in %d s" % s.gettimeout()}
        except (OSError, http.client.HTTPException) as e:
            return "no answer" if raw else {"status": "connection closed" if isinstance(e, (ConnectionError, http.client.RemoteDisconnected)) else type(e).__name__}
        kind, data, sum, size, broken = r.getheader("Content-Type", ""), [], 0, 0, False
        try:
            while True:
                block = r.read(1 << 20)
                if not block:
                    break
                if time.time() > end:  # drop by drop
                    raise socket.timeout()
                size += len(block)
                if size <= 100 << 20:
                    data.append(block)
                sum = zlib.crc32(block, sum)
            broken = method != "HEAD" and bool(r.length)
        except (OSError, http.client.HTTPException):
            broken = True
        data = b"".join(data) if size <= 100 << 20 else b""
        if raw:
            return r.status, r.headers, None if broken else data
        headers = {}
        for k, v in r.getheaders():
            k = k.lower()
            if k == "last-modified":
                v = moment(int(datetime.datetime.strptime(v, "%a, %d %b %Y %H:%M:%S GMT").replace(tzinfo=datetime.timezone.utc).timestamp()) * 10**9, self.began)
            if k not in PLAIN or k == "content-length" and "/api/download" in str(path) and r.status < 400 and kind != "application/zip":
                headers.setdefault(k, []).append(v)
        out = {"status": r.status, "headers": {k: v[0] if len(v) == 1 else v for k, v in sorted(headers.items())}}
        if broken:
            out["body"] = "breaks off"  # how much came is chance
        elif kind.startswith("application/json"):
            try:
                v = json.loads(data)
                out["body"] = same_value(clean_stats(v) if "/api/stats" in str(path) and isinstance(v, dict) else v, self.began)
                if len(json.dumps(out["body"])) > 3000:
                    out["body"] = short(out["body"])
            except ValueError:
                out["body"] = "bad JSON: " + short(data.decode("utf-8", "replace"))
        elif kind == "application/zip":
            out["body"] = zip_content(data) if method != "HEAD" else ""
        elif kind == "image/png" and data and "/api/display" in str(path):
            out["body"] = picture(data)
        elif kind.startswith("text/plain") and r.status >= 400:
            out["body"] = error_text(data.decode("utf-8", "replace"))
        elif size > 2000 or b"\0" in data:
            out["body"] = "%d bytes, sum %08x" % (size, sum)
        else:
            out["body"] = data.decode("utf-8", "backslashreplace")
        return out

    def ask(self, path, method="GET", body=None, headers=None, limit=20, raw=False):
        if isinstance(body, (dict, list)):
            body = json.dumps(body).encode()
        with self.connect(limit) as s:
            with contextlib.suppress(OSError):  # the program may answer before all is sent, and close
                s.sendall(self.head(path, method, {"Connection": "close", **(headers or {})}, None if body is None else len(body)))
                for at in range(0, len(body or b""), 1 << 20):
                    s.sendall(body[at:at + (1 << 20)])
            return self.answer(s, method, path, raw)

    def do(self, path, method="GET", body=None, headers=None, limit=20, name=None, **want):
        text = path.decode("latin-1") if isinstance(path, bytes) else path
        what = "" if body is None else " " + (json.dumps(body) if isinstance(body, (dict, list)) else "%d bytes" % len(body))
        name = name or " ".join([method, text + (what if len(what) < 200 else ""), *("%s=%s" % h for h in (headers or {}).items())])
        return self.add(name, self.ask(path, method, body, headers, limit), **want)

    def post(self, route, body, **more):
        return self.do("/api/" + route, "POST", body, **more)

    def handled(self, route):
        """How often the program has logged the end of a request. For a client that is gone."""
        return len(re.findall(r" /api/%s \S+$" % route, open(LOG, errors="replace").read(), re.M))

    # -- the program --

    def start(self, wait=True, text=None):
        """text: hack.json as it is."""
        self.stop()
        self.folder(OURS)
        with open(OURS + "/hack.json", "w") as f:
            f.write(json.dumps(self.config) if text is None else text)
        if GO:
            with open(OURS + "/go-parts", "w") as f:
                f.write("all\n")
        with open(LOG, "a") as log:
            self.daemon = subprocess.Popen([PROGRAM, "-config", OURS + "/hack.json"], env=self.env, cwd="/", stdin=subprocess.DEVNULL,
                                           stdout=log, stderr=log, start_new_session=True)

        def ready():
            if self.daemon.poll() is not None:
                return True
            with contextlib.suppress(OSError):
                socket.create_connection(("127.0.0.1", PORT), 1).close()
                return True
        until(ready, name="for the port")
        if self.daemon.poll() is not None:
            code, self.daemon = self.daemon.returncode, None
            self.changed()
            self.steps.append({"step": "start", "ends with": code})
            return
        # Go answers until the Rust part is there: then the test would only see Go
        with contextlib.suppress(RuntimeError):
            until(lambda: "starting" not in self.which().values(), 15)
        self.parts, self.part_pid = self.which(), self.part()
        with contextlib.suppress(RuntimeError):  # index of the presets: it writes a file
            until(lambda: "presets: indexed" in open(LOG, errors="replace").read(), 5)
        self.changed()

    def which(self):
        """Who answers: field `parts` of /api/status. {}: a program without a Rust part."""
        with socket.create_connection(("127.0.0.1", PORT), 10) as s:
            s.sendall(self.head("/api/status", headers={"Connection": "close"}))
            r = self.answer(s, raw=True)
        parts = json.loads(r[2]).get("parts") if r[0] == 200 and r[2] else None
        return parts if isinstance(parts, dict) else {}

    def part(self):
        return sorted(p[0] for p in processes() if p[1] == self.daemon.pid and p[2] == "pm-parts")

    def part_state(self):
        """The Rust part must live all the time: after its end Go answers, and nobody would see it."""
        now = self.which()
        if GO:
            return "as asked" if "rust" not in now.values() and not self.part() else "NOT all by Go, in spite of go-parts"
        if now != self.parts or self.part() != self.part_pid:
            return "THE RUST PART ENDED in the middle of the case"
        if {"starting", "failed"} & set(now.values()):
            return "THE RUST PART DID NOT START"
        return "as asked"

    def stop(self):
        if self.daemon:
            code, begin = self.daemon.poll(), time.time()
            if code is not None:
                end = "BEFORE SIGTERM, with %d" % code
            else:
                state = "no answer"
                with contextlib.suppress(Exception):
                    state = self.part_state()
                self.part_ends.append(state)
                self.daemon.terminate()
                try:
                    self.daemon.wait(5)
                    end = "by itself, " + ("under 2 s" if time.time() - begin < 2 else "2 to 5 s")
                except subprocess.TimeoutExpired:
                    self.daemon.kill()
                    self.daemon.wait()
                    end = "had to be killed"
            self.ends.append(end)
            self.daemon = None
            time.sleep(0.05)
            with contextlib.suppress(RuntimeError):  # 1 s is the limit of the plan
                until(lambda: not self.part_left(), 1)
            if self.part_left():
                self.ends.append("PART OF THE PROGRAM STILL RUNS")

    def part_left(self):
        return [p for p in processes() if p[2] == "pm-parts" and not p[4]]

    def end(self):
        self.calm()
        out = {"files changed": self.changed(), "open files": open_files(self.daemon.pid) if self.daemon else []}
        self.stop()
        out["who answered"], out["ends of the program"] = self.part_ends, self.ends
        out["files changed by the end"] = self.changed()
        out["panics"] = len(re.findall(r"panic|SIGSEGV|DATA RACE", open(LOG, errors="replace").read()))
        return out


# --- between the cases ---

def mount(path, size, mode):
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=%s,mode=%o" % (size, mode), "box", path], check=True)


def mounted():
    """Mounts under ROOTS and SYS, the innermost first."""
    all = [re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), x.split()[1]) for x in open("/proc/self/mounts")]
    return [p for p in reversed(all) if p.startswith(tuple(r + "/" for r in ROOTS + SYS)) or p in ROOTS + SYS]


def kill_all():
    def left():
        found = [p[0] for p in processes() if not p[4]]
        for pid in found:
            with contextlib.suppress(OSError):
                os.kill(pid, signal.SIGKILL)
        return not found
    until(left)


def fresh(data):
    """New, empty disks. /data has the size `data`."""
    only_in_box()
    kill_all()
    for p in mounted():
        subprocess.run(["umount", "-l", p], check=True)
    for r, size, mode in ("/data", data, 0o755), (MEDIA, "64m", 0o755), ("/tmp", "1500m", 0o1777), (OUTSIDE, "64m", 0o755), *((s, "1m", 0o755) for s in SYS):
        os.makedirs(r, exist_ok=True)
        mount(r, size, mode)
    os.makedirs(MUSIC)
    os.chown(MUSIC, 1000, 100)  # ableton, as on a Push
    shutil.rmtree(FAKE, ignore_errors=True)
    os.mkdir(FAKE)
    HASHES.clear()
    open(LOG, "w").close()


def network():
    """An address of our own (192.0.2.7), without any connection: /api/stats shows it."""
    import fcntl
    import struct

    def attribute(kind, data):
        return struct.pack("HH", 4 + len(data), kind) + data + b"\0" * (-len(data) % 4)
    body = bytes(16) + attribute(3, b"box0\0") + attribute(18, attribute(1, b"dummy"))
    with socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 0) as s:
        s.send(struct.pack("IHHII", 16 + len(body), 16, 0x605, 1, 0) + body)  # RTM_NEWLINK, create, answer
        failed = -struct.unpack("i", s.recv(4096)[16:20])[0]
    if failed:
        raise OSError(failed, "no network card for the test: " + os.strerror(failed))
    with socket.socket() as s:
        fcntl.ioctl(s, 0x8916, struct.pack("16sHH4s8x", b"box0", 2, 0, socket.inet_aton("192.0.2.7")))
        fcntl.ioctl(s, 0x8914, struct.pack("16sH14x", b"box0", 1))


def run(side, go, part):
    global PROGRAM, GO
    only_in_box()
    PROGRAM, GO = "%s/%s/push-manager" % (BOX, side), go == "go"
    import cases
    os.umask(0o022)
    network()
    out = []
    wanted, i, n = part.split(".")
    for group, name, data, todo in [c for c in cases.ALL if c[0] == wanted][int(i) - 1::int(n)]:
        began = time.time()
        fresh(data)
        c = Case()
        try:
            todo(c)
            end = c.end()
        except Exception as e:  # OLD: test is broken. NEW: a difference
            print("%s: %s" % (group, name), traceback.format_exc(), open(LOG, errors="replace").read()[-3000:], sep="\n", file=sys.stderr)
            with contextlib.suppress(Exception):
                c.stop()
            end = {STOPPED: "after step %d %s: %r" % (len(c.steps), c.steps[-1]["step"] if c.steps else "(none)", e)}
        out.append({"case": "%s: %s" % (group, name), "steps": c.steps, "end": end, "unexpected": c.unexpected, "notes": c.notes,
                    "parts": c.parts, "seconds": round(time.time() - began, 1)})
    fresh("1m")
    json.dump(out, sys.stdout, indent=1)


# --- comparing ---

ABSENT = "(nothing)"
STOPPED = "the case could not go on"


def differences(old, new, at=()):
    if isinstance(old, dict) and isinstance(new, dict):
        for k in [*old, *(k for k in new if k not in old)]:
            yield from differences(old.get(k, ABSENT), new.get(k, ABSENT), (*at, k))
    elif isinstance(old, list) and isinstance(new, list) and len(old) == len(new) and any(isinstance(x, dict) for x in old):
        for i, (a, b) in enumerate(zip(old, new)):
            yield from differences(a, b, (*at, i))
    elif type(old) is not type(new) or old != new:
        yield at, old, new


def who(cases):
    """Whose code answered, for the reader."""
    all = sorted({", ".join("%s: %s" % x for x in sorted(c["parts"].items())) or "Go (no Rust part)" for c in cases if c["parts"] or c["steps"]})
    return " / ".join(all)


def compare(*parts):
    old, new = ([c for p in parts for c in json.load(open("%s/out/%s-%s.json" % (BOX, n, p)))] for n in ("old", "new"))
    if not old or [c["case"] for c in old] != [c["case"] for c in new]:
        print("not the same cases, or none")
        return 2
    bad = ["%s | %s" % (c["case"], c["end"][STOPPED]) for c in old if STOPPED in c["end"]] + \
          ["%s | %s" % (c["case"], u) for c in old for u in c["unexpected"]]
    if bad:
        print("the test itself failed with OLD:", *bad, sep="\n")
        return 2
    print("OLD answers by %s\nNEW answers by %s" % (who(old), who(new)))
    wanted, groups = {}, {p.split(".")[0] for p in parts}
    for x in open(BOX + "/out/wanted", encoding="utf-8"):
        x = x.rstrip("\n")
        if not x.strip() or x.startswith("#"):
            continue
        number, _, line = x.partition(" ")
        if not re.fullmatch(r"[FG]\d+", number) or not re.match(r"\w+: ", line):
            print("WANTED: not a line of the test with an F or G number in front: " + x)
            return 2
        if line.split(":")[0] in groups:  # --only: lines of other groups do not count
            wanted[line] = number
    found, steps = [], 0
    for a, b in zip(old, new):
        steps += len(a["steps"])
        # A case can stop early on one side only: missing steps are differences too
        for i in range(max(len(a["steps"]), len(b["steps"]))):
            sa, sb = (dict(c["steps"][i]) if i < len(c["steps"]) else {} for c in (a, b))
            if "holds" in sa:  # a rule: never excused by OLD
                sa["holds"] = "yes"
            name = "%d %s" % (i + 1, sa.get("step") or sb.get("step"))
            found += [(a["case"], name, *d) for d in differences(sa, sb)]
        found += [(a["case"], "end", *d) for d in differences(a["end"], b["end"])]
        # What the case expects, and only NEW does not do
        found += [(a["case"], "end", ("unexpected",), ABSENT, u) for u in dict.fromkeys(b["unexpected"])]
        # Both sides the same is no excuse
        for c, n in (a, "OLD"), (b, "NEW"):
            alarm = [x for x in c["end"].get("who answered", []) + c["end"].get("ends of the program", []) if re.search("[A-Z]{4}", x)]
            if alarm and (n == "OLD" or a["end"] == b["end"]):
                print("%s %s | %s" % (n, c["case"], "; ".join(alarm)))
                return 2
    text = [" | ".join([case, step, json.dumps(".".join(map(str, at)))[1:-1], "old " + json.dumps(o, sort_keys=True),
                        "new " + json.dumps(n, sort_keys=True)]) for case, step, at, o, n in found]
    for n, side in ("OLD", old), ("NEW", new):
        for c in side:
            for x in c["notes"]:
                print("NOTE %s %s | %s" % (n, c["case"], x))
    extra = [x for x in text if x not in wanted]
    missing = [n + " " + x for x, n in wanted.items() if x not in text]
    for x in extra:
        print("DIFFERENT " + x)
    for x in missing:
        print("WANTED, BUT NOT SEEN " + x)
    print("%s: %d cases, %d steps, %d wanted differences, %d others, %d wanted but not seen" % (
        "FAIL" if extra or missing else "PASS", len(old), steps, len(text) - len(extra), len(extra), len(missing)))
    return 1 if extra or missing else 0


if __name__ == "__main__":
    if sys.argv[1] == "run":
        sys.modules["drive"] = sys.modules["__main__"]  # cases.py: the same one
        sys.exit(run(*sys.argv[2:]))
    try:
        code = compare(*sys.argv[2:])
    except Exception:  # Python's own exit code for it is 1, "not the same"
        traceback.print_exc()
        code = 2
    sys.exit(code)
