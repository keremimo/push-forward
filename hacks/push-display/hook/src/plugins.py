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
    GAP_MAX = 5.0  # searches that find nothing: rarer and rarer
    CALM = 10.0  # no rise for so long: gap short again
    CHECK = 5.0  # rise without a new object: look once more after this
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
        say("goes on (no _xxsubinterpreters: cannot tell a second interpreter)")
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
    next_search = last_rise = begin
    check_at = None
    told_on = False
    told = []

    # object that the app drops while we hold it dies in our thread. so hold few, and short.
    # get_referrers: one C call, no other thread runs in it, answer is a short list.
    # gc.get_objects() + loop: 4 x slower, holds everything meanwhile.
    def search(cls, now):
        found = [weakref.ref(o) for o in gc.get_referrers(cls) if type(o) is cls]
        new = 0
        for r in found:
            if all(k[0] is not r for k in known):
                known.append([r, now + WAIT_VALUE])
                new += 1
        return new

    # "set", "wait", "none", "other"
    def set_value(r, last):
        o = r()
        if o is None:
            return "wait"  # dead: next look drops it
        try:
            values = own(o, "__dict__")
        except AttributeError:  # __slots__
            values = {}
        value = values.get("_faceless", missing)
        if value is True:
            values["_faceless"] = False
        del o, values
        if value is True:
            return "set"
        if not last:
            return "wait"
        if value is missing:
            return "none"
        return "wait" if value is False else "other"

    # answer: reason to stop, or None
    def look(now):
        nonlocal seen, mark, empty, next_search, last_rise, check_at, told_on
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
        rise = count > mark
        if rise:
            last_rise = now
        elif now - last_rise > CALM:
            empty = 0
        if now >= next_search and (rise or (check_at is not None and now >= check_at)):
            new = search(cls, now)
            check_at = None
            if new:
                empty = 0
                mark = min(mark + new, count)  # what is left is searched again
            elif rise:
                empty += 1
                mark = count
                # maybe only a caller in the middle of a constructor. it goes and a new object
                # comes between two looks: count is the same. so check, once.
                check_at = now + CHECK
            next_search = time.monotonic() + min(GAP * 2 ** max(0, min(empty, 20) - 3), GAP_MAX)

        for k in known:
            if k[1] is None:
                continue
            last = now > k[1]
            what = set_value(k[0], last)
            if last or what == "set":
                k[1] = None
            if what == "set" and not told_on:
                told_on = True
                say("on")
            if what in ("none", "other") and what not in told:
                told.append(what)
                say("left alone (" + ("no _faceless" if what == "none" else "_faceless is not True") + ")")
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
