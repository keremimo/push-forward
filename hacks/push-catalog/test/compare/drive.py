"""Comparison test, the part in the container. run.sh starts it:
drive.py run GROUP.I.N           does the I. of N parts of the cases with /program, writes what happened as JSON
drive.py compare CHECK PART...  compares /out/old-PART.json and /out/new-PART.json
"""
import concurrent.futures
import contextlib
import fcntl
import glob
import hashlib
import http.client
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

import serve

PROGRAM = "/program"
WORK = "/work"  # ours, not compared
BASE = "/data/push-hack"
ROOTS = ("/data", "/tmp", "/small", "/boot", "/opt")
CWD = "/small"  # what the programs put there is seen too (install_path without /)
PORT = 7702
# Headers that change what a browser or a client does with an answer
HEADERS = re.compile(r"allow|cache-control|location|content-disposition|access-control-.*")
# Ranges of seconds. COARSE: for what runs beside a lot else
EXACT, COARSE = (1, 4, 8), (4, 8)
# Every shell sets these by itself
SHELL = {"PWD", "OLDPWD", "SHLVL", "_"}
STARTED = set()  # process numbers of the programs we started
BUSY = "Something else is running in Push Catalog."

# Lines of the contract: ours, and what an init script says
LINE = re.compile(r">> |error: |(starting|stopping|start|stop|restart) push-hack-|push-hack-\S+ still running|" + re.escape(BUSY) + "$")


# --- cleaning before comparing. Nothing else is cleaned ---

def lines(text):
    out = [x for x in text.splitlines() if LINE.match(x)]
    out = [re.sub(r"^(error: download failed: \S+).*", r"\1", x) for x in out]
    return [re.sub(r"\(pid \d+\)", "(pid N)", x) for x in out]


def short(text):
    return text if len(text) <= 2000 else "%d letters, sha256 %s" % (len(text), hashlib.sha256(text.encode()).hexdigest())


def clean_body(status, kind, text):
    if kind.startswith("application/json"):
        try:
            v = json.loads(text)
        except ValueError:
            return short(text)
        if isinstance(v, dict) and isinstance(v.get("output"), str):
            v["output"] = lines(v["output"])
        return v
    return lines(text) if status == 502 else short(text)


def how_long(seconds, ranges=EXACT):
    if seconds < ranges[0]:
        return "under %d s" % ranges[0]
    for a, b in zip(ranges, ranges[1:]):
        if seconds < b:
            return "%d to %d s" % (a, b)
    return "longer than %d s" % ranges[-1]


def clean_path(path):  # names from mktemp
    return re.sub(r"(/tmp\.)\w{10}(?=/|$)", r"\1RANDOM", re.sub(r"(/enabled-hacks\.)\w{6}$", r"\1RANDOM", path))


# --- looking ---

def describe(path):
    s = os.lstat(path)
    own = "%d:%d" % (s.st_uid, s.st_gid)
    if stat.S_ISLNK(s.st_mode):
        return "link %s to %s" % (own, clean_path(os.readlink(path)))
    kind = {stat.S_IFDIR: "dir", stat.S_IFREG: "file", stat.S_IFIFO: "pipe", stat.S_IFSOCK: "socket",
            stat.S_IFCHR: "char device", stat.S_IFBLK: "block device"}[stat.S_IFMT(s.st_mode)]
    text = "%s %o %s" % (kind, stat.S_IMODE(s.st_mode), own)
    if kind.endswith("device"):
        return text + " %d,%d" % (os.major(s.st_rdev), os.minor(s.st_rdev))
    if kind != "file":
        return text
    if s.st_nlink > 1:
        text += " names=%d" % s.st_nlink
    with open(path, "rb") as f:
        data = f.read()
    if path.endswith(".pid"):
        return text + (" a process number" if data.strip().isdigit() else " no process number")
    text += " %d bytes sha256 %s" % (len(data), hashlib.sha256(data).hexdigest())
    return text + (" " + repr(data) if len(data) <= 120 else "")  # so that a difference can be read


def below(root):
    for d, dirs, names in os.walk(root):
        for n in dirs + names:
            yield os.path.join(d, n)


def etc_now():
    out = {}
    for p in below("/etc"):
        s = os.lstat(p)
        out[p] = (s.st_mode, s.st_uid, s.st_gid) + (() if stat.S_ISDIR(s.st_mode) else (s.st_size, s.st_mtime_ns, s.st_ino))
    return out


def files():
    """Every path under ROOTS, and what is not as at the start in /etc."""
    found = [(clean_path(p), describe(p)) for r in ROOTS if os.path.lexists(r) for p in [r, *below(r)]]
    now = etc_now()
    found += [(p, describe(p)) for p in now if now[p] != ETC.get(p)]
    found += [(p, "gone") for p in ETC if p not in now]
    out = {}
    for p, what in sorted(found):
        n, name = 1, p
        while name in out:  # more than one from mktemp
            n, name = n + 1, "%s #%d" % (p, n + 1)
        out[name] = what
    return out


def processes():
    """[pid, arguments (zombie: name), zombie] of all but this test."""
    mine, p = {1}, os.getpid()
    while p > 1:
        mine.add(p)
        p = int(open("/proc/%d/stat" % p).read().rsplit(")", 1)[1].split()[1])
    out = []
    for d in glob.glob("/proc/[0-9]*"):
        pid = int(d[6:])
        if pid in mine:
            continue
        with contextlib.suppress(OSError):
            args = open(d + "/cmdline", "rb").read().decode("utf-8", "replace").rstrip("\0").split("\0")
            name, _, rest = open(d + "/stat").read().rpartition(")")
            dead = rest.split()[0] == "Z"
            out.append((pid, name.partition("(")[2] if dead else " ".join(args), dead))
    return out


def others(program):
    """All that runs or is a zombie, without the daemon. Waits for what is just ending."""
    looks, end = [], time.time() + 3
    while len(looks) < 4 or (looks[-4:] != looks[-1:] * 4 and time.time() < end):
        looks.append(sorted(("zombie " if dead else "") + short(clean_path(cmd)) for pid, cmd, dead in processes() if pid != program))
        time.sleep(0.05)
    return looks[-1]


def hack_processes():
    return [(pid, cmd) for pid, cmd, dead in processes() if not dead and ("/hacks/" in cmd or "push-hack-" in cmd)]


def open_files(pid):
    out = {}
    with contextlib.suppress(OSError):
        for n in os.listdir("/proc/%d/fd" % pid):
            with contextlib.suppress(OSError):
                out[int(n)] = re.sub(r":\[\d+\]", "", os.readlink("/proc/%d/fd/%s" % (pid, n)))
    # On a Mac the emulator keeps each program open that led to this one
    return {n: f for n, f in out.items() if not re.match(r"(/usr)?/s?bin/|/program$", f)}


def status(pid):
    """What a process has from the one that started it."""
    d = "/proc/%d/" % pid
    signals = dict(x.split(":\t") for x in open(d + "status").read().splitlines() if x.startswith(("SigIgn", "SigBlk")))
    stats = open(d + "stat").read().rsplit(")", 1)[1].split()
    names = {x.partition("=")[0] for x in open(d + "environ", errors="replace").read().split("\0") if x}
    return {"nice": stats[16], "group": "the program's" if int(stats[2]) in STARTED else "another", "folder": clean_path(os.readlink(d + "cwd")),
            "variables": sorted(names - SHELL), "signals ignored": signals["SigIgn"], "signals blocked": signals["SigBlk"]}


def running():
    """Hacks that run, and whom each PID file names."""
    hacks, by_pid = [], {}
    for pid, cmd in hack_processes():
        by_pid[str(pid)] = cmd
        with contextlib.suppress(OSError):
            hacks.append({"command": cmd, **status(pid), "open": sorted(open_files(pid).values())})
    named = {}
    for f in glob.glob("/var/run/push-hack-*"):
        with contextlib.suppress(OSError):
            named[f] = "a folder" if os.path.isdir(f) else by_pid.get(open(f).read().strip(), "nobody")
    return {"hacks": sorted(hacks, key=json.dumps), "pid files": named}


def settle():
    """Wait for started hacks: ready (cases.py, READY) or ended. While Bash still
    opens file 8 it has more files open for a moment. A process that just becomes
    another program has no arguments for a moment, so one good look is not enough.
    Returns the hacks that did not get there in time."""
    def ready(pid):
        open_now = set(open_files(pid))
        return 8 in open_now and open_now <= {0, 1, 2, 8, 255}
    end, good = time.time() + 10, 0
    while good < 3 and time.time() < end:
        found = processes()
        good = good + 1 if all(dead or cmd for _, cmd, dead in found) and all(ready(pid) for pid, _ in hack_processes()) else 0
        time.sleep(0.03)
    return [] if good == 3 else sorted(cmd for pid, cmd in hack_processes() if not ready(pid)) or ["a process without arguments"]


def steady(look, seconds=5):
    """Wait until `look` gives the same for half a second."""
    end = time.time() + seconds
    last, since = look(), time.time()
    while time.time() - since < 0.5 and time.time() < end:
        time.sleep(0.05)
        now = look()
        if now != last:
            last, since = now, time.time()


def take(f):
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False


def until(what, seconds=20, name=""):
    end = time.time() + seconds
    while not what():
        if time.time() > end:
            raise RuntimeError(("waited too long " + name).strip())
        time.sleep(0.03)


# --- doing ---

class Case:
    def __init__(self):
        self.steps, self.unexpected, self.daemon, self.ends, self.seen, self.unsettled = [], [], None, [], {}, []
        self.env = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root",
                    "SSL_CERT_FILE": WORK + "/ca.pem"}
        self.config = {"port": PORT, "settings": {"registry": serve.HTTP + "/catalog.json"}}
        self.port = PORT

    # folders the program uses in this case
    base = property(lambda self: self.env.get("PUSH_HACK_DIR", BASE))
    initd = property(lambda self: self.env.get("PUSH_HACK_INITD_DIR", "/etc/init.d"))
    rc = property(lambda self: self.env.get("PUSH_HACK_RC_DIR", "/etc"))

    def expect(self, good, what):
        """What the reference must do, else the case does not test what it says."""
        if not good:
            self.unexpected.append(what)

    def on(self):
        return sorted(p[len(self.rc) + 1:] for p in glob.glob(self.rc + "/rc*.d/S*push-hack-*") if os.path.lexists(p))

    def list(self):
        try:
            return open(self.base + "/enabled-hacks", errors="replace").read()
        except OSError:
            return None

    def settle(self):
        self.unsettled += settle()

    def not_settled(self):
        """For a record: what settle() gave up on. Such a record is not reliable."""
        names, self.unsettled = self.unsettled, []
        self.expect(not names, "a hack was not ready in time")
        return {"not settled": names} if names else {}

    def changed(self):
        """Files that are not as at the last look: a later step can hide what one did."""
        before, self.seen = self.seen, files()
        return {p: self.seen.get(p, "gone") for p in sorted({*before, *self.seen}) if self.seen.get(p) != before.get(p)}

    def add(self, name, record, says=(), lacks=(), look=False, **want):
        record = {**record, "enabled-hacks": self.list(), "on": self.on(), **self.not_settled()}
        self.steps.append(dict(record, step=name))
        body = record.get("body")
        got = dict(record, ok=body.get("ok") if isinstance(body, dict) else None)
        for k, v in want.items():
            self.expect(got.get(k) == v, "%s: %s is %r, not %r" % (name, k, got.get(k), v))
        text = json.dumps(record, ensure_ascii=False)

        def said(x):  # x: part of a text, or JSON as Python writes it
            return x in text or json.dumps(x, ensure_ascii=False)[1:-1] in text
        for x in [says] if isinstance(says, str) else says:
            self.expect(said(x), "%s: does not say %r" % (name, x))
        for x in [lacks] if isinstance(lacks, str) else lacks:
            self.expect(not said(x), "%s: says %r" % (name, x))
        if look:
            self.steps[-1]["files changed"] = self.changed()

    def together(self, *todo):
        """(name, function, expectations) at the same time, noted in this order."""
        with concurrent.futures.ThreadPoolExecutor(len(todo)) as pool:
            for (name, _, want), r in zip(todo, [pool.submit(f) for _, f, _ in todo]):
                self.add(name, r.result(), **want)

    def ask(self, path, method="GET", headers=None, host="127.0.0.1", limit=120, timed=False):
        c, start = http.client.HTTPConnection(host, self.port, timeout=limit), time.time()
        try:
            c.request(method, path, headers=headers or {})
            r = c.getresponse()
            kind = r.getheader("Content-Type", "")
            out = {"status": r.status, "type": kind, "body": clean_body(r.status, kind, r.read().decode("utf-8", "replace")),
                   "headers": {k.lower(): v for k, v in sorted(r.getheaders()) if HEADERS.fullmatch(k.lower())}}
        except socket.timeout:
            out = {"status": "no answer in %d s" % limit}
        except (OSError, http.client.HTTPException) as e:
            out = {"status": type(e).__name__}
        finally:
            c.close()
        if timed:
            out["waited"] = how_long(time.time() - start, EXACT if timed is True else timed)
        return out

    def fastest(self, path):
        """Three answers, all compared. The time is the shortest: a busy computer must not count as waiting."""
        answers, times = [], []
        for _ in range(3):
            begin = time.time()
            answers.append(self.ask(path))
            times.append(time.time() - begin)
        return {"answers": answers, "waited": how_long(min(times))}

    def get(self, path, method="GET", headers=None, host="127.0.0.1", **want):
        name = " ".join([method, path, *("%s=%s" % h for h in (headers or {}).items()), *([host] if host != "127.0.0.1" else [])])
        self.add(name, self.ask(path, method, headers, host), **want)

    def post(self, verb, id):
        if not self.daemon:
            self.start()
        return "%s %s" % (verb, id), lambda **k: self.ask("/api/%s?id=%s" % (verb, id), "POST", **k)

    def act(self, verb, id, limit=120, timed=False, **want):
        name, f = self.post(verb, id)
        r = f(limit=limit, timed=timed)
        self.settle()
        self.add(name, r, look=True, **want)

    def asked(self):
        """What the program asked serve.py for so far, and its name."""
        self.add("asked", {"requests": sorted(serve.asked)})

    def run(self, *args, raw=False, timed=False):
        begin = time.time()
        p = subprocess.Popen([PROGRAM, *args], env=self.env, cwd=CWD, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True, errors="replace", start_new_session=True)
        STARTED.add(p.pid)
        try:
            out, err = p.communicate(timeout=120)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            return {"exit": "did not end"}
        r = {"exit": p.returncode, "stdout": out if raw else lines(out), "stderr": lines(err)}
        if timed:
            r["waited"] = how_long(time.time() - begin)
        return r

    def flag(self, *args, raw=False, **want):
        r = self.run(*args, raw=raw)
        self.settle()
        self.add(" ".join(args), r, look=True, **want)

    def start(self, *args, config=True, port=None, **want):
        """The daemon. config: None = no file, text = as it is. Its start is a step too."""
        self.stop()
        self.port = port or PORT
        path = WORK + "/hack.json"
        if config is None:
            path = WORK + "/none.json"
        else:
            with open(path, "w") as f:
                f.write(json.dumps(self.config) if config is True else config)
        if not any(a.lstrip("-").startswith("config") for a in args):
            args = ("-config", path, *args)
        with open(WORK + "/stdout", "w") as out, open(WORK + "/stderr", "w") as err:
            self.daemon = subprocess.Popen([PROGRAM, *args], env=self.env, cwd=CWD, stdin=subprocess.DEVNULL,
                                           stdout=out, stderr=err, start_new_session=True)
        STARTED.add(self.daemon.pid)

        def ready():
            if self.daemon.poll() is not None:
                return True
            for host in "127.0.0.1", "::1":
                with contextlib.suppress(OSError):
                    socket.create_connection((host, self.port), 1).close()
                    return True
        until(ready)
        r = {"exit": self.daemon.poll()}
        r["stdout"], r["stderr"] = (lines(open(WORK + "/" + n, errors="replace").read()) for n in ("stdout", "stderr"))
        if r["exit"] is not None:
            self.daemon = None
        want.setdefault("exit", None)
        self.add(" ".join(["start", *(a for a in args if a != path)]), r, look=True, **want)

    def stop(self):
        """SIGTERM for the daemon. How it ended is compared, but not its exit code: nobody looks at it."""
        if self.daemon:
            code, begin = self.daemon.poll(), time.time()
            if code is not None:
                end = "before SIGTERM, with %d" % code
            else:
                self.daemon.terminate()
                try:
                    self.daemon.wait(5)
                    end = "by itself, " + ("under 1 s" if time.time() - begin < 1 else "1 to 5 s")
                except subprocess.TimeoutExpired:
                    self.daemon.kill()
                    self.daemon.wait()
                    end = "had to be killed"
            self.ends.append(end)
            self.daemon = None

    def power_cut(self):
        """Everything ends at once. /var/run is empty after a start. What is on the disk then is compared."""
        steady(files)  # the server has sent it, but it may not be written yet
        kill_all()
        self.daemon.wait()
        self.daemon = None
        clean_run()
        self.add("power cut", {}, look=True)

    @contextlib.contextmanager
    def lock(self):
        os.makedirs(self.base, exist_ok=True)
        with open(self.base + "/push-catalog.lock", "a") as f:
            until(lambda: take(f), 20, "for the lock")
            yield

    def lock_free(self):
        try:
            with open(self.base + "/push-catalog.lock") as f:
                return "free" if take(f) else "taken"
        except FileNotFoundError:
            return "no file"

    def port_free(self):
        with socket.socket() as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                s.bind(("0.0.0.0", self.port))
                return True
            except OSError:
                return False

    def end(self):
        self.settle()
        out = {**self.not_settled(), "processes": others(self.daemon and self.daemon.pid), "running": running(), "files": files(), "lock": self.lock_free()}
        self.stop()
        out["ends of the program"] = self.ends
        # hacks still run: do they keep something of the program?
        out["processes without the program"] = others(None)
        out["lock without the program"], out["port free"] = self.lock_free(), self.port_free()
        return out


# --- between the cases ---

def kill_all():
    def left():
        found = [pid for pid, _, dead in processes() if not dead]
        for pid in found:
            with contextlib.suppress(OSError):
                os.kill(pid, signal.SIGKILL)
        return not found
    until(left)


def clean_run():
    for p in glob.glob("/var/run/push-hack-*"):
        remove(p)


def remove(p):
    shutil.rmtree(p) if os.path.isdir(p) and not os.path.islink(p) else os.remove(p)


def empty():
    kill_all()
    serve.reset()
    clean_run()
    for r in ROOTS:
        os.makedirs(r, exist_ok=True)
        for n in os.listdir(r):
            remove(os.path.join(r, n))
    for r, mode in ("/data", 0o755), ("/tmp", 0o1777), ("/small", 0o1777):
        os.chown(r, 0, 0)
        os.chmod(r, mode)
    for p in list(below("/etc")):
        if "push-hack" in p and os.path.lexists(p):
            remove(p)


def run(part):
    global ETC
    # Empties /data and more: never outside our container
    if not (os.path.exists("/.dockerenv") and os.path.ismount("/small") and os.path.isfile(PROGRAM) and os.getuid() == 0):
        sys.exit("only for run.sh")
    import cases
    os.umask(0o022)
    os.mkdir(WORK)
    serve.start(WORK)
    ETC = etc_now()
    out = []
    wanted, i, n = part.split(".")
    for group, name, todo in [c for c in cases.ALL if c[0] == wanted][int(i) - 1::int(n)]:
        began = time.time()
        empty()
        STARTED.clear()
        c = Case()
        cases.prepare(c)
        c.changed()  # what is there before the first step
        try:
            todo(c)
            end = c.end()
        except Exception as e:  # reference: test is broken. New program: a difference
            print("%s: %s" % (group, name), traceback.format_exc(), file=sys.stderr)
            c.stop()
            end = {STOPPED: "after step %d %s: %r" % (len(c.steps), c.steps[-1]["step"] if c.steps else "(none)", e)}
        out.append({"case": "%s: %s" % (group, name), "steps": c.steps, "end": end,
                    "unexpected": c.unexpected, "seconds": round(time.time() - began, 1)})
    empty()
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


def compare(check, *parts):
    old, new = ([c for p in parts for c in json.load(open("/out/%s-%s.json" % (n, p)))] for n in ("old", "new"))
    if not old or [c["case"] for c in old] != [c["case"] for c in new]:
        print("not the same cases, or none")
        return 2
    if any(STOPPED in c["end"] for c in old):
        print("the test itself failed with OLD")
        return 2
    if check == "check":
        bad = ["%s | %s" % (c["case"], u) for c in old for u in c["unexpected"]]
        if bad:
            print("the reference does not do what the case says:", *bad, sep="\n")
            return 2
    wanted, groups = {}, {p.split(".")[0] for p in parts}
    for x in open("/out/wanted", encoding="utf-8"):
        x = x.rstrip("\n")
        if not x.strip() or x.startswith("#"):
            continue
        number, _, line = x.partition(" ")
        if not re.fullmatch(r"W\d+", number) or not re.match(r"\w+: ", line):
            print("WANTED: not a line of the test with a W number in front: " + x)
            return 2
        if line.split(":")[0] in groups or len(groups) > 1:  # --only: lines of other groups do not count
            wanted[line] = number
    found, steps = [], 0
    for a, b in zip(old, new):
        steps += len(a["steps"])
        # A case can stop early on one side only: missing steps are differences too
        for i in range(max(len(a["steps"]), len(b["steps"]))):
            sa, sb = (dict(c["steps"][i]) if i < len(c["steps"]) else {} for c in (a, b))
            name = "%d %s" % (i + 1, sa.get("step") or sb.get("step"))
            found += [(a["case"], name, *d) for d in differences(sa, sb)]
        found += [(a["case"], "end", *d) for d in differences(a["end"], b["end"])]
        # What the case expects, and only NEW does not do
        found += [(a["case"], "end", ("unexpected",), ABSENT, u) for u in dict.fromkeys(b["unexpected"]) if u not in a["unexpected"]]
    text = [" | ".join([case, step, json.dumps(".".join(map(str, at)))[1:-1], "old " + json.dumps(o, sort_keys=True),
                        "new " + json.dumps(n, sort_keys=True)]) for case, step, at, o, n in found]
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
        sys.exit(run(sys.argv[2]))
    try:
        code = compare(*sys.argv[2:])
    except Exception:  # Python's own exit code for it is 1, "not the same"
        traceback.print_exc()
        code = 2
    sys.exit(code)
