#!/usr/bin/env python3
"""Test of hook/src/plugins.py: real logging/__init__.py of this Python + script, as the hook hands it out.
One fresh interpreter per case. Last line "plugins_test: ok" = all good."""
import os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "..", "hook", "src", "plugins.py")

# runs first in each child. no logging, no threads of our own yet.
START = r'''
import gc, importlib.util, os, sys, time, types, threading, weakref, _thread
TMP = os.getcwd()
searches = []
def counted(real):
    def call(*a):
        searches.append(time.monotonic())
        return real(*a)
    return call
gc.get_objects, gc.get_referrers = counted(gc.get_objects), counted(gc.get_referrers)

class BrowserComponent:
    def __init__(self, *value):
        if value:
            self._faceless = value[0]
    @property
    def is_faceless(self):
        return self._faceless
B = BrowserComponent
def show():
    m = types.ModuleType("Push2.browser_component")
    m.BrowserComponent = B
    sys.modules["Push2.browser_component"] = m
def load():
    sys.path.insert(0, TMP)
    import logging
    assert logging.__file__.startswith(TMP), logging.__file__
    return logging
def ours():
    return [t for t in threading.enumerate() if t.name == "push-hack-plugins"]
def until(what, secs):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(0.005)
    return False
# Python 3.13 and newer: module gone, so script says once that it cannot tell. not what most cases ask
UNSURE = "browser: Plugins category goes on (no _xxsubinterpreters: cannot tell a second interpreter)\n"
GONE = importlib.util.find_spec("_xxsubinterpreters") is None
def log(name="/hook.log", all=False):
    try:
        with open(TMP + name) as f:
            text = f.read()
    except FileNotFoundError:
        return ""
    return text.replace(UNSURE, "", 1) if GONE and not all else text
ON = "browser: Plugins category on\n"
'''

CASES = {}
def case(name, code, **more):
    CASES[name] = (code, more)

case("later objects", '''
load(); show(); time.sleep(1.3)
o = B(True)
assert until(lambda: o._faceless is False, 0.2) and o.is_faceless is False
assert until(lambda: log() == ON, 1), log()
for _ in range(2):
    time.sleep(1.1)
    p = B(True)
    assert until(lambda: p._faceless is False, 0.2)
q, r = B(True), B(True)          # soon after a search: at most one per second
assert until(lambda: q._faceless is False and r._faceless is False, 1.3)
assert log() == ON, log()
gaps = [b - a for a, b in zip(searches, searches[1:])]
assert all(g > 0.99 for g in gaps), gaps
assert ours()
''')

case("object there before the thread sees the class", '''
load(); o = B(True); show()
assert until(lambda: o._faceless is False, 0.2)
''')

case("value comes late in a slow constructor", '''
class B:
    def __init__(self):
        time.sleep(0.5)
        self._faceless = True
        time.sleep(0.5)
load(); show(); time.sleep(1.2)
o = B()
assert until(lambda: o._faceless is False, 0.2)
time.sleep(1)                    # count was one higher inside the call: next one must be seen
p = B()
assert until(lambda: p._faceless is False, 0.2)
''')

SLOW = '''
hold, count = 0, 0
class B:
    def __init__(self):
        self._faceless = True
        if hold:                 # caller holds the class once more until we return
            n = len(searches)
            assert until(lambda: len(searches) > n, 3)
            time.sleep(hold)
            sys.setswitchinterval(1)     # no look before the next object is there
load(); show(); time.sleep(1.2)
'''
case("second object right after a constructor that was searched", SLOW + '''
hold = 0.01; a = B(); hold = 0; b = B()
sys.setswitchinterval(0.005)
assert until(lambda: a._faceless is False and b._faceless is False, 1.3)
''')

case("same, constructor lasts for two searches", SLOW + '''
hold = 1.5; a = B(); hold = 0; b = B()
sys.setswitchinterval(0.005)
assert until(lambda: a._faceless is False and b._faceless is False, 7)
''')

case("other values stay", '''
load(); show(); time.sleep(0.2)
a, b, c = B(None), B(1), B(False)
time.sleep(1.8)
assert a._faceless is None and b._faceless == 1 and b._faceless is not True and c._faceless is False
assert log().count("\\n") == 1 and "not True" in log(), log()
d = B(True)
assert until(lambda: d._faceless is False, 0.2)
''', WAIT_VALUE="0.3")

case("no value: line, only this object is left alone", '''
load(); show(); time.sleep(0.2)
o, p = B(), B()
time.sleep(1.8)
assert ours() and not hasattr(o, "_faceless")
assert log() == "browser: Plugins category left alone (no _faceless)\\n", log()
q = B(True)
assert until(lambda: q._faceless is False, 1.3) and not hasattr(p, "_faceless")
''', WAIT_VALUE="0.3")

case("class with the value, object without", '''
class B:
    _faceless = True
load(); show(); o = B()
assert until(lambda: "(no _faceless)" in log(), 3) and ours()
assert o._faceless is True and B._faceless is True and not vars(o)
''', WAIT_VALUE="0.3")

case("slots: line, left alone", '''
class B:
    __slots__ = ["_faceless", "__weakref__"]
load(); show(); o = B(); o._faceless = True
assert until(lambda: "(no _faceless)" in log(), 3) and ours()
assert o._faceless is True
''', WAIT_VALUE="0.3")

case("no module: line, end", '''
load(); assert ours()
assert until(lambda: not ours(), 3)
assert log() == "browser: Plugins category left alone (no browser code)\\n", log()
assert not searches
''', WAIT_CLASS="0.5")

case("module without the class", '''
load(); sys.modules["Push2.browser_component"] = types.ModuleType("x")
assert until(lambda: not ours(), 3)
assert "no browser code" in log()
''', WAIT_CLASS="0.5")

case("a class seen in time has no limit", '''
load(); show(); time.sleep(1)
assert ours() and log() == ""
''', WAIT_CLASS="0.5")

case("no flag: no thread", '''
os.unlink(TMP + "/show-plugins")
load(); show(); o = B(True); time.sleep(0.3)
assert not ours() and o._faceless is True and log() == "" and not searches
''')

case("loaded twice: one thread", '''
import importlib
logging = load(); one = ours()
importlib.reload(logging)
del sys.modules["logging"]
load()
assert len(one) == 1 and ours() == one and len(sys._current_frames()) == 2
''')

case("second interpreter: no thread there", '''
try:
    import _xxsubinterpreters as sub
except ImportError:
    print("SKIP: no _xxsubinterpreters"); sys.exit()
load(); before = len(os.listdir("/proc/self/task")) if os.path.exists("/proc/self/task") else 0
i = sub.create()
sub.run_string(i, "import sys, threading; sys.path.insert(0, %r); import logging;"
    "assert logging.__file__.startswith(%r); assert len(threading.enumerate()) == 1, threading.enumerate()" % (TMP, TMP))
if before: assert len(os.listdir("/proc/self/task")) == before
sub.destroy(i)
assert "second interpreter" in log() and len(ours()) == 1, log()
''')

case("cannot tell a second interpreter: line, goes on", '''
sys.modules["_xxsubinterpreters"] = None
import importlib
importlib.reload(load()); show(); o = B(True)
assert until(lambda: o._faceless is False, 1.5) and until(lambda: ON in log(), 1)
assert log(all=True) == UNSURE + ON, log(all=True)
''')

case("text from a cache, no flag: no thread", '''
os.chmod(TMP + "/logging", 0o755)
import py_compile
py_compile.compile(TMP + "/logging/__init__.py", doraise=True)
os.unlink(TMP + "/show-plugins")
load(); show(); o = B(True); time.sleep(0.3)
assert not ours() and o._faceless is True
''', cache=True)

case("logging looks the same", '''
sys.path.insert(0, TMP)
import logging
with_us = set(vars(logging))
del sys.modules["logging"], sys.path[0]
import logging as real
assert not real.__file__.startswith(TMP)
assert with_us == set(vars(real)), with_us ^ set(vars(real))
assert real.__all__ == logging.__all__
''')

case("log from many threads while logging loads", '''
import sys as s, builtins
ready, errors, done = threading.Event(), [], []
class Out:
    lines = 0
    def write(self, t): Out.lines += t.count("\\n")
    def flush(self): pass
def work():
    ready.wait()
    try:
        import logging
        l = logging.getLogger("x"); l.setLevel("INFO")
        for i in range(200): l.info("line %d", i)
        done.append(1)
    except BaseException as e: errors.append(repr(e))
def early():                     # module as it is in the middle of its load
    ready.wait()
    while not done:
        m = s.modules.get("logging")
        if m and hasattr(m, "root") and hasattr(m, "info"):
            try: m.info("early")
            except AttributeError: pass     # name not there yet: same without us
            except BaseException as e: errors.append(repr(e))
        time.sleep(0)
s.stderr = Out()
ts = [threading.Thread(target=work) for _ in range(8)] + [threading.Thread(target=early)]
for t in ts: t.start()
s.setswitchinterval(1e-5)
s.path.insert(0, TMP); ready.set()
import logging
logging.basicConfig()
for t in ts: t.join(20)
s.setswitchinterval(0.005); s.stderr = s.__stderr__
assert not errors and len(done) == 8 and not any(t.is_alive() for t in ts), errors
assert len(ours()) == 1 and Out.lines >= 200, Out.lines
''')

case("class and functions untouched", '''
load(); show()
def picture():
    return {k: (id(v), id(getattr(v, "__code__", None)), id(getattr(getattr(v, "fget", None), "__code__", None)),
        getattr(getattr(v, "__code__", None), "co_code", None)) for k, v in vars(B).items() if k != "__weakref__"}
before, bases = picture(), B.__mro__
o = B(True)
assert until(lambda: o._faceless is False, 1.5)
assert picture() == before and B.__mro__ == bases and type(o) is B and vars(o) == {"_faceless": False}
assert sys.modules["Push2.browser_component"].BrowserComponent is B
''')

case("Push2.push2.Push2 untouched", '''
class Push2: pass
m = types.ModuleType("Push2.push2"); m.Push2 = Push2; sys.modules["Push2.push2"] = m
p = Push2(); p._faceless = True; p.browser = None
load(); show(); p.browser = B(True)
class Sub(B): pass
s = Sub(True)
assert until(lambda: p.browser._faceless is False, 1.5)
time.sleep(1.2)
assert p._faceless is True and s._faceless is True
''')

case("no search while the count does not rise", '''
load(); show(); o = B(True)
assert until(lambda: o._faceless is False, 1.5)
time.sleep(7); n = len(searches)       # two for the first rise, one check 5 s later
time.sleep(6)
assert len(searches) == n and n <= 3, searches
''')

case("noise in the count: searches get rare", '''
load(); show(); time.sleep(0.2)
end, held = time.monotonic() + 9, []
while time.monotonic() < end:
    held.append(B); time.sleep(0.02)
assert len(searches) <= 7, len(searches)
del held[:]; time.sleep(0.1); o = B(True)
assert until(lambda: o._faceless is False, 5.2)
time.sleep(17); n = len(searches)      # calm: a rise is searched at once again
for _ in range(3):
    o = B(True); assert until(lambda: o._faceless is False, 0.2); time.sleep(1.1)
''')

case("objects that die", '''
load(); show(); time.sleep(1.2)
for i in range(3):               # count is never higher than with the first one
    o = B(True); w = weakref.ref(o)
    assert until(lambda: o._faceless is False, 0.2), i
    del o; assert w() is None    # nobody else holds it
    time.sleep(1.1)
a = B(True)
assert until(lambda: a._faceless is False, 0.2)
time.sleep(1.1)
sys.setswitchinterval(1)         # dies and is replaced between two looks
a = None; a = B(True)
sys.setswitchinterval(0.005)
assert until(lambda: a._faceless is False, 0.2)
''')

case("log cannot be written", '''
os.mkdir(TMP + "/hook.log"); os.mkdir(TMP + "/hook2.log")
load(); show(); o = B(True)
assert until(lambda: o._faceless is False, 1.5)
time.sleep(0.2); assert ours()
''')

case("second log place", '''
os.mkdir(TMP + "/hook.log")
load(); show(); o = B(True)
assert until(lambda: log("/hook2.log") == ON, 1.5)
''')

case("no thread to have: logging works", '''
def no(*a, **k): raise RuntimeError("can't start new thread")
name = "_start_joinable_thread" if hasattr(threading, "_start_joinable_thread") else "_start_new_thread"   # 3.13
assert hasattr(threading, name); setattr(threading, name, no)
logging = load()
assert not ours() and callable(logging.info)
''')

case("thread is a daemon and ends at exit", '''
import atexit
t = []
atexit.register(lambda: print("alive", t[0].is_alive()))   # first in, so last out
load(); show(); o = B(True); t += ours()
assert t[0].daemon
''', want="alive False\n")

case("exit after the thread ended", '''
load(); assert until(lambda: not ours(), 3)
''', WAIT_CLASS="0.1")

case("exit at once", '''
load()
''')

case("child of fork ends", '''
load(); show(); pid = os.fork()
if pid == 0: sys.exit(7)
assert os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) == 7
''')


def files(tmp, more):
    import importlib.util
    text = open(SCRIPT).read()
    def swap(old, new):
        nonlocal text
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    swap('"/data/push-hack/hacks/push-display/show-plugins"', repr(tmp + "/show-plugins"))
    swap('"/data/push-hack/logs/push-hook.log"', repr(tmp + "/hook.log"))
    swap('"/tmp/push-hook.log"', repr(tmp + "/hook2.log"))
    for name, old in (("WAIT_CLASS", "300.0"), ("WAIT_VALUE", "10.0")):
        if name in more:
            swap("%s = %s" % (name, old), "%s = %s" % (name, more[name]))
    real = open(importlib.util.find_spec("logging").origin, "rb").read()
    os.mkdir(tmp + "/logging")
    with open(tmp + "/logging/__init__.py", "wb") as f:
        f.write(real + b"\n" + text.encode("ascii"))
    os.chmod(tmp + "/logging", 0o555)  # as on the Push
    open(tmp + "/show-plugins", "w").close()


def run(name):
    code, more = CASES[name]
    with tempfile.TemporaryDirectory() as tmp:
        tmp = os.path.realpath(tmp)
        files(tmp, more)
        try:
            p = subprocess.run([sys.executable, "-I", "-S", "-W", "error", "-c", START + code], cwd=tmp,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60)
        except subprocess.TimeoutExpired as e:
            return name, "hangs: %r" % e.output
        finally:
            cached = os.path.exists(tmp + "/logging/__pycache__")
            os.chmod(tmp + "/logging", 0o755)
    out = p.stdout.decode()
    if out.startswith("SKIP") and p.returncode == 0:
        return name, out.strip()
    if cached and os.getuid() and "cache" not in more:
        return name, "our text is in __pycache__"
    good = p.returncode == 0 and out == more.get("want", "")
    return name, None if good else "exit %d\n%s" % (p.returncode, out)


def main():
    names = [n for n in CASES if not sys.argv[1:] or n in sys.argv[1:]]
    bad = 0
    # few at a time: cases measure time
    with ThreadPoolExecutor(4) as pool:
        for name, wrong in pool.map(run, names):
            skip = (wrong or "").startswith("SKIP")
            bad += bool(wrong) and not skip
            print("%s: %s%s" % (wrong if skip else "FAIL" if wrong else "ok", name, "\n" + wrong if wrong and not skip else ""))
    if bad or not names:
        sys.exit("plugins_test: %d of %d failed" % (bad, len(names)))
    print("plugins_test: ok")


if __name__ == "__main__":
    main()
