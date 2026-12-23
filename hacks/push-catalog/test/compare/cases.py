"""The cases of the comparison test. Each gets an empty /data with Push Manager in
it, and a Case (drive.py). Expectations (ok=, status=, says= ...) are what the
reference does: they only prove that a case tests what its name says."""
import errno
import gzip
import io
import json
import os
import random
import shutil
import socket
import tarfile
import threading
import time

import serve
from drive import BUSY, COARSE, WORK, hack_processes, processes, until

ALL = []
PRESETS = "/data/Music/Ableton/User Library/Presets"
SCRIPTS = "/data/Music/Ableton/User Library/Remote Scripts"
WEB_UI = {"web_ui": {"label": "X", "path": "/"}}


def case(group, name, *args):
    def add(f):
        ALL.append((group, name, (lambda t: f(t, *args)) if args else f))
        return f
    return add


# --- hacks ---

# Bash waits without a helper process. File 8 opens last: hack is ready (drive.settle)
READY = "exec 8<> <(:)\nwhile :; do read -r -u 8; done\n"


def code(version="1", first=""):
    return "#!/bin/bash\necho \"version %s: $*\"\n%s\n%s" % (version, first, READY)


SLOW = "trap 'echo saved; sleep 1.5; exit 0' TERM"
DEAF = "trap '' TERM"
ENDS = "exit 0"


def write(path, data="", mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data if isinstance(data, bytes) else data.encode())
    os.chmod(path, mode)


def hack(t, id, binary="", program=None, json_text=None, **more):
    d = t.base + "/hacks/" + id
    write(d + "/hack.json", json.dumps({"id": id, "version": "1", "binary": binary, **more}) + "\n" if json_text is None else json_text)
    if binary:
        write(d + "/" + binary, program or code(), 0o755)


def script(t, id, text=None):
    """An init script that only says what it was asked. update-rc.d wants the header."""
    head = "#!/bin/sh\n### BEGIN INIT INFO\n# Provides: push-hack-%s\n# Default-Start: 2 3 4 5\n# Default-Stop: 0 1 6\n### END INIT INFO\n" % id
    write(t.initd + "/push-hack-" + id, head + (text or 'echo "$1 push-hack-%s"\n' % id), 0o755)


def link(t, id):
    os.symlink(t.initd + "/push-hack-" + id, t.rc + "/rc2.d/S99push-hack-" + id)


def unlink(t, id):
    os.remove(t.rc + "/rc2.d/S99push-hack-" + id)


def on(t, *ids):
    for id in ids:
        hack(t, id, "run")
        script(t, id)
        link(t, id)


def enabled(t, *ids):
    write(t.base + "/enabled-hacks", "".join(i + "\n" for i in ids))


def prepare(t):
    hack(t, "push-manager", "push-manager")
    os.chown(t.base + "/hacks", 1000, 100)  # ableton, as on a Push


def own_folders(t):
    """As the script's self-test: not the real /etc."""
    t.env.update(PUSH_HACK_INITD_DIR="/data/test/initd", PUSH_HACK_RC_DIR="/data/test/etc")
    for d in "initd", "etc/rc2.d", "etc/rc3.d", "etc/rc4.d", "etc/rc5.d":
        os.makedirs("/data/test/" + d)


# --- archives ---

def entry(name, data=None, mode=0o644, kind=tarfile.REGTYPE, to="", device=(0, 0)):
    i = tarfile.TarInfo(name)
    i.type, i.linkname, i.mode = (tarfile.DIRTYPE, "", 0o755) if data is None and kind == tarfile.REGTYPE else (kind, to, mode)
    i.uid, i.gid, i.mtime, (i.devmajor, i.devminor) = 501, 20, 1750000000, device
    data = (data or b"") if isinstance(data, (bytes, type(None))) else data.encode()
    i.size = len(data)
    return i, data


def archive(*entries):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.GNU_FORMAT, encoding="utf-8", errors="surrogateescape") as f:
        for i, data in entries:
            f.addfile(i, io.BytesIO(data))
    return gzip.compress(raw.getvalue(), 6, mtime=0)


def parts(id, version="1", binary="run", program=None, extra=(), **more):
    e = [entry(id), entry(id + "/hack.json", json.dumps({"id": id, "version": version, "binary": binary, **more}))]
    if binary:
        e.append(entry(id + "/" + binary, program or code(version), 0o755))
    return [*e, *extra]


def noise(size, seed=1):
    return random.Random(seed).getrandbits(8 * size).to_bytes(size, "big")


def publish(t, id, data=None, version="1", base=serve.HTTP, release_base=None, trick=None, **more):
    """Into the catalog, with its release.json and its archive. trick: for the archive."""
    if data is None:
        data = archive(*parts(id, version))
    serve.pages["/%s.tar.gz" % id] = serve.page(data, **(trick or {}))
    serve.pages["/%s.json" % id] = serve.page(json.dumps({"version": version, "download_url": "%s/%s.tar.gz" % (base, id),
                                                          "released_at": "2026-01-01T00:00:00Z"}).encode())
    t.catalog = [h for h in getattr(t, "catalog", []) if h["id"] != id]
    t.catalog.append({"id": id, "name": id.upper(), "description": "d", "author": "me",
                      "release_url": "%s/%s.json" % (release_base or base, id), **more})
    serve.pages["/catalog.json"] = serve.page(json.dumps({"catalog_version": 2, "hacks": t.catalog}).encode())


def registry(t, address):
    t.config["settings"]["registry"] = address


def background(t, id):
    """An install in a thread. Gives its name and a function that waits for its answer."""
    name, install = t.post("install", id)
    done = {}
    w = threading.Thread(target=lambda: done.update(install()))
    w.start()

    def answer():
        w.join()
        return done
    return name, answer


# === web ===

@case("web", "every route with GET, POST and HEAD")
def _(t):
    publish(t, "a")
    hack(t, "a", "run", version="0", port=7711, **WEB_UI)
    t.start()
    for path in ("/", "/api/catalog", "/api/installed", "/api/progress", "/api/install?id=nope", "/api/remove?id=nope",
                 "/api/disable?id=nope", "/api/enable?id=nope", "/nope", "/api/nope", "/api", "/index.html", "/api/installed/"):
        for method in "GET", "HEAD", "POST":
            t.get(path, method)
    t.expect(t.steps[1]["status"] == 200 and "sha256" in t.steps[1]["body"], "no page")
    t.expect(t.steps[4]["body"][0]["update_available"], "catalog sees no update")


@case("web", "the catalog: installed, older, not answering, without address, not in the catalog")
def _(t):
    for id in "same", "older", "silent", "none":
        publish(t, id, version="2", homepage="https://example.invalid", requires=["same"], github_repo=None)
    del t.catalog[3]["release_url"]
    t.catalog[0]["name"] = "Näme — \"x\""
    publish(t, "new", version="2")
    serve.pages.pop("/silent.json")
    hack(t, "same", "run", version="2", port=7711, **WEB_UI)
    hack(t, "older", "run", version="1", port=7712)
    hack(t, "silent", json_text="broken")
    hack(t, "other", "run")
    t.start()
    t.get("/api/catalog", status=200, says='"installed_version": "1"')
    t.get("/api/installed", status=200, says='"id": "other"')


@case("web", "a catalog that cannot be used")
def _(t):
    t.start()
    t.get("/api/catalog", status=502, says="error: download failed: " + serve.HTTP)
    for text in "", "broken", "[]", '{"catalog_version":1,"hacks":[]}', '{"catalog_version":2}', '{"catalog_version":2,"hacks":[]}':
        serve.pages["/catalog.json"] = serve.page(text.encode())
        t.add("the catalog is " + text, t.ask("/api/catalog"))
    t.expect(t.steps[-3]["body"] == ["error: unsupported catalog_version"], "takes any catalog_version")
    t.expect(t.steps[-1]["status"] == 200, "does not take an empty catalog")


@case("web", "files and a folder with a space between the hacks")
def _(t):
    on(t, "a")
    write(t.base + "/hacks/file")
    write(t.base + "/hacks/two words/hack.json", "{}")
    os.makedirs(t.base + "/hacks/Capital")
    t.start()
    t.get("/api/installed", status=200, says='"words"')


@case("web", "ids")
def _(t):
    on(t, "a", "b")
    os.makedirs(t.base + "/hacks/" + "x" * 64)
    write("/data/canary")
    t.start()
    for verb in "install", "remove", "disable", "enable":
        for q in ("?id=..", "?id=a/b", "?id=a%2Fb", "?id=", "?id=" + "x" * 65, "?id=A", "", "?id", "?other=a", "?id=-a", "?id=a%0A", "?id=a%20"):
            t.get("/api/" + verb + q, "POST", status=400, says="invalid id")
    t.get("/api/disable?id=" + "x" * 64, "POST", status=200)
    t.get("/api/disable?id=a&id=b", "POST", status=200, says="disabled a")
    t.get("/api/disable?id=..&id=b", "POST", status=400)


OTHER_PAGE = "This request comes from another web site."


@case("web", "requests from pages of other sites change nothing")
def _(t):
    on(t, "a", "b")
    publish(t, "c")
    t.start()
    foreign = {"Origin": "http://other.test"}
    for h in (foreign, {"Origin": "http://127.0.0.1:7701"}, {"Origin": "http://127.0.0.1"}, {"Origin": "null"}, {"Sec-Fetch-Site": "same-site"}, {"Sec-Fetch-Site": "cross-site"},
              {"Origin": "http://127.0.0.1:7701", "Sec-Fetch-Site": "same-site"}, {"Origin": "http://127.0.0.1:7702", "Sec-Fetch-Site": "cross-site"}):
        t.get("/api/disable?id=a", "POST", h, status=403, says=OTHER_PAGE)
        t.get("/api/installed", "GET", h, status=200)
        t.get("/", "HEAD", h, status=200)
    for path in "/api/install?id=c", "/api/remove?id=a", "/api/enable?id=a", "/api/disable?id=..", "/api/catalog", "/", "/nope":
        t.get(path, "POST", foreign, status=403, says=OTHER_PAGE)
    for method, status in ("PUT", 403), ("DELETE", 403), ("OPTIONS", 405), ("GET", 405):
        t.get("/api/disable?id=a", method, foreign, status=status)
    t.expect(t.list() == "a\nb\n" and len(t.on()) == 2, "something has changed")


@case("web", "requests of the own page, of Push Manager and of curl pass")
def _(t):
    on(t, "a")
    t.start()
    for h in ({}, {"Origin": "http://127.0.0.1:7702"}, {"Host": "push.local:7702", "Origin": "http://push.local:7702"}, {"Sec-Fetch-Site": "same-origin"}, {"Sec-Fetch-Site": "none"},
              {"Origin": "http://127.0.0.1:7702", "Sec-Fetch-Site": "same-origin"}):
        for verb in "disable", "enable":
            t.get("/api/%s?id=a" % verb, "POST", h, status=200, ok=True)


@case("web", "IPv4 and IPv6")
def _(t):
    t.start()
    t.get("/api/installed", status=200)
    t.get("/api/installed", host="::1", status=200)
    t.start("-addr", "127.0.0.1:7702")
    t.get("/api/installed", host="::1", status="ConnectionRefusedError")
    t.start("-addr", "[::1]:7702")
    t.get("/api/installed", host="::1", status=200)
    t.get("/api/installed", status="ConnectionRefusedError")


@case("web", "config: missing, empty, broken, other port, -addr")
def _(t):
    for config in None, "", " \n", "{}", '{"settings":{}}':
        t.start(config=config)
        t.get("/api/catalog", status=502, says="error: no registry configured")
    for config in "broken", "[]", '{"port":"7702"}':
        t.start(config=config, exit=1)
    t.config["port"] = 7799
    t.start(port=7799)
    t.get("/api/installed", status=200)
    t.start("-addr", ":7798", port=7798)
    t.get("/api/installed", status=200)


@case("web", "the address of the catalog in PUSH_CATALOG_REGISTRY, alone and beside the one in the config")
def _(t):
    publish(t, "a")
    serve.pages["/other.json"] = serve.page(b'{"catalog_version":2,"hacks":[]}')
    t.env["PUSH_CATALOG_REGISTRY"] = serve.HTTP + "/catalog.json"
    for config in "{}", '{"settings":{"registry":""}}':
        t.start(config=config)
        t.get("/api/catalog", status=200, says='"id": "a"')
        t.act("install", "a", ok=True)
    t.env["PUSH_CATALOG_REGISTRY"] = serve.HTTP + "/other.json"
    t.start()  # the config has /catalog.json
    t.get("/api/catalog", status=200, says='"id": "a"')
    t.asked()


# === flags ===

@case("flags", "-version")
def _(t):
    for a in "-version", "--version", "-version=true":
        t.flag(a, raw=True, exit=0)
    t.expect(t.steps[0]["stdout"].count("\n") == 1, "not one line")
    t.flag("-version", "-repair", raw=True, exit=0)


@case("flags", "help and unknown flags")
def _(t):
    for a in "-h", "--h", "-help", "--help":
        t.flag(a, exit=0)
    for a in ("-x",), ("--unknown",), ("-repair", "-x"), ("-repairs",), ("-config",), ("-addr",), ("-repair=perhaps",):
        t.flag(*a, exit=2)


@case("flags", "-config and -addr")
def _(t):
    write(WORK + "/other.json", '{"port":7797}')
    for a in ("-config", WORK + "/other.json"), ("--config", WORK + "/other.json"), ("-config=" + WORK + "/other.json",), ("--config=" + WORK + "/other.json",):
        t.start(*a, port=7797)
        t.get("/api/installed", status=200)
    for a in ("-addr", ":7796"), ("--addr", ":7796"), ("-addr=:7796",), ("--addr=:7796",):
        t.start(*a, port=7796)
        t.get("/api/installed", status=200)


@case("flags", "a word without a dash")
def _(t):
    t.start("word")


@case("flags", "two commands at once")
def _(t):
    on(t, "a")
    enabled(t, "a")
    for a in ("-repair", "-suspend"), ("-suspend", "-resume"), ("-repair", "-suspend", "-resume"):
        t.flag(*a, exit=1)


@case("flags", "-repair, -suspend and -resume, with one and two dashes")
def _(t):
    hack(t, "a", "run")
    hack(t, "b", "run")
    enabled(t, "a")
    for a in "-repair", "--repair":
        t.flag(a, exit=0, says=[">> a: on", ">> b: off"])
    for a in "-suspend", "--suspend":
        t.flag(a, exit=0)
        t.flag(a.replace("suspend", "resume"), exit=0, says=">> a: on")
    t.flag("-suspend", exit=0, says=["stopping push-hack-a", ">> a: off"])
    t.flag("-suspend", exit=0)


@case("flags", "no /data/push-hack at all")
def _(t):
    shutil.rmtree(t.base)
    t.flag("-repair", exit=0, says="no hacks installed")
    t.flag("-suspend", exit=0)
    t.flag("-resume", exit=0, says="no list of hacks")


@case("flags", "the lock is taken")
def _(t):
    on(t, "a")
    enabled(t, "a")
    publish(t, "a")
    t.start()
    with t.lock():
        t.together(*((f, lambda f=f: t.run(f, timed=True), {"exit": 75, "says": BUSY, "waited": "4 to 8 s"}) for f in ("-repair", "-suspend", "-resume")),
                   *((v, lambda v=v: t.ask("/api/%s?id=a" % v, "POST", timed=True), {"status": 409, "says": BUSY, "waited": "4 to 8 s"})
                     for v in ("install", "remove", "disable", "enable")),
                   *((p, lambda p=p: t.ask(p, timed=COARSE), {"status": 200, "waited": "under 4 s"}) for p in ("/api/catalog", "/api/installed", "/")))
        # alone and more exact. Progress after the catalog: it is a download too
        for p in "/api/catalog", "/api/installed", "/", "/api/progress":
            r = t.fastest(p)
            t.add("GET %s, three times" % p, r, waited="under 1 s")
            t.expect(all(a["status"] == 200 for a in r["answers"]), "%s: not three times 200" % p)


@case("flags", "the lock gets free in time, and a read-only lock file")
def _(t):
    on(t, "a")
    enabled(t, "a")
    with t.lock():
        done = {}
        w = threading.Thread(target=lambda: done.update(t.run("-suspend")))
        w.start()
        time.sleep(1)
    w.join()
    t.add("-suspend", done, exit=0, says=">> a: off")
    os.chmod(t.base + "/push-catalog.lock", 0o444)
    t.flag("-resume", exit=0, says=">> a: on")


@case("flags", "the lock is taken at the start: remember does not wait")
def _(t):
    on(t, "a")
    with t.lock():
        t.start()
        t.get("/api/installed", status=200)
    t.start()
    t.expect(t.list() == "a\n", "no list from the second start")


@case("flags", "-suspend while an install waits for the server")
def _(t):
    on(t, "b")
    publish(t, "a", trick={"trick": "wait"})
    name, answer = background(t, "a")
    serve.half_sent()
    t.add("-suspend", t.run("-suspend", timed=True), exit=75, says=BUSY, waited="4 to 8 s")
    serve.go.set()
    t.add(name, answer(), ok=True)
    t.flag("-suspend", exit=0, says=[">> a: off", ">> b: off"])


# === store: self_test_enabled of push-catalog.sh, same order and names ===

def store(name, *args):
    def add(f):
        def do(t, *a):
            own_folders(t)
            f(t, *a)
        case("store", name, *args)(do)
        return f
    return add


@store("install, enable, disable, remove change the list")
def _(t):
    publish(t, "a")
    publish(t, "b")
    t.start()
    t.expect(t.list() == "", "remember on an empty Push")
    for verb, id, want in ("install", "b", "b\n"), ("install", "a", "a\nb\n"), ("disable", "a", "b\n"), ("enable", "a", "a\nb\n"), ("remove", "b", "a\n"):
        t.act(verb, id, ok=True)
        t.expect(t.list() == want, "%s %s: list is %r" % (verb, id, t.list()))


CORE = "push-manager", "push-display", "push-catalog"


@store("core hacks never go in")
def _(t):
    on(t, "a")
    script(t, "push-manager")
    t.start()
    t.act("enable", "push-manager", ok=True, says="enabled push-manager")
    t.expect(t.list() == "a\n", "enable of a core hack")


@store("remove and disable refuse them, and touch nothing")
def _(t):
    on(t, "a", *CORE)
    t.start()
    for id in CORE:
        t.act("remove", id, ok=False, says="error: '%s' is part of the base install — use scripts/uninstall.sh to remove it" % id)
        t.act("disable", id, ok=False, says="error: '%s' is part of the base install" % id)
        t.expect(os.path.exists(t.base + "/hacks/" + id + "/hack.json") and os.path.exists(t.initd + "/push-hack-" + id), "touched " + id)
    t.expect(len(t.on()) == 4 and t.list() == "a\n", "turned one off")


@store("enable takes them back, but not push-catalog: the restart kills the daemon that runs it, and itself with it")
def _(t):
    on(t, *CORE)
    for id in CORE:
        unlink(t, id)
    t.start()
    for id in CORE[:2]:
        t.act("enable", id, ok=True, says="restart push-hack-" + id)
    t.act("enable", "push-catalog", ok=False, says="error: 'push-catalog' is running already", lacks="restart")
    t.expect(not any("push-catalog" in x for x in t.on()), "enable changed push-catalog")


@store("a restart that fails does not lose the record of an enable")
def _(t):
    publish(t, "a")
    t.act("install", "a", ok=True)
    t.act("disable", "a", ok=True)
    script(t, "a", 'echo "$1 push-hack-a"; [ "$1" != restart ]\n')
    t.act("enable", "a", ok=True, says=">> a: did not start")
    t.expect(t.list() == "a\n", "enable with a failed start")


@store("an id with / or .. is refused, nothing outside its folder is touched")
def _(t):
    write(t.base + "/canary")
    t.start()
    for verb in "install", "remove", "disable", "enable":
        for bad in "..", "../a", "a/..", "x/y":
            t.get("/api/%s?id=%s" % (verb, bad), "POST", status=400, says="invalid id")


@store("install refuses the core hacks before it asks any address, and when the catalog lists them")
def _(t):
    shutil.rmtree(t.base + "/hacks/push-manager")
    t.start()
    for listed in False, True:
        for id in CORE:
            if listed:
                publish(t, id)
            t.act("install", id, ok=False, says="error: '%s' is part of the base install — use scripts/install.sh to install it" % id)
    t.asked()
    t.expect(not serve.asked, "asked an address")
    t.expect(not os.listdir(t.base + "/hacks") and not t.on(), "installed one")


@store("named in requires: only a warning, also when the catalog lists them")
def _(t):
    shutil.rmtree(t.base + "/hacks/push-manager")
    publish(t, "a", requires=CORE)
    t.act("install", "a", ok=True, says=["WARNING: 'a' requires '%s', part of the base install" % id for id in CORE])
    t.act("remove", "a", ok=True)
    for id in CORE:
        publish(t, id)
    t.act("install", "a", ok=True, says=["WARNING: 'a' requires '%s', part of the base install" % id for id in CORE], lacks="installing dependency")
    t.expect(os.listdir(t.base + "/hacks") == ["a"], "installed a core hack")


@store("remember: makes a missing list from the rc links ... and never changes one that is there")
def _(t):
    on(t, "a", "b", "push-manager")
    hack(t, "c")
    unlink(t, "b")
    t.start()
    t.expect(t.list() == "a\n", "remember")
    unlink(t, "a")
    link(t, "b")
    t.start()
    t.expect(t.list() == "a\n", "second remember")


@store("... and makes none when scripts are gone (system update): nothing to read. One script is back: b has none, so it counts as on")
def _(t):
    hack(t, "a", "run")
    hack(t, "b", "run")
    publish(t, "a")
    t.start()
    t.expect(t.list() is None, "remember after an update made a list")
    t.act("install", "a", ok=True)
    t.expect(t.list() == "a\nb\n", "install after an update")


@store("one hack without a script is no update: on, off (script, no link), no script")
def _(t):
    on(t, "a", "b")
    unlink(t, "b")
    hack(t, "dev", "run")
    t.start()
    t.expect(t.list() == "a\ndev\n", "remember with one hack without a script")


@store("a hack.json that cannot be read: no list made")
def _(t):
    on(t, "b")
    hack(t, "a", json_text="broken\n")
    t.start()
    t.expect(t.list() is None, "remember made a list, hack.json unreadable")


@store("a folder with neither hack.json nor script is no hack: list still made")
def _(t):
    on(t, "a", "b")
    unlink(t, "b")
    os.makedirs(t.base + "/hacks/junk")
    t.start()
    t.expect(t.list() == "a\n", "remember with a junk folder")


@store("a turned-off hack with a broken hack.json: its link says enough. Repair says nothing about a folder that is no hack")
def _(t):
    on(t, "a", "b")
    unlink(t, "b")
    hack(t, "b", json_text="broken\n")
    t.start()
    t.expect(t.list() == "a\n", "remember with a broken turned-off hack")
    t.flag("-repair", exit=0, says=">> b: skipped, cannot read hack.json")
    os.makedirs(t.base + "/hacks/junk")
    t.flag("-repair", exit=0, lacks="junk")


@store("repair with a list: a and b get scripts, only a is on, c is left alone")
def _(t):
    hack(t, "a", "run")
    hack(t, "b", "run")
    hack(t, "c")
    enabled(t, "a")
    t.flag("-repair", exit=0, says=["starting push-hack-a", ">> a: on", ">> b: off"], lacks="starting push-hack-b")
    t.expect(os.path.exists(t.initd + "/push-hack-b") and not os.path.exists(t.initd + "/push-hack-c"), "scripts")


@store("repair without a list: all on, named, list written")
def _(t):
    hack(t, "a", "run")
    hack(t, "b", "run")
    hack(t, "c")
    t.flag("-repair", exit=0, says="turning on all: a b")
    t.expect(t.list() == "a\nb\n", "repair without list")


@store("repair: a hack with a bad hack.json is named, the next is still repaired")
def _(t):
    hack(t, "a", json_text="broken\n")
    hack(t, "b", "run")
    enabled(t, "a", "b")
    t.flag("-repair", exit=0, says=[">> a: skipped, cannot read hack.json", ">> b: on"])


# Self-test: script, link or start of a fails. Real things in its place. With a
# folder there the reference goes on: `cp` and `ln` put theirs into the folder.
FAILS = {
    "script (a folder there)": (["a: did not start", "b: on"], lambda t: os.makedirs(t.initd + "/push-hack-a")),
    "script (a link to nowhere there)": (["a: could not make its service", "b: on"], lambda t: os.symlink("/nowhere/a", t.initd + "/push-hack-a")),
    "link (a folder there)": (["a: on", "b: on"], lambda t: [os.makedirs(t.rc + "/rc%d.d/S99push-hack-a" % n) for n in (2, 3, 4, 5)]),
    "link (no rc folders, so b fails too)": (["a: could not be turned on", "b: could not be turned on"], lambda t: [os.rmdir(t.rc + "/rc%d.d" % n) for n in (2, 3, 4, 5)]),
    "start (its PID file is a folder)": (["a: did not start", "b: on"], lambda t: os.makedirs("/var/run/push-hack-a.pid")),
}
for what, (says, make) in FAILS.items():
    @store("repair: %s of a fails, b is still repaired" % what, says, make)
    def _(t, says, make):
        hack(t, "a", "run")
        hack(t, "b", "run")
        enabled(t, "a", "b")
        make(t)
        t.flag("-repair", exit=0 if "a: on" in says else 1, says=says)


def setup_abc(t):  # a, b on; c off; a core hack on
    on(t, "a", "b", "c", "push-manager")
    unlink(t, "c")


@store("suspend (Prepare for update): all on hacks off, list kept, core untouched")
def _(t):
    setup_abc(t)
    t.flag("-suspend", exit=0, says=["stop push-hack-a", "stop push-hack-b"], lacks=["push-hack-c", "stop push-hack-push-manager"])
    t.expect(t.on() == ["rc2.d/S99push-hack-push-manager"], "suspend left a hack on, or stopped a core hack")
    t.flag("-suspend", exit=0)
    t.start()
    t.expect(t.list() == "a\nb\n", "remember while suspended")
    t.flag("-resume", exit=0, says=["restart push-hack-a", ">> b: on"], lacks="restart push-hack-push-manager")
    t.flag("-resume", exit=0)


@store("a listed hack that never had a service (counted as on) gets one")
def _(t):
    hack(t, "dev", "run")
    enabled(t, "dev")
    t.flag("-resume", exit=0, says=">> dev: on")


@store("one hack that fails does not stop the others: stop")
def _(t):
    setup_abc(t)
    script(t, "a", 'echo "$1 push-hack-a"; exit 1\n')
    t.flag("-suspend", exit=1, says=[">> a: could not be turned off", ">> b: off"])
    t.flag("-suspend", exit=1, says=">> a: could not be turned off")


@store("one hack that fails does not stop the others: unlink (a folder at the place of the link)")
def _(t):
    setup_abc(t)
    unlink(t, "a")
    os.makedirs(t.rc + "/rc2.d/S99push-hack-a")
    t.flag("-suspend", exit=1, says=[">> a: could not be turned off", ">> b: off"])


@store("one hack that fails does not stop the others: link (no rc folders, so b fails too)")
def _(t):
    setup_abc(t)
    t.flag("-suspend", exit=0)
    unlink(t, "push-manager")
    for n in 2, 3, 4, 5:
        os.rmdir(t.rc + "/rc%d.d" % n)
    t.flag("-resume", exit=1, says=[">> a: could not be turned on", ">> b: could not be turned on"])


@store("resume names a hack that did not start, and goes on")
def _(t):
    setup_abc(t)
    t.flag("-suspend", exit=0)
    script(t, "a", 'echo "$1 push-hack-a"; exit 1\n')
    t.flag("-resume", exit=1, says=[">> a: did not start", ">> b: on"], lacks=">> a: on")


@store("on but not listed: listed before it is stopped. Listed but off: stays listed")
def _(t):
    on(t, "a", "b", "c")
    unlink(t, "c")
    script(t, "a", 'grep -qx a "$PUSH_HACK_DIR/enabled-hacks" && echo "$1 push-hack-a: listed" || echo "$1 push-hack-a: NOT LISTED"\n')
    t.env["PUSH_HACK_DIR"] = t.base
    enabled(t, "b", "c")
    t.flag("-suspend", exit=0, says="stop push-hack-a: listed")
    t.expect(t.list() == "a\nb\nc\n", "suspend: on but not listed, listed but off")
    t.flag("-resume", exit=0, says=[">> a: on", ">> b: on", ">> c: on"])


@store("resume names listed ids with no script and no hack.json")
def _(t):
    hack(t, "b", "run")
    os.makedirs(t.base + "/hacks/junk")
    enabled(t, "b", "gone", "junk")
    t.flag("-resume", exit=0, says=[">> gone: skipped", ">> junk: skipped", ">> b: on"])


@store("what is on cannot be written down: stop nothing")
def _(t):
    on(t, "a")
    hack(t, "b", json_text="broken\n")
    t.flag("-suspend", exit=1, says="error: cannot write down which hacks are on")
    t.expect(t.on() == ["rc2.d/S99push-hack-a"], "suspend stopped a hack it cannot bring back")


# === hack ===

@case("hack", "needs 1.5 s to stop")
def _(t):
    publish(t, "a", archive(*parts("a", program=code("1", SLOW))))
    t.act("install", "a", ok=True)
    publish(t, "a", archive(*parts("a", "2", program=code("2", SLOW))), "2")
    t.act("install", "a", ok=True)
    t.act("disable", "a", ok=True)
    t.expect(open(t.base + "/logs/a.log").read().count("saved") == 2, "was not asked to stop twice")


@case("hack", "ignores TERM")
def _(t):
    hack(t, "a", "run", code(first=DEAF))
    t.flag("-repair", exit=0, says=">> a: on")
    t.expect(len(hack_processes()) == 1, "does not run")
    t.act("enable", "a", ok=True)
    t.flag("-suspend", exit=0, says=">> a: off")


@case("hack", "ends at once")
def _(t):
    publish(t, "a", archive(*parts("a", program=code(first=ENDS))))
    t.act("install", "a", ok=True, says="installed a")
    t.act("enable", "a", ok=True)
    t.flag("-repair", exit=0, says=">> a: on")
    t.flag("-resume", exit=0, says=">> a: on")


@case("hack", "an init script that hangs")
def _(t):
    on(t, "a", "b")
    script(t, "a", 'echo "$1 push-hack-a"; exec sleep 1000\n')
    t.act("enable", "a", limit=36, status="no answer in 36 s")
    t.get("/api/installed", status=200)
    t.act("disable", "b", status=409)


@case("hack", "an init script that starts something that keeps its output open")
def _(t):
    on(t, "a")
    script(t, "a", 'echo "$1 push-hack-a"; sleep 4 & \n')
    def keeps():
        return any("sleep 4" in cmd for _, cmd, dead in processes() if not dead)
    for name, do in ("enable a", t.post("enable", "a")[1]), ("-resume", lambda: t.run("-resume")):
        r = do()
        time.sleep(0.5)  # its end closes the output a moment before it is gone
        r["still open"] = keeps()
        t.add(name, r)
        until(lambda: not keeps())
    t.expect(not t.steps[-1]["still open"], "does not wait for it")


# Says if it runs in the process group of the program: the one that this test started
GROUP = """p=$$
while :; do
    read -r line </proc/$p/stat
    set -- "${1:-}" ${line##*) }
    [ $p != $$ ] || mine=$4
    [ "$3" != %d ] && [ "$3" -gt 1 ] || break
    p=$3
done
[ "$3" = %d ] || p="no program above"
[ "$mine" = "$p" ] && echo "$1 push-hack-a: group of the program" || echo "$1 push-hack-a: ANOTHER GROUP"
"""


@case("hack", "the process group of an init script")
def _(t):
    on(t, "a")
    script(t, "a", GROUP % (os.getpid(), os.getpid()))
    same = "push-hack-a: group of the program"
    for f in "-suspend", "-resume":
        t.flag(f, exit=0, says=same)
    for verb in "disable", "enable", "remove":
        t.act(verb, "a", ok=True, says=same)


@case("hack", "cannot be stopped")
def _(t):
    hack(t, "a", "run")
    t.flag("-repair", exit=0)
    script(t, "a", 'echo "stopping push-hack-a"; echo "push-hack-a still running (pid $(cat /var/run/push-hack-a.pid))"; exit 1\n')
    t.act("disable", "a", says="push-hack-a still running (pid N)")
    t.expect(len(hack_processes()) == 1, "was stopped")
    t.act("enable", "a", says="a: did not start")
    t.act("remove", "a")


@case("hack", "PIDF names the PID file")
def _(t):
    t.env["PIDF"] = "/data/test/own.pid"
    os.makedirs("/data/test")
    hack(t, "a", "run")
    t.flag("-repair", exit=0, says=">> a: on")
    t.act("disable", "a", ok=True)
    t.act("enable", "a", ok=True)


@case("hack", "a log folder that is gone")
def _(t):
    hack(t, "a", "run")
    t.flag("-repair", exit=0)
    t.act("disable", "a", ok=True)
    shutil.rmtree(t.base + "/logs")
    t.act("enable", "a", ok=True)


# hack.json -> its text, None: no file
STRANGE = {
    "no hack.json": None,
    "hack.json is empty": "",
    "hack.json is broken": '{"id":"a",',
    "hack.json is a list": '["a"]',
    "hack.json without binary": '{"id":"a","version":"1"}',
    "binary is empty": '{"id":"a","binary":""}',
    "binary has a quote": '{"id":"a","binary":"ru\\"n"}',
    "binary has a dollar sign": '{"id":"a","binary":"$HOME/run"}',
    "binary has $(...)": '{"id":"a","binary":"$(touch /tmp/ran)run"}',
    "binary is outside": '{"id":"a","binary":"../b/run"}',
    "binary is in a folder": '{"id":"a","binary":"bin/my run"}',
}
for what, text in STRANGE.items():
    @case("hack", what, text)
    def _(t, text):
        files = {"run": code(), "bin/my run": code(), 'ru"n': code()}
        for f, data in files.items():
            write(t.base + "/hacks/a/" + f, data, 0o755)
        if text is not None:
            write(t.base + "/hacks/a/hack.json", text)
        hack(t, "b", "run")
        t.flag("-repair", says=">> b: on")
        t.act("disable", "a")
        t.act("enable", "a")
        t.act("remove", "a", ok=True)
        inside = [entry("a"), entry("a/bin"), *(entry("a/" + f, d, 0o755) for f, d in files.items())]
        publish(t, "a", archive(*inside, *([entry("a/hack.json", text)] if text is not None else [])))
        t.act("install", "a")


# === install ===

@case("install", "first install, then an update that keeps a settings file")
def _(t):
    more = [entry("a/old.txt", "old"), entry("a/ui"), entry("a/ui/page.html", "<p>1</p>")]
    publish(t, "a", archive(*parts("a", extra=more, name="Größe — 1", **WEB_UI)))
    t.act("install", "a", ok=True, says=["assigned port 7711", "starting push-hack-a", "installed a v1"])
    t.get("/api/progress", status=200)
    write(t.base + "/hacks/a/settings.json", '{"mine":1}')
    publish(t, "a", archive(*parts("a", "2", extra=[entry("a/ui"), entry("a/ui/page.html", "<p>2</p>")], post_install="Do \"this\".", **WEB_UI)), "2")
    t.get("/api/catalog", status=200, says='"update_available": true')
    t.act("install", "a", ok=True, says=["installed a v2", 'NEXT: Do "this".'])
    t.get("/api/catalog", status=200, says='"update_available": false')
    t.expect(os.path.exists(t.base + "/hacks/a/settings.json"), "settings are gone")
    t.expect(len(hack_processes()) == 1, "does not run once")


@case("install", "the archive changes files into folders and back")
def _(t):
    hack(t, "a", "run", ui="x")
    write(t.base + "/hacks/a/ui", "file")
    write(t.base + "/hacks/a/lib/x", "file in a folder")
    publish(t, "a", archive(*parts("a", "2", extra=[entry("a/ui"), entry("a/ui/x", "x"), entry("a/lib", "now a file")])))
    t.act("install", "a")


@case("install", "the installed hack has a link where the archive has a file")
def _(t):
    hack(t, "a", "run")
    write("/data/victim", "mine")
    os.symlink("/data/victim", t.base + "/hacks/a/settings")
    publish(t, "a", archive(*parts("a", "2", extra=[entry("a/settings", "new")])))
    t.act("install", "a", ok=True)


@case("install", "no such hack, no address, bad release.json")
def _(t):
    publish(t, "a")
    publish(t, "none")
    del t.catalog[1]["release_url"]
    publish(t, "bad")
    t.act("install", "nope", ok=False, says="error: no such hack: nope")
    t.act("install", "none", ok=False, says="has no github_repo or release_url")
    for text in "", "broken", "[]", "{}", '{"version":"1"}', '{"version":"","download_url":"x"}':
        serve.pages["/bad.json"] = serve.page(text.encode())
        t.act("install", "bad", ok=False)
    t.act("install", "a", ok=True)


@case("install", "requires: one installed, one core, one unknown, one to install")
def _(t):
    on(t, "there")
    for id in "there", "leaf", "middle":
        publish(t, id, requires=["leaf"] if id == "middle" else [])
    publish(t, "root", requires=["there", "push-display", "unknown", "middle", "leaf"])
    t.act("install", "root", ok=True, says=["installing dependency: leaf (required by middle)", "requires 'push-display', part of the base install",
                                           "requires 'unknown', which isn't installed"], lacks="dependency: there")


@case("install", "requires: two that need each other")
def _(t):
    publish(t, "a", requires=["b"])
    publish(t, "b", requires=["a"])
    t.act("install", "a", ok=True, says=["installed a", "installed b"])


@case("install", "requires: one that is there but off")
def _(t):
    publish(t, "b")
    publish(t, "a", requires=["b"])
    t.act("install", "b", ok=True)
    t.act("disable", "b", ok=True)
    t.act("install", "a", ok=True, lacks="dependency: b")


@case("install", "an update to a version without a program")
def _(t):
    publish(t, "a")
    t.act("install", "a", ok=True)
    publish(t, "a", archive(*parts("a", "2", binary="")), "2")
    t.act("install", "a", ok=True, says="no binary")


@case("install", "an update of a hack that is off")
def _(t):
    publish(t, "a")
    t.act("install", "a", ok=True)
    t.act("disable", "a", ok=True)
    publish(t, "a", version="2")
    t.act("install", "a", ok=True, says="installed a v2")


@case("install", "requires: a bad id, and one that cannot be installed")
def _(t):
    publish(t, "../x")
    publish(t, "a", requires=["../x"])
    publish(t, "b", requires=["c"])
    publish(t, "c", trick={"status": 404})
    t.act("install", "a", ok=False, says="error: invalid id: ../x")
    t.act("install", "b", ok=False, says="error: download failed", lacks="installed b")


# as in the self-test: 7711 and 7712 are taken. The port it had -> the one it gets
for had, gets in (None, 7713), (7714, 7714), (7711, 7713), (7703, 7713), ("7714", 7713):
    @case("install", "ports: had %r" % had, had, gets)
    def _(t, had, gets):
        hack(t, "existing-a", port=7711)
        hack(t, "existing-b", port=7712)
        hack(t, "text", port="7713")
        hack(t, "list", json_text="[]")
        if had:
            hack(t, "a", "run", port=had)
        publish(t, "a", archive(*parts("a", "2", port=1, **WEB_UI)))
        t.act("install", "a", ok=True, says="assigned port %d to a" % gets)


@case("install", "ports: only a hack with binary and one of web_ui, shadow_ui, surface")
def _(t):
    for id, binary, more in (("web", "run", WEB_UI), ("shadow", "run", {"shadow_ui": {"label": "X"}}), ("surface", "run", {"surface": {"label": "X", "color": "sky"}}),
                             ("bare", "run", {}), ("no-binary", "", WEB_UI), ("empty", "run", {"web_ui": {}})):
        publish(t, id, archive(*parts(id, binary=binary, **more)))
        t.act("install", id, ok=True, **({"says": "assigned port"} if id in ("web", "shadow", "surface") else {"lacks": "assigned port"}))


@case("install", "HTTPS: good")
def _(t):
    publish(t, "a", base=serve.HTTPS)
    registry(t, serve.HTTPS + "/catalog.json")
    t.act("install", "a", ok=True)
    t.get("/api/catalog", status=200, says='"version": "1"')


for what, bad in ("unknown CA", serve.UNKNOWN_CA), ("wrong name", serve.WRONG_NAME):
    @case("install", "HTTPS: " + what, bad)
    def _(t, bad):
        publish(t, "a", base=serve.HTTPS)
        registry(t, bad + "/catalog.json")
        t.act("install", "a", ok=False, says="error: download failed: " + bad)
        t.get("/api/catalog", status=502)
        registry(t, serve.HTTPS + "/catalog.json")
        t.start()
        for base, release_base in (bad, serve.HTTPS), (serve.HTTPS, bad):
            publish(t, "a", base=base, release_base=release_base)
            t.act("install", "a", ok=False, says="error: download failed: " + bad)
            t.get("/api/catalog", status=200)


@case("install", "a catalog on https:// that leads to http:// and file://")
def _(t):
    registry(t, serve.HTTPS + "/catalog.json")
    publish(t, "a", base=serve.HTTP, release_base=serve.HTTPS)
    t.act("install", "a", ok=True)
    publish(t, "b", base=serve.HTTPS, release_base=serve.HTTP)
    t.act("install", "b", ok=True)
    publish(t, "c", base=serve.HTTPS)
    serve.pages["/c.tar.gz"] = serve.page(status=302, to=serve.HTTP + "/a.tar.gz")
    t.act("install", "c", ok=False, says="did not contain hack.json")
    write(WORK + "/d.tar.gz", archive(*parts("d")))
    publish(t, "d", base="file://" + WORK, release_base=serve.HTTPS)
    t.act("install", "d", ok=True)


@case("install", "a catalog on file:// that leads to file://")
def _(t):
    publish(t, "a", base="file://" + WORK)
    for n in "/a.tar.gz", "/a.json", "/catalog.json":
        write(WORK + n, serve.pages[n]["body"])
    registry(t, "file://" + WORK + "/catalog.json")
    serve.pages.clear()
    t.act("install", "a", ok=True)
    t.get("/api/catalog", status=200)


# Name -> what serve.py does, if it goes well today
TRICKS = {
    "cut": ({"trick": "cut"}, False),
    "says more than there is": ({"trick": "long"}, True),
    "says less than there is": ({"trick": "short"}, False),
    "says no length": ({"trick": "no-length"}, True),
    "stops in the middle": ({"trick": "stall"}, False),
    "redirect": ({"status": 302, "to": serve.HTTP + "/other.tar.gz"}, True),
    "redirect in a circle": ({"status": 302, "to": serve.HTTP + "/a.tar.gz"}, False),
    "403": ({"status": 403}, False),
    "403 for the name Python sends": ({"trick": "no-python"}, True),
    "404": ({"status": 404}, False),
    "500": ({"status": 500}, False),
}
for what, (trick, good) in TRICKS.items():
    @case("install", "the server, for the archive of an update: " + what, trick, good)
    def _(t, trick, good):
        hack(t, "a", "run")
        t.flag("-repair", exit=0)
        data = archive(*parts("a", "2", extra=[entry("a/noise", noise(200000)), entry("a/last", "2")]))
        publish(t, "a", data, "2", trick=trick)
        serve.pages["/other.tar.gz"] = serve.page(data)
        t.act("install", "a", ok=good)
        t.get("/api/progress")

for what in "cut", "says more than there is", "says less than there is", "says no length", "redirect in a circle", "403", "500":
    @case("install", "the server, for release.json and the catalog: " + what, TRICKS[what][0])
    def _(t, trick):
        publish(t, "a")
        for name in "/a.json", "/catalog.json":
            good = serve.pages[name]
            serve.pages[name] = serve.page(good["body"], **dict(trick, **({"to": serve.HTTP + name} if "to" in trick else {})))
            t.act("install", "a")
            t.get("/api/catalog")
            serve.pages[name] = good


@case("install", "each request names program and version, also after a redirect")
def _(t):
    publish(t, "a", trick={"status": 302, "to": serve.HTTP + "/moved"})
    serve.pages["/moved"] = serve.page(archive(*parts("a")))
    t.start()
    t.get("/api/catalog", status=200)
    t.act("install", "a", ok=True)
    t.asked()
    t.expect({p for p, _ in serve.asked} == {"/catalog.json", "/a.json", "/a.tar.gz", "/moved"}, "other addresses")
    t.expect(all(name.startswith("push-catalog/") for _, name in serve.asked), "another name")


@case("install", "nobody listens at the address")
def _(t):
    publish(t, "a", base="http://127.0.0.1:9")
    t.act("install", "a", ok=False, says="error: download failed: http://127.0.0.1:9/a.json")
    registry(t, "http://127.0.0.1:9/catalog.json")
    t.start()
    t.act("install", "a", ok=False)


def fill(path):
    """Until not one byte more fits."""
    with open(path, "wb", buffering=0) as f:
        for size in 1 << 20, 4096, 1:
            try:
                while f.write(b"x" * size) == size:
                    pass
            except OSError as e:
                if e.errno != errno.ENOSPC:
                    raise


def renamed(entries, change):
    for i, _ in entries:
        i.name = change(i.name)
    return entries


# Name -> (entries, if it goes well today)
LINK, HARD = tarfile.SYMTYPE, tarfile.LNKTYPE
ARCHIVES = {
    "without hack.json": ([entry("a"), entry("a/run", code(), 0o755)], False),
    "for another id": (parts("b"), False),
    "with another hack in it": ([*parts("a"), *parts("b")], True),
    "that overwrites Push Manager": ([*parts("a"), entry("push-manager/push-manager", "bad", 0o755)], True),
    "with ./ in front": ([entry("./"), *renamed(parts("a"), lambda n: "./" + n)], True),
    "with / in front": (renamed(parts("a"), lambda n: "/" + n), True),
    "with / in front of one more entry": ([*parts("a"), entry("/data/up", "up")], True),
    "with ..": ([*parts("a"), entry("a/../../up", "up")], False),
    "with a link inside": ([*parts("a"), entry("a/link", kind=LINK, to="run"), entry("a/deep"), entry("a/deep/link", kind=LINK, to="../run")], True),
    "with a link to outside, absolute": ([*parts("a"), entry("a/link", kind=LINK, to="/etc/passwd")], True),
    "with a link to outside, relative": ([*parts("a"), entry("a/link", kind=LINK, to="../push-manager/hack.json")], True),
    "with a file through a link": ([*parts("a"), entry("a/link", kind=LINK, to="/data/victim"), entry("a/link/up", "up")], False),
    "with a file through a link that stays inside": ([*parts("a"), entry("a/deep"), entry("a/link", kind=LINK, to="deep"), entry("a/link/x", "x")], True),
    "with a hard link": ([*parts("a"), entry("a/hard", kind=HARD, to="a/run")], True),
    "with a hard link to another hack": ([*parts("a"), entry("a/hard", kind=HARD, to="push-manager/push-manager")], True),
    "with a hard link to nothing": ([*parts("a"), entry("a/hard", kind=HARD, to="a/later"), entry("a/later", "x")], False),
    "with a device": ([*parts("a"), entry("a/null", kind=tarfile.CHRTYPE, device=(1, 3))], True),
    "with a pipe": ([*parts("a"), entry("a/pipe", kind=tarfile.FIFOTYPE)], True),
    "with setuid, setgid and sticky": ([*parts("a"), entry("a/suid", "x", 0o6755), entry("a/sticky", "x", 0o1777)], True),
    "with a name with a space": ([*parts("a"), entry("a/two words", "x")], True),
    "with a name with a newline": ([*parts("a"), entry("a/two\nlines", "x")], True),
    "with a name with quotes": ([*parts("a"), entry("a/\"it's\"", "x")], True),
    "with a name that is no UTF-8": ([*parts("a"), entry("a/\udcff\udcfe", "x")], True),
    "with a name of 200 letters": ([*parts("a"), entry("a/" + "n" * 200, "x")], True),
    "with a name that comes twice": ([*parts("a"), entry("a/x", "first"), entry("a/x", "second")], True),
}
for what, (entries, good) in ARCHIVES.items():
    @case("install", "an archive " + what, entries, good)
    def _(t, entries, good):
        os.makedirs("/data/victim")
        publish(t, "a", archive(*entries))
        t.act("install", "a", ok=good)


@case("install", "a file through a link that the version before brought")
def _(t):
    os.makedirs("/data/victim")
    publish(t, "a", archive(*parts("a", extra=[entry("a/link", kind=LINK, to="/data/victim")])))
    t.act("install", "a", ok=True)
    publish(t, "a", archive(*parts("a", "2", extra=[entry("a/link/up", "up")])), "2")
    t.act("install", "a", ok=True)


@case("install", "a link to /etc, and a file through it")
def _(t):
    publish(t, "a", archive(*parts("a", extra=[entry("a/etc", kind=LINK, to="/etc")])))
    t.act("install", "a", ok=True)
    publish(t, "a", archive(*parts("a", "2", extra=[entry("a/etc/push-hack-bad", "bad")])), "2")
    t.act("install", "a", ok=True)


@case("install", "an archive that is none, is empty, or has one changed byte")
def _(t):
    hack(t, "a", "run")
    data = archive(*parts("a", "2", extra=[entry("a/noise", noise(200000)), entry("a/last", "2")]))
    half = len(data) // 2
    for what, bad in ("no gzip", b"<html>"), ("empty", b""), ("changed", data[:half] + bytes([data[half] ^ 1]) + data[half + 1:]):
        publish(t, "a", bad, "2")
        name, install = t.post("install", "a")
        t.add("%s: %s" % (name, what), install(), look=True, ok=False)


@case("install", "the disk is full")
def _(t):
    t.env["PUSH_HACK_DIR"] = "/small/push-hack"
    on(t, "b")
    hack(t, "a", "run")
    t.flag("-repair", exit=0)
    big = [entry("a/first", "2"), entry("a/big", b"x" * (30 << 20)), entry("a/last", "2")]
    publish(t, "a", archive(*parts("a", "2", extra=big)), "2")
    t.act("install", "a", ok=False)
    t.expect(len(hack_processes()) == 2, "the old version does not run, or b")
    fill(t.base + "/fill")
    t.act("disable", "b")


@case("install", "two at the same time: the second waits, then gives up")
def _(t):
    publish(t, "b")
    publish(t, "a", trick={"trick": "wait"})
    name, answer = background(t, "a")
    serve.half_sent()
    t.act("install", "b", timed=True, status=409, says=BUSY, waited="4 to 8 s")
    serve.go.set()
    t.add(name, answer(), ok=True)


@case("install", "two at the same time: the first is done soon")
def _(t):
    publish(t, "b")
    publish(t, "a", archive(*parts("a", binary="")), trick={"trick": "wait"})  # no binary: done well within the 5 s
    name, answer = background(t, "a")
    serve.half_sent()
    name_b, answer_b = background(t, "b")
    time.sleep(0.5)
    serve.go.set()
    t.add(name, answer(), ok=True)
    t.add(name_b, answer_b(), ok=True)


@case("install", "the progress in the middle")
def _(t):
    data = archive(*parts("a", extra=[entry("a/noise", noise(3 << 20))]))
    publish(t, "a", data, trick={"trick": "wait", "at": 1 << 20})
    name, answer = background(t, "a")
    serve.half_sent()
    until(lambda: t.ask("/api/progress")["body"]["done"] >= 1 << 20)
    t.get("/api/progress", status=200)
    serve.go.set()
    t.add(name, answer(), ok=True)
    t.get("/api/progress", status=200)


@case("install", "the client is gone in the middle")
def _(t):
    publish(t, "a", trick={"trick": "wait"})
    t.start()
    with socket.create_connection(("127.0.0.1", t.port)) as s:
        s.sendall(b"POST /api/install?id=a HTTP/1.1\r\nHost: 127.0.0.1:7702\r\nContent-Length: 0\r\n\r\n")
        serve.half_sent()
    time.sleep(0.5)  # the program sees that it is gone
    serve.go.set()
    until(lambda: t.lock_free() == "free")
    t.settle()
    t.get("/api/installed", status=200, says='"id": "a"')
    t.expect(t.list() == "a\n", "did not run to its end")


@case("install", "killed in the middle of the download, and started again")
def _(t):
    hack(t, "a", "run", code("old"))
    t.flag("-repair", exit=0)
    publish(t, "a", version="2", trick={"trick": "wait"})
    background(t, "a")
    serve.half_sent()
    t.power_cut()
    publish(t, "a", version="2")
    t.start()
    t.get("/api/installed", status=200)
    t.expect("old" in open(t.base + "/hacks/a/run").read(), "was not in the middle")
    t.act("install", "a", ok=True)


@case("install", "killed while the old version stops, and started again")
def _(t):
    hack(t, "a", "run", code("old", DEAF))
    t.flag("-repair", exit=0)
    publish(t, "a", version="2")
    background(t, "a")
    until(lambda: "version 2" in open(t.base + "/hacks/a/run").read())
    time.sleep(1.5)  # the old one ignores TERM for 5 s
    t.expect(len([1 for _, cmd in hack_processes() if "/run" in cmd]) == 1, "the old one does not run any more")
    t.power_cut()
    t.start()
    t.get("/api/installed", status=200)
    t.flag("-resume", exit=0, says=">> a: on")
    t.act("install", "a", ok=True)


# === remove ===

ENV = {"PUSH_CATALOG_VST3_DIR": "/data/test/vst3", "PUSH_CATALOG_PRESETS_DIR": "/data/test/presets"}


def bundle(t, presets, name="My Hack"):
    write(t.env.get("PUSH_CATALOG_VST3_DIR", "/data/.vst3") + "/%s.vst3/Contents/Resources/livedevice.json" % name, json.dumps({"socket": "/s", "presets": presets}))


def rack(path, state):
    xml = b"<Ableton><ProcessorState>\n0A000000\n</ProcessorState></Ableton>" if state else b"<Ableton><ProcessorState /></Ableton>"
    write(path, gzip.compress(xml, mtime=0))


for what, env in ("folders of a Push", {}), ("other folders", ENV):
    @case("remove", "Live devices: only what the hack wrote. " + what, env)
    def _(t, env):
        t.env.update(env)
        root = env.get("PUSH_CATALOG_PRESETS_DIR", PRESETS)
        inst, afx = root + "/Instruments/My Hack", root + "/Audio Effects/My Hack"
        hack(t, "my-hack", "run", live_devices="My Hack")
        bundle(t, [inst, afx])
        for path, state in (("/Synth.adg", 0), ("/Saved.adg", 1), ("/Unlisted.adg", 0), ("/Sounds/Pad.adg", 1), ("/Mine/Bare.adg", 0)):
            rack(inst + path, state)
        for path in "/Verb.adg", "/Old.adg":
            rack(afx + path, 0)
        write(inst + "/.livedevice-presets", '["Synth.adg", "../x", "Gone.adg"]')
        write(inst + "/Sounds/.livedevice-presets", '["Pad.adg"]')
        write(root + "/Instruments/x", "not ours")
        for d in inst, inst + "/Sounds", afx:
            write(d + "/Ableton Folder Info/cache", "x")
        t.act("remove", "my-hack", ok=True, says="removed browser entries " + afx)
        for f in "Saved.adg", "Unlisted.adg", "Mine/Bare.adg", "Ableton Folder Info/cache":
            t.expect(os.path.exists(inst + "/" + f), "took " + f)
        for f in inst + "/Synth.adg", inst + "/.livedevice-presets", inst + "/Sounds", afx:
            t.expect(not os.path.exists(f), "left " + f)


@case("remove", "Live devices: only folders right under Instruments or Audio Effects")
def _(t):
    good = PRESETS + "/Instruments/My Hack"
    hack(t, "a", "run", live_devices="My Hack")
    bundle(t, [good, "/data/keep", PRESETS + "/Instruments", good + "/../../../keep", PRESETS + "/Drums/x", PRESETS + "/Instruments/link", 5, ""])
    for d in good, "/data/keep", PRESETS + "/../keep", PRESETS + "/Drums/x", PRESETS + "/Instruments/Other":
        rack(d + "/Bare.adg", 0)
    os.symlink("/data/keep", PRESETS + "/Instruments/link")
    os.symlink("/data/keep", good + "/link")
    t.act("remove", "a", ok=True)
    t.expect(not os.path.exists(good + "/Bare.adg") and os.path.exists("/data/keep/Bare.adg"), "not the right folder")


for what, name in ("a bad name", "../.vst3/My Hack"), ("no text", ["My Hack"]), ("a name without a bundle", "Nobody"), ("nothing", None):
    @case("remove", "Live devices: hack.json names " + what, name)
    def _(t, name):
        hack(t, "a", "run", **({"live_devices": name} if name else {}))
        bundle(t, [PRESETS + "/Instruments/My Hack"])
        rack(PRESETS + "/Instruments/My Hack/Bare.adg", 0)
        t.act("remove", "a", ok=True, lacks="browser entries")


@case("remove", "Live devices: broken files")
def _(t):
    d = PRESETS + "/Instruments/"
    for id, text in ("broken-bundle", None), ("bad-manifest", "broken"), ("list-manifest", '{"x":1}'):
        hack(t, id, "run", live_devices=id)
        bundle(t, [d + id], id)
        rack(d + id + "/Bare.adg", 0)
        write(d + id + "/NoGzip.adg", "<ProcessorState />")
        if text:
            write(d + id + "/.livedevice-presets", text)
        else:
            write("/data/.vst3/%s.vst3/Contents/Resources/livedevice.json" % id, "broken")
        t.act("remove", id, ok=True)


@case("remove", "install_path: installed and removed")
def _(t):
    path = SCRIPTS + "/Fixture"
    write(path + "/old.py", "old")
    write(SCRIPTS + "/Other/mine.py", "mine")
    publish(t, "a", archive(*parts("a", binary="", install_path=path, extra=[entry("a/remote-script"), entry("a/remote-script/new.py", "new")])))
    t.act("install", "a", ok=True, says=["no binary", "payload to " + path])
    t.act("remove", "a", ok=True)
    t.expect(not os.path.exists(path) and os.path.exists(SCRIPTS + "/Other/mine.py"), "not the right folder")


# with what is there before
for path in ("/data/victim", SCRIPTS, SCRIPTS + "/PushHack", SCRIPTS + "/x/y", SCRIPTS + "/../victim", SCRIPTS + "/link/x", "victim", "/data"):
    @case("remove", "install_path is " + path, path)
    def _(t, path):
        for d in "/data/victim", SCRIPTS + "/PushHack", SCRIPTS + "/x/y", SCRIPTS + "/../victim":
            write(d + "/mine", "mine")
        os.symlink("/data/victim", SCRIPTS + "/link")
        hack(t, "b", "run", install_path=path)
        t.act("remove", "b")
        if path != "/data":  # nothing is left to install into
            publish(t, "a", archive(*parts("a", install_path=path, extra=[entry("a/remote-script"), entry("a/remote-script/new.py", "new")])))
            t.act("install", "a")


@case("remove", "install_path without remote-script/")
def _(t):
    publish(t, "a", archive(*parts("a", install_path=SCRIPTS + "/A")))
    t.act("install", "a", ok=False, says="has no remote-script/ payload")


@case("remove", "a running hack, its files and links go")
def _(t):
    publish(t, "a")
    publish(t, "b")
    t.act("install", "a", ok=True)
    t.act("install", "b", ok=True)
    t.act("remove", "a", ok=True, says=["stopping push-hack-a", "removed a"])
    t.expect(len(hack_processes()) == 1 and t.list() == "b\n", "not only a is gone")


@case("remove", "core hacks are refused, their service still runs")
def _(t):
    hack(t, "push-display", "run")
    on(t, "push-manager", "push-catalog")
    for id in CORE:
        t.act("remove", id, ok=False, says="use scripts/uninstall.sh to remove it", lacks="stop push-hack-")
    t.expect(len(t.on()) == 2, "turned one off")


@case("remove", "a hack that is not there")
def _(t):
    on(t, "b")
    for verb in "remove", "disable", "enable":
        t.act(verb, "a")
    t.expect(t.list() == "b\n", "the list changed")
