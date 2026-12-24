"""The made-up Push for the plugin cases: Live with its script, launcher and settings, Live's plugin
database, plugins that really load, and an https server for the recipes. In a container only.
A real Live, a real plugin and a power cut are not here."""
import contextlib
import ctypes
import json
import os
import re
import resource
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time

import drive
from made import FILES, GO_ON, HEARD, HOW, SURGE, VITAL, S, alpha, beta, certificate, compile, deb, fxp, link, list_of_plugins, packages, plain, plugin, recipes, serve, tarred, tree, tree_of, vital, vstpreset, zipped

drive.only_in_box()
# S: switches and what the scripts note. Never compared
P = "/data/push-hack/plugins"
MARKER, STATE, REPLACED = P + "/live-stopped", P + "/state.json", P + "/replaced"
VST3 = "/data/.vst3"
CONFIGS = "/data/.config/Ableton"
LIBRARY = "/data/Music/Ableton/User Library"
PRESETS = LIBRARY + "/Plugin Presets"
RACKS = {"instr": LIBRARY + "/Presets/Instruments/Plugins", "audiofx": LIBRARY + "/Presets/Audio Effects/Plugins"}
DB = "/data/.local/share/Ableton/Live Database/Live-plugins-1.db"
GUARD = drive.SCREEN + "/start-guard"
CATALOG = drive.HACKS + "/push-catalog/push-catalog"

# Launcher, Push3 and Live as in /proc on a Push: same arguments, same name, kill -9 ends all.
# The launcher starts the others a moment later: "start" has said 0 by then
PROGRAMS = r"""
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>
static void run(char *a, char *b, char *c) { if (!fork()) { execl(a, a, b, c, (char *)0); _exit(1); } }
int main(int n, char **v) {
    char *name = strrchr(v[0], '/') + 1;
    if (!strcmp(name, "XPython3Exe")) {
        usleep(200000);
        run("/opt/push3/Push3", "--use-native-sentry", 0);
        run("/opt/push3/Live", "--crashpad-fd", "5");
    } else if (!strcmp(name, "Live")) {
        prctl(PR_SET_NAME, "MainThread");
        run("/opt/push3/Ableton Index", "--of-live", 0);
    }
    for (;;) pause();
}
"""

# How a script waits and fails when told: files in S. how-WHAT: one word for each call
SHELL = r"""
S=/box/push
echo "$NAME" >>$S/calls
date +%s.%N >$S/time-$WHAT
how=ok
if [ -s $S/how-$WHAT ]; then how=$(head -n 1 $S/how-$WHAT); sed -i 1d $S/how-$WHAT; fi
if [ -e $S/hold-$WHAT ]; then : >$S/at-$WHAT; while [ -e $S/hold-$WHAT ]; do sleep 0.02; done; fi
"""

INIT = r"""#!/bin/bash
# Stands for /etc/init.d/push3 of AbletonOS: start says 0 as soon as the launcher has forked, 1 when
# it runs already. stop: kill -9 of the launcher and all below it
WHAT=$1 NAME=$1
""" + SHELL + r"""
GUARD=/data/push-hack/hacks/push-display/start-guard
below() { local p; for p in $(cat /proc/$1/task/$1/children 2>/dev/null); do below $p; echo $p; done; }
case $1 in
start)
    [ ! -s $GUARD ] || timeout 3 sh /data/push-hack/hacks/push-display/start-guard >/dev/null 2>&1 # push_hook
    case $how in
        fail) echo "no launcher"; echo "for the test" >&2; exit 1 ;;
        nothing) exit 0 ;;
        hang) sleep 1000 ;;
        child) sleep 1000 & ;; # keeps our output open
    esac
    p=$(cat $S/pid 2>/dev/null)
    [ -z "$p" ] || ! kill -0 $p 2>/dev/null || exit 1 # it runs
    exec start-stop-daemon -b --pidfile $S/pid -c ableton -m -S --exec /opt/push3/XPython3Exe -- /opt/push3/push3-launcher.pyc ;;
stop)
    case $how in
        fail) echo "cannot stop"; exit 1 ;;
        hang) sleep 1000 ;;
    esac
    p=$(cat $S/pid 2>/dev/null)
    [ -z "$p" ] || kill -9 $(below $p) $p 2>/dev/null
    rm -f $S/pid
    [ $how != gone ] || { echo "a complaint"; exit 1; }
    exit 0 ;;
esac
"""

NOTE = '#!/bin/sh\nWHAT=guard NAME="guard $*"\n' + SHELL + "[ $how != hang ] || sleep 1000\n"
HACKS_OFF = '#!/bin/sh\nWHAT=catalog NAME="catalog $*"\n' + SHELL + "[ $how != fail ] || { echo 'one hack stays'; exit 1; }\n"
# In front of the helper, for Go and for Rust: both find python3 by this PATH
PYTHON = r"""#!/bin/sh
for WHAT in "$@"; do case $WHAT in unpack|scan|convert|digests|try|info|db) break ;; esac; done
S=/box/push
if [ -e $S/hold-$WHAT ]; then : >$S/at-$WHAT; while [ -e $S/hold-$WHAT ]; do sleep 0.02; done; fi
exec /usr/bin/python3 "$@"
"""


# --- once in each container ---

def install():
    """The machine. Ends with a new start of the test: this process has the old C library."""
    shutil.rmtree(S, ignore_errors=True)
    os.makedirs(S + "/classes")
    os.chmod(S, 0o777)
    os.chmod(drive.BOX, 0o755)
    subprocess.run(["useradd", "-u", "1000", "-g", "100", "-M", "-d", "/data", "ableton"], check=True)
    os.makedirs("/opt/push3")
    compile(PROGRAMS, "/opt/push3/Live", "-static")
    for n in "Push3", "XPython3Exe", "Ableton Index":
        shutil.copy("/opt/push3/Live", "/opt/push3/" + n)
    open("/opt/push3/push3-launcher.pyc", "w").close()
    script("/etc/init.d/push3", INIT)
    script("/usr/local/bin/python3", PYTHON)
    certificate()
    newer_libc()
    os.environ["BOX_IS_A_PUSH"] = "1"
    os.execv("/usr/bin/python3", ["python3", "-B", *sys.argv])


def begin(programs=()):
    """programs: copies of Push Manager that get the recipes of the test."""
    if "BOX_IS_A_PUSH" not in os.environ:
        install()
    packages()
    recipes(programs)
    serve()


def script(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, 0o755)


def newer_libc():
    """livedevice.so is made for the libc of the Push (2.35). run.sh brings one that is new enough.
    One rename for each file and no new program between them: half of it would run nothing."""
    top = drive.BOX + "/libc"
    for d in "/lib64", "/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu":
        for n in os.listdir(top):
            if os.path.lexists(d + "/" + n):
                shutil.copy(top + "/" + n, d + "/.new")
                os.chmod(d + "/.new", 0o755)
                os.replace(d + "/.new", d + "/" + n)


# --- for each case ---

def reset():
    """Switches as at the start. Edit live is off for all plugins of the test: Go has no such thing, and the
    rows, files and renames are those of the plugins alone. Its own tests are in Rust."""
    names = ["Alpha", "Bad", "Below", "Beta", "Beta FX", "Ends", "Gamma", "Hack", "Hangs", "Lead", "Mine", "Old", "Other", "Säge Ω 2", "W", *("Many %02d" % i for i in range(100))]
    os.makedirs(P, exist_ok=True)
    with open(P + "/links.json", "w") as f:
        json.dump({"off": [n + ".vst3" for n in names]}, f)
    for n in os.listdir(S):
        if re.match("(hold|at|how|time)-|calls$|pid$", n):
            os.remove(S + "/" + n)
    HOW.clear()
    HEARD.clear()
    GO_ON.clear()


def preferences(live="12.4", scan=True):
    """Both layouts, with other bytes around, as Live writes them."""
    mark, flag = b"\x0fVst3Preferences", b"\1" if scan else b"\0"
    if live == "12.3":
        return b"\xab\x1e\x56\x78" + bytes(range(256)) + mark + struct.pack("<I", 4) + b"schema of old" + bytes(40) + mark + struct.pack("<I", 4) + flag + b"\1\0\0tail" + bytes(99)
    names = b"".join(struct.pack("<I", len(n)) + n.encode("utf-16-le") for n in ("AreSystemPathsEnabled", "IsCustomPathEnabled", "CustomPath"))
    return b"\xab\x1e\x56\x78" + bytes(range(256)) + mark + struct.pack("<I", 3) + names + bytes(40) + mark + struct.pack("<I", 3) + flag + b"\0\0tail" + bytes(99)


def database(t, rows, how=""):
    """Live's list. rows and how: made.py."""
    for x in "", "-wal", "-shm", "-journal":
        if os.path.exists(DB + x):
            os.remove(DB + x)
    for x, data in list_of_plugins(S + "/made.db", rows, how).items():
        t.write(DB + x, data, when=time.time_ns())  # its time says that Live wrote it


def put(t, files, at=VST3, owner=(1000, 100)):
    """A bundle on the disk, as somebody else put it there."""
    for p, (data, mode) in plain(files).items():
        t.write(at + "/" + p, data, mode, owner)


def state(t, plugins=(), packs=(), **more):
    t.folder(P, owner=(0, 0))
    t.write(STATE, json.dumps({"version": 1, "plugins": list(plugins), "packs": list(packs), **more}, indent=1), owner=(0, 0))


def ours(t, files, id, name, phase="ready", version="", at=VST3, there=True, **more):
    """An entry for state.json, and the bundles where it says."""
    bundles, classes = {}, more.pop("classes", {})
    for base in sorted({p.split("/")[0] for p in files}):
        one = {p: x for p, x in files.items() if p.startswith(base + "/")}
        bundles[at + "/" + base] = tree(one)
        if there:
            put(t, one, at, (1000, 100))
    return {"id": id, "name": name, "version": version, "phase": phase, "bundles": bundles, "classes": classes, **more}


def switch(what, *how):
    """The next calls do this: fail, hang, nothing (start: 0, but no Live), child, gone (stop: 1, but gone)."""
    with open("%s/how-%s" % (S, what), "w") as f:
        f.write("".join(x + "\n" for x in how))


def hold(what):
    open("%s/hold-%s" % (S, what), "w").close()


def at(what, limit=30):
    drive.until(lambda: os.path.exists("%s/at-%s" % (S, what)), limit, "for " + what)


def at_end(what, limit=40):
    """The script of this call has ended."""
    until = time.time() + limit
    while time.time() < until:
        if what in calls() and not any("/etc/init.d/push3" in p[3] for p in drive.processes()):
            return
        time.sleep(0.01)
    raise RuntimeError("waited too long for the end of " + what)


def let_go(what=None):
    for n in os.listdir(S):
        if n == "hold-%s" % what or what is None and n.startswith("hold-"):
            os.remove(S + "/" + n)


def calls():
    try:
        return open(S + "/calls").read().split("\n")[:-1]
    except FileNotFoundError:
        return []


def live():
    """Is there a Live or a Push3? The rule of the plan: the first argument, exactly."""
    out = []
    for d in filter(str.isdigit, os.listdir("/proc")):
        try:
            args = open("/proc/%s/cmdline" % d, "rb").read().split(b"\0")
        except OSError:
            continue
        if args[0] in (b"/opt/push3/Live", b"/opt/push3/Push3"):
            out.append(int(d))
    return out


def start_live():
    subprocess.run(["/etc/init.d/push3", "start"], check=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    drive.until(lambda: len(live()) == 2, 10, "for Live")
    os.remove(S + "/calls")


def helpers():
    """Programs of Push Manager beside itself: Python, and the guard."""
    return [p for p in drive.processes() if not p[4] and (re.search(r"/data/push-hack/\S+\.py", p[3]) or p[2] == "pm-live" or "live-guard" in p[3])]


def holders(path):
    """Processes that hold a lock on this file."""
    try:
        s = os.stat(path)
    except OSError:
        return []
    want = "%02x:%02x:%d" % (os.major(s.st_dev), os.minor(s.st_dev), s.st_ino)
    return [x.split()[4] for x in open("/proc/locks") if x.split()[5] == want and x.split()[1] != "->"]


@contextlib.contextmanager
def big_files():
    """A sparse file over the limit for each file."""
    soft, hard = resource.getrlimit(resource.RLIMIT_FSIZE)
    resource.setrlimit(resource.RLIMIT_FSIZE, (hard, hard))
    try:
        yield
    finally:
        resource.setrlimit(resource.RLIMIT_FSIZE, (soft, hard))


class Renames(threading.Thread):
    """Counts renames in the folders of the store, and stops the program (SIGSTOP) after number n.
    From outside: the program has no hook for this. It can get a little further before it stands still."""

    def __init__(self, pids, n=0, folders=(P, P + "/staged", P + "/replaced", VST3)):
        super().__init__(daemon=True)
        self.libc = ctypes.CDLL(None, use_errno=True)
        self.f = self.libc.inotify_init1(os.O_CLOEXEC)
        self.names, self.seen, self.n, self.pids, self.stopped = {}, [], n, pids, threading.Event()
        for d in folders:
            os.makedirs(d, exist_ok=True)
            w = self.libc.inotify_add_watch(self.f, d.encode(), 0xC0)  # IN_MOVED_FROM, IN_MOVED_TO
            if w < 0:
                raise OSError(ctypes.get_errno(), d)
            self.names[w] = d
        self.start()

    def end(self):
        """Its numbers can belong to other processes soon."""
        self.pids, self.n = [], 0

    def run(self):
        known = set()
        while True:
            try:
                b = os.read(self.f, 65536)
            except OSError:
                return
            while b:
                w, _, cookie, size = struct.unpack_from("iIII", b)
                name, b = b[16:16 + size].rstrip(b"\0").decode("utf-8", "replace"), b[16 + size:]
                if cookie in known:
                    continue
                known.add(cookie)
                self.seen.append(self.names.get(w, "") + "/" + name)
                if len(self.seen) == self.n:
                    for p in self.pids:
                        with contextlib.suppress(ProcessLookupError):
                            os.kill(p, signal.SIGSTOP)
                    self.stopped.set()
