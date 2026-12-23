# at the end of Python's logging/__init__.py, inside Push3: Add Device shows Plugins.
# sets one value of Push's browser objects. no code of the Push app changes.
# logging is still loading here, and the app needs it: no error may get out.
# plain syntax on purpose: one word another Python does not know, and logging is gone.
def _push_hack_plugins():
    import atexit, gc, os, sys, threading, time, weakref

    FLAG = "/data/push-hack/hacks/push-display/show-plugins"
    LOGS = ("/data/push-hack/logs/push-hook.log", "/tmp/push-hook.log")
    NAME = "push-hack-plugins"
    TICK = 0.05
    GAP = 1.0  # between two searches
    GAP_MAX = 60.0  # searches that find nothing: rarer and rarer
    WAIT_CLASS = 300.0
    WAIT_VALUE = 10.0  # constructor may still run

    def say(text):
        for path in LOGS:
            try:
                fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o666)
            except OSError:
                continue
            try:
                try:
                    os.write(fd, ("browser: Plugins category " + text + "\n").encode())
                finally:
                    os.close(fd)
            except OSError:
                pass
            return

    # flag again: this text could come from a cache, not from the hook
    if not os.path.exists(FLAG):
        return
    # file read twice
    if any(t.name == NAME for t in threading.enumerate()):
        return
    # second interpreter that ends with a thread in it: Python aborts the whole app
    try:
        import _xxsubinterpreters as sub
        second = sub.get_current() != sub.get_main()
    except Exception:
        second = False
    if second:
        say("left alone (second interpreter)")
        return

    own = object.__getattribute__  # past any code of the app
    missing = object()
    stop = threading.Lock()
    stop.acquire()
    begin = time.monotonic()
    known = []  # per object: [weak reference, look at value until (None: done)]
    seen = False  # class was there
    mark = 0  # references to the class that are explained
    empty = 0  # searches in a row without a new object
    next_search = begin
    told_on = told_other = False

    # one C call: no other thread runs in it, so no object of the app can die in ours.
    # gc.get_objects() + loop: 4 x slower, holds everything meanwhile.
    def search(cls, now):
        new = 0
        for o in gc.get_referrers(cls):
            if type(o) is cls:
                r = weakref.ref(o)
                if all(k[0] is not r for k in known):
                    known.append([r, now + WAIT_VALUE])
                    new += 1
        return new

    # "set", "wait", "none", "other"
    def set_value(r, last):
        o = r()
        if o is None:
            return "wait"  # dead: next look drops it
        values = own(o, "__dict__")
        value = values.get("_faceless", missing)
        if value is True:
            values["_faceless"] = False
            return "set"
        if not last:
            return "wait"
        if value is missing:
            return "none"
        return "wait" if value is False else "other"

    # answer: reason to stop, or None
    def look(now):
        nonlocal seen, mark, empty, next_search, told_on, told_other
        module = sys.modules.get("Push2.browser_component")
        cls = None if module is None else own(module, "__dict__").get("BrowserComponent")
        if not isinstance(cls, type):
            return "no browser code" if not seen and now - begin > WAIT_CLASS else None
        seen = True

        # each object holds one reference to its class. count goes down too: mark follows,
        # else an object made after one died is never seen.
        for i in range(len(known) - 1, -1, -1):
            if known[i][0]() is None:
                del known[i]
                mark -= 1
        count = sys.getrefcount(cls)
        mark = min(mark, count)
        if count > mark and now >= next_search:
            empty = 0 if search(cls, now) else empty + 1
            mark = count
            next_search = time.monotonic() + min(GAP * 2 ** max(0, min(empty, 20) - 3), GAP_MAX)

        for k in known:
            if k[1] is None:
                continue
            last = now > k[1]
            what = set_value(k[0], last)
            if last or what == "set":
                k[1] = None
            if what == "none":
                return "no _faceless"
            if what == "set" and not told_on:
                told_on = True
                say("on")
            if what == "other" and not told_other:
                told_other = True
                say("left alone (_faceless is not True)")
        return None

    def run():
        try:
            why = None
            while why is None:
                if stop.acquire(True, TICK):
                    return
                why = look(time.monotonic())
        except Exception as e:
            why = "error " + type(e).__name__
        say("left alone (" + why + ")")

    thread = threading.Thread(target=run, name=NAME, daemon=True)

    # app ends: thread out before Python takes itself apart
    def close():
        try:
            stop.release()
        except RuntimeError:
            pass
        thread.join(1.0)

    thread.start()
    atexit.register(close)


try:
    _push_hack_plugins()
except Exception:
    pass
del _push_hack_plugins
