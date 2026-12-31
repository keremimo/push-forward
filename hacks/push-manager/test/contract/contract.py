#!/usr/bin/env python3
"""What community hacks rely on (docs/contract.md), tried as a hack does it, against the finished programs.
Run by scripts/test/contract_test.sh, in a container: it writes to /data and /etc and starts programs.

The hacks out there are built with the old shared code in Go ("core", v0.3.0 to v0.6.0). Its requests are in
rec/core.txt, byte by byte, and are sent from there. The answers are read as strictly as core reads them.

  python3 contract.py [NAME...]    only tests whose name has one of them
  contract.py -config HACK.JSON    is the hack "demo", as the store starts it"""
import glob
import gzip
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
import tarfile
import threading
import time
import traceback

# Written out, not from our sources: a change there must not change the test
MANAGER = ("127.0.0.1", 7701)
CATALOG = ("127.0.0.1", 7702)
TOP = "/data/push-hack"
HACKS = TOP + "/hacks"
SCREEN = HACKS + "/push-display"
LIBRARY = "/data/Music/Ableton/User Library"
BOX = "/box"  # what contract_test.sh sends
HERE = BOX + "/contract"
FRAME = 327680


# --- what core sends ---

def recorded():
    calls, frames = {}, {}
    with open(HERE + "/rec/core.txt") as f:
        for part in f.read().split("== ")[1:]:
            name, text = part.split("\n", 1)
            if name == "framebuf":  # what the hook must find in the file, for each picture
                frames = {int(n): sha for n, sha in (line.split() for line in text.split("\n") if line)}
                continue
            head, _, body = text.partition("\n\n")
            body = body.strip("\n")
            if body.startswith("@"):
                with gzip.open(HERE + "/rec/" + body[1:]) as g:
                    calls[name] = head, g.read()
            else:
                calls[name] = head, body.encode()
    return calls, frames


CALLS, FRAMES = recorded()


def raw(name, app="one"):
    """The bytes of a call. The recorded app is "one"."""
    head, body = CALLS[name]
    if app != "one":
        assert name.startswith("app "), name
        head = head.replace("X-Push-Hack-App: one", "X-Push-Hack-App: " + app).replace("?app=one&", "?app=%s&" % app)
        if len(body) < 1000:
            body = body.replace(b'"one"', b'"%s"' % app.encode())
        head = re.sub(r"Content-Length: \d+", "Content-Length: %d" % len(body), head)
    return head.replace("Host: HOST", "Host: 127.0.0.1:7701").replace("\n", "\r\n").encode() + b"\r\n\r\n" + body


def answer(s, method="POST"):
    r = http.client.HTTPResponse(s, method=method)
    r.begin()
    body = r.read()
    return r.status, gzip.decompress(body) if r.getheader("Content-Encoding") == "gzip" else body


def core(name, app="one"):
    """Status and body, 0: no answer."""
    try:
        with socket.create_connection(MANAGER, 40) as s:
            s.sendall(raw(name, app))
            return answer(s, CALLS[name][0].split(" ")[0])
    except (OSError, http.client.HTTPException) as e:
        return 0, str(e).encode()


def good(name, app="one"):
    code, body = core(name, app)
    assert code == 200, (name, app, code, body[:300])
    return body


def fields(text, **types):
    """As core reads JSON: a missing field is fine there, another type is an error. Here all must be there."""
    v = json.loads(text)
    for name, want in types.items():
        assert type(v.get(name)) in (want if isinstance(want, tuple) else (want,)), (name, v)
    return v


def session(app, call="app RunSurface none", heard=None, end=None):
    """core's RunSurface: hold the line, say "focus" and "blur", try again when it ends. Its limit: 5 s without a
    line."""
    while not (end and end.is_set()):
        focus = False
        try:
            with socket.create_connection(MANAGER, 5) as s:
                s.sendall(raw(call, app))
                r = http.client.HTTPResponse(s)
                r.begin()
                event = data = ""
                while r.status == 200 and not (end and end.is_set()):
                    line = r.readline().decode()
                    if not line:
                        break
                    line = line.rstrip("\n")
                    if line.startswith("event: "):
                        event = line[7:]
                    elif line.startswith("data: "):
                        data = line[6:]
                    elif not line and event:
                        if event in ("focus", "blur") and focus != (event == "focus"):
                            focus = event == "focus"
                            heard(event, data)
                        event = data = ""
        except (OSError, http.client.HTTPException):
            pass
        if focus:
            heard("blur", "")
        time.sleep(0.5)


# --- the hack "demo" ---

def be_hack(config):
    with open(config) as f:
        c = json.load(f)

    class Page(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            text = ("%s %s" % (c["id"], self.path)).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(text)))
            self.end_headers()
            self.wfile.write(text)

        def log_message(self, *_):
            pass

    server = http.server.HTTPServer(("", c["port"]), Page)
    print("%s %s on port %d" % (c["id"], c["version"], c["port"]), flush=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def heard(what, _):
        print(what, core("app PushFrame 5", c["id"])[0] if what == "focus" else "", flush=True)

    session(c["id"], heard=heard)


# --- a Push, as install.sh leaves it ---

def write(path, data, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data if isinstance(data, bytes) else data.encode())
    os.chmod(path, mode)


def read(path):
    with open(path, "rb") as f:
        return f.read()


def install():
    """The folders of install.sh, and files as the hook makes them."""
    for id_ in ("push-manager", "push-catalog"):
        write("%s/%s/%s" % (HACKS, id_, id_), read(BOX + "/" + id_), 0o755)
        text = read("%s/hacks/%s/hack.json" % (BOX, id_)).decode()
        text = text.replace("${USER_DATA}", "/data").replace("${CATALOG_URL}", "file://" + BOX + "/made/catalog.json")
        write("%s/%s/hack.json" % (HACKS, id_), text)
        write("/etc/init.d/push-hack-" + id_, read(BOX + "/made/push-hack-" + id_), 0o755)
    write(SCREEN + "/hack.json", read(BOX + "/hacks/push-display/hack.json"))
    # version 1, mode 0, frame 1: Push3 runs, no start picture
    write(SCREEN + "/framebuf", struct.pack("<4I", 0x50555348, 1, 0, 1) + bytes(2 * FRAME), 0o664)
    write(SCREEN + "/mirror", struct.pack("<4I", 0x4D495252, 1, 2, 0) + struct.pack("<I", 0xFFE7F3E7) * (FRAME // 4), 0o664)
    write(SCREEN + "/midiflt", struct.pack("<4I", 0x4D464C54, 0, 0, 0), 0o664)
    shutil.copytree(BOX + "/remote-script/PushHack", LIBRARY + "/Remote Scripts/PushHack")
    os.makedirs(TOP + "/logs", exist_ok=True)
    publish("demo", "1.2.3", {
        "id": "demo", "name": "Demo", "version": "1.2.3", "binary": "demo", "enabled": True, "description": "x", "author": "me",
        "web_ui": {"label": "Demo", "path": "/"},
        "shadow_ui": {"label": "DEMO", "path": "/api/shadow"},
        "surface": {"label": "DEMO", "color": "violet"},
    })


def publish(id_, version, hack):
    """Catalog entry, release.json and archive with the fields of catalog/schema.md. Only the address of release.json is
    ours: no internet here."""
    made = BOX + "/made/"
    with tarfile.open(made + id_ + ".tar.gz", "w:gz") as tar:
        for name, mode, data in (("", 0o755, None), ("/hack.json", 0o644, json.dumps(hack).encode()), ("/" + id_, 0o755, read(__file__))):
            t = tarfile.TarInfo(id_ + name)
            t.mode, t.uid, t.gid = mode, 501, 20
            if data is None:
                t.type = tarfile.DIRTYPE
            else:
                t.size = len(data)
            tar.addfile(t, io.BytesIO(data or b""))
    write(made + id_ + ".json", json.dumps({
        "version": version, "download_url": "file://%s%s.tar.gz" % (made, id_), "released_at": "2026-08-28T13:39:00Z"}))
    write(made + "catalog.json", json.dumps({"catalog_version": 2, "hacks": [{
        "id": id_, "name": id_, "description": "x", "author": "me", "homepage": "https://github.com/me/" + id_,
        "github_repo": "me/" + id_, "default_branch": "main", "asset_name": id_ + ".tar.gz",
        "release_url": "file://%s%s.json" % (made, id_)}]}))


def service(id_, what):
    r = subprocess.run(["sh", "/etc/init.d/push-hack-" + id_, what], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    assert r.returncode == 0, (id_, what, r.stdout)


# --- looking ---

def until(what, limit, f):
    end = time.monotonic() + limit
    while not f():
        assert time.monotonic() < end, "waited %s s for %s" % (limit, what)
        time.sleep(0.01)


def ask(method, path, body=b"", headers=None, to=MANAGER):
    """A request that is not from core. Status 0: no answer."""
    c = http.client.HTTPConnection(*to, timeout=40)
    try:
        c.request(method, path, body or None, headers or {})
        r = c.getresponse()
        return r.status, r.read()
    except (OSError, http.client.HTTPException) as e:
        return 0, str(e).encode()
    finally:
        c.close()


def shown(n):
    """Both halves of the shared file have this picture."""
    return hashlib.sha256(read(SCREEN + "/framebuf")[16:]).hexdigest() == FRAMES[n]


def mode():
    return read(SCREEN + "/framebuf")[8]


def buttons():
    """Has Live no buttons? And the CCs that it still gets."""
    low, high = read(SCREEN + "/midiflt"), read(SCREEN + "/midipass")
    bit = lambda b, n: b[5 + n // 8] >> (n % 8) & 1  # noqa: E731
    return low[4] != 0, [cc for cc in range(128) if (bit(low, cc) if cc < 88 else bit(high, cc - 88))]


def live_has_all():
    return not buttons()[0] and mode() == 0


def surface():
    code, text = ask("GET", "/api/surface")
    return json.loads(text) if code == 200 else {"entries": []}  # it starts again


def running(id_):
    return any(e["ID"] == id_ and e["App"] is True and e["Running"] is True for e in surface()["entries"])


class App:
    """A hack with a card in Home, put there by hand, in this process."""

    def __init__(self, id_, call="app RunSurface none"):
        self.id, self.told, self.end = id_, [], threading.Event()
        write("%s/%s/hack.json" % (HACKS, id_), json.dumps({
            "id": id_, "name": id_, "port": 7790, "binary": "", "surface": {"label": id_.upper(), "color": "violet"}}))
        self.thread = threading.Thread(target=session, args=(id_, call, lambda *news: self.told.append(news), self.end), daemon=True)
        self.thread.start()
        try:
            until(id_ + " to be connected", 10, lambda: running(id_))
        except BaseException:
            self.__exit__()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.end.set()
        shutil.rmtree("%s/%s" % (HACKS, self.id))
        self.thread.join(10)  # sees the end at the next line, one each second

    def hears(self, want, limit=3):
        until("%s to hear %s" % (self.id, want), limit, lambda: self.told)
        got, data = self.told.pop(0)
        assert got == want, (self.id, got)
        return data

    def __call__(self, call):
        return good("app " + call, self.id)


# --- the tests ---

def test_old_hack_takes_the_screen():
    """From before Home, for example Keyboard Visualizer."""
    status = lambda: fields(good("DisplayStatus"), connected=bool, mode=int)  # noqa: E731
    assert status() == {**status(), "connected": True, "mode": 0}
    good("SetMode 2")
    assert status()["mode"] == mode() == 2
    for call, n in (("PushImage 1", 1), ("PushFrame 2", 2), ("PushImage 1", 1), ("Push 2", 2)):
        good(call)
        assert shown(n), call
    good("PushImage small")
    good("Push gray")
    assert not shown(2)
    midi = lambda: fields(good("MidiFilterStatus"), enabled=bool, pass_cc=(list, type(None)))  # noqa: E731
    good("SetMidiFilterPass true 85,86")
    assert buttons() == (True, [85, 86])
    assert midi() == {**midi(), "enabled": True, "pass_cc": [85, 86]}
    # core knows from this field that Push Manager can do lists: without it, a hack never takes the buttons
    assert "pass_cc" in midi()
    good("SetMidiFilterPass true nil")
    assert buttons() == (True, [])
    good("SetMidiFilterPass true 85,86")
    good("SetMidiFilter true")
    assert buttons() == (True, [])
    good("SetMidiFilter false")
    assert midi()["enabled"] is False and midi()["pass_cc"] == []
    good("SetMode 0")
    assert live_has_all()


def test_requests_without_core():
    """Other languages, curl. Same requests, less careful."""
    frame = CALLS["PushFrame 2"][1]

    def post(path, body, headers, want):
        code, text = ask("POST", path, body, headers)
        assert code == want, (path, headers, code, text)

    form = {"Content-Type": "application/x-www-form-urlencoded"}  # curl -d
    post("/api/display/mode", '{"mode":2}', form, 200)
    post("/api/display/mode", '{"mode": 2, "unknown": [1]}\n', {}, 200)
    post("/api/display/mode", '{"mode":3}', {}, 400)
    post("/api/display/mode", "", {}, 400)
    post("/api/display/frame", frame, form, 200)
    assert shown(2)
    post("/api/display/frame", "short", {}, 400)
    post("/api/midi/filter", '{"enabled":false}', form, 200)
    good("PushImage 1")
    # in pieces, without a length
    post("/api/display/frame", iter([frame[:1000], frame[1000:]]), {}, 200)
    assert shown(2)
    # curl waits for "100 Continue" with much data
    with socket.create_connection(MANAGER, 5) as s:
        s.sendall(b"POST /api/display/frame HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: %d\r\n\r\n" % FRAME)
        got = b""
        while not got.endswith(b"\r\n\r\n"):
            more = s.recv(1)
            assert more, got
            got += more
        assert got.startswith(b"HTTP/1.1 100 "), got
        s.sendall(frame)
        assert answer(s)[0] == 200
    # a hack's own page is on another port: may not post, its server may
    page = {"Origin": "http://push.local:7711", "Sec-Fetch-Site": "same-site"}
    post("/api/display/mode", '{"mode":0}', page, 403)
    assert mode() == 2
    assert ask("GET", "/api/display/status", headers=page)[0] == 200
    post("/api/display/mode", '{"mode":0}', {}, 200)
    # HTTP/1.0, and the connection ends
    with socket.create_connection(MANAGER, 5) as s:
        s.sendall(b"GET /api/live/tempo HTTP/1.0\r\n\r\n")
        text = s.makefile("rb").read()
    assert b"200 OK" in text and b'"bpm": 97.5' in text, text


def test_mirror():
    code, data = ask("GET", "/api/display/mirror/frame")
    assert code == 200 and data.startswith(b"\x89PNG"), code


def test_live():
    v = fields(good("Tempo"), ok=bool, bpm=(int, float))
    assert v["ok"] and v["bpm"] == 97.5
    v = fields(good("LiveScale"), ok=bool, supported=bool, root=int, name=str, intervals=list, mode=bool)
    assert v == {**v, "ok": True, "supported": True, "root": 9, "name": "Minor", "intervals": [0, 2, 3, 5, 7, 8, 10], "mode": True}
    v = fields(good("LiveListen on Contract"), ok=bool, on=bool, track=bool, input=str, channel=str, output=str, monitoring=int, source=str)
    assert v == {**v, "ok": True, "on": True, "track": True, "output": "Contract", "source": "Bass", "channel": "Post FX"}
    v = fields(core("LiveListen on No such port")[1], ok=bool, error=str, outputs=list)
    assert not v["ok"] and v["error"] and v["outputs"] and all(type(o) is str for o in v["outputs"]), v
    v = fields(good("LiveListen off"), ok=bool, on=bool)
    assert v["ok"] and not v["on"]
    for path in ("play", "stop"):
        code, text = ask("POST", "/api/live/" + path)
        assert code == 200 and b'"ok": true' in text, (path, code, text)


def test_remote_script():
    """Hacks talk to the script directly too: name, port, socket, first message."""
    for family, address in ((socket.AF_INET, ("127.0.0.1", 7704)), (socket.AF_UNIX, "/tmp/push-hack.sock")):
        with socket.socket(family) as s:
            s.settimeout(5)
            s.connect(address)
            lines = s.makefile("rb")
            s.sendall(b'{"id":7,"cmd":"hello"}\n')
            v = fields(lines.readline(), id=int, ok=bool, data=dict)
            assert v["id"] == 7 and v["ok"] and v["data"]["protocol"] == 1 and v["data"]["script_version"], v
            gone = {"arrangement", "browser", "clip", "device", "listen", "notes", "session", "track", "transport"} - set(v["data"]["namespaces"])
            assert not gone, gone
            s.sendall(b'{"id":8,"cmd":"subscribe","topics":["transport"]}\n')
            v = fields(lines.readline(), id=int, ok=bool)
            assert v["id"] == 8 and v["ok"], v
            v = fields(lines.readline(), t=str, topic=str, data=dict)
            assert v["t"] == "event" and v["topic"] == "transport" and v["data"]["tempo"] == 97.5, v


def test_app_of_home():
    good("HasSwitcher")
    with App("one", "app RunSurface 85,86,110") as one, App("two") as two:
        one("SurfaceStatus")
        card = next(e for e in surface()["entries"] if e["ID"] == "one")
        assert card["Label"] == "ONE" and card["Status"] == ["LINE 1", "LINE 2"], card
        assert core("app PushFrame 5")[0] == 409, "an app may draw before it has the surface"
        one("SurfaceOpen")
        one.hears("focus")
        assert buttons() == (True, [85, 86, 110]) and mode() == 2, (buttons(), mode())
        one("PushFrame 5")
        assert shown(5)
        one("PushImage 6")
        assert shown(6)
        # nobody else
        for call, app in (("app PushFrame 5", "two"), ("PushImage 1", "one"), ("SetMode 0", "one"), ("app SetMidiFilter false", "two"),
                          ("app SurfaceOpen", "two"), ("app SurfaceLeave live", "two")):
            assert core(call, app)[0] == 409, (call, app, core(call, app))
        assert shown(6) and mode() == 2
        # the old calls stay allowed for the owner
        one("SetMode 2")
        one("SetMidiFilterPass true 85")
        # listening: Live has the buttons, the app the screen
        one("SurfaceInput false")
        assert not buttons()[0] and mode() == 2
        one("SurfaceInput true")
        assert buttons()[0]
        one("SurfaceLeave live")
        one.hears("blur")
        assert live_has_all() and surface()["owner"] == "outside"
        two("SurfaceOpen")
        two.hears("focus")
        two("SurfaceLeave home")
        two.hears("blur")
        assert surface()["owner"] == "home"
        two("SurfaceOpen")
        two.hears("focus")
        # it crashes: Home, not a dead screen
        two.end.set()
        until("Home", 5, lambda: surface()["owner"] == "home")
        one("SurfaceOpen")
        one("SurfaceLeave live")


def test_pads_and_focus_info():
    """Pads stay with Live, and the app is told how it was opened."""
    with App("pads", "app RunSurface pads 85,100") as a:
        a("SurfaceOpen")
        v = fields(a.hears("focus"), input=bool, device_view=bool)
        assert v["input"] and not v["device_view"], v
        assert buttons() == (True, [85, 100]) and read(SCREEN + "/midipass")[4] == 1
        a("SurfaceLeave live")
        assert read(SCREEN + "/midipass")[4] == 0


def test_app_for_a_plugins_window():
    """An app that shows a plugin's own window ("plugin_view"): no card in Home, a session with its part of the pads,
    and the window only while the screen is its own for that. The window itself needs Live and a Push."""
    write(HACKS + "/view/hack.json", json.dumps({
        "id": "view", "name": "view", "port": 7791, "binary": "", "surface": {"label": "VIEW", "plugin_view": True}}))
    try:
        assert installed()["view"]["surface"].get("plugin_view") is True, installed()["view"]
        assert all(e["ID"] != "view" for e in surface()["entries"]), "a card in Home"
        path = "/api/surface/session?app=view&pass_cc=85&pads=1&region="
        for bad in ("7,0,2,2", "6,0,2", "a,b,c,d"):
            code, text = ask("GET", path + bad)
            assert code == 400, (bad, code, text)
        with socket.create_connection(MANAGER, 5) as s:
            s.sendall(("GET %s6,0,2,2 HTTP/1.0\r\n\r\n" % path).encode())
            r = http.client.HTTPResponse(s)
            r.begin()
            assert r.status == 200, r.status
            assert r.readline() == b"event: ready\n", "no session"
            # the screen is not its own
            mine = {"X-Push-Hack-App": "view", "Content-Type": "application/json"}
            for call, body in (("open", "{}"), ("tell", '{"window": "1", "lines": ""}')):
                code, text = ask("POST", "/api/window/" + call, body, mine)
                assert code == 409, (call, code, text)
            assert ask("POST", "/api/window/open", "{}")[0] == 409, "without the app's name"
            assert ask("GET", "/api/window/open", headers=mine)[0] == 405
            # a window that it never got
            code, text = ask("POST", "/api/window/rest", '{"window": "1"}', mine)
            assert code == 200 and fields(text, ok=bool)["ok"] is False, (code, text)
    finally:
        shutil.rmtree(HACKS + "/view")


def test_unknown_app():
    """Only installed apps get a session."""
    code, text = core("app RunSurface none", "nobody")
    assert code == 404, (code, text)


def test_a_sign_of_life():
    """core gives the session up after 5 s without a line, and takes the screen away from the app."""
    write(HACKS + "/alive/hack.json", json.dumps({
        "id": "alive", "name": "alive", "port": 7790, "binary": "", "surface": {"label": "A", "color": "violet"}}))
    with socket.create_connection(MANAGER, 5) as s:
        s.sendall(raw("app RunSurface none", "alive"))
        r = http.client.HTTPResponse(s)
        r.begin()
        assert r.status == 200, r.status
        end = time.time() + 7
        last = time.time()
        longest = 0
        while time.time() < end:
            assert r.readline(), "closed"
            longest, last = max(longest, time.time() - last), time.time()
        assert longest < 3, longest
    shutil.rmtree(HACKS + "/alive")


def test_tab_of_a_hack():
    """A tab in the list on the Push ("shadow_ui"): asked for its view again and again, and drawn. Presses need ALSA:
    screen/list/tests.rs."""
    asked = []

    class Tab(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            asked.append(self.path)
            rows = ["row", "another row"] + (["a third row"] if len(asked) > 4 else [])
            self.send_response(200)
            self.end_headers()  # no length
            self.wfile.write(json.dumps({"title": "T", "rows": rows, "cursor": 1, "buttons": ["", "DO"], "hint": "H"}).encode())

        def log_message(self, *_):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Tab)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    write(HACKS + "/tab/hack.json", json.dumps({
        "id": "tab", "name": "Tab", "port": server.server_port, "binary": "", "shadow_ui": {"label": "TAB", "path": "/api/shadow"}}))
    try:
        code, text = ask("POST", "/api/surface/open", '{"id":"tab"}')
        assert code == 200, (code, text)
        until("3 questions", 5, lambda: len(asked) >= 3)
        before = read(SCREEN + "/framebuf")
        assert before[8] == 2 and any(before[16:]), "nothing on the screen"
        until("the third row on the screen", 5, lambda: read(SCREEN + "/framebuf")[16:] != before[16:])
        assert set(asked) == {"/api/shadow"}, asked
        with App("one") as a:  # an app closes the list
            a("SurfaceOpen")
            a.hears("focus")
            a("SurfaceLeave live")
            assert live_has_all()
    finally:
        server.shutdown()
        shutil.rmtree(HACKS + "/tab")


def installed():
    return {h["id"]: h for h in json.loads(ask("GET", "/api/hacks/installed")[1])}


def test_port_of_a_service():
    """Hacks with sound find push-audio-loopback so."""
    id_ = "push-audio-loopback"
    write("%s/%s/hack.json" % (HACKS, id_), json.dumps({"id": id_, "name": "Audio", "binary": id_, "port": 7733}))
    try:
        assert installed()[id_]["port"] == 7733
    finally:
        shutil.rmtree(HACKS + "/" + id_)


def store(what, id_):
    code, text = ask("POST", "/api/%s?id=%s" % (what, id_), to=CATALOG)
    assert code == 200 and json.loads(text)["ok"] is True, (what, id_, code, text)


def test_hack_from_the_catalog():
    """From the catalog to the screen: install, service, port, log, start from Home, off, on, remove."""
    script = "/etc/init.d/push-hack-demo"
    log = lambda: read(TOP + "/logs/demo.log").decode()  # noqa: E731
    links = lambda: glob.glob("/etc/rc?.d/S??push-hack-demo")  # noqa: E731
    store("install", "demo")
    assert os.access(script, os.X_OK) and links()
    until("the hack to be connected", 10, lambda: running("demo"))
    h = installed()["demo"]
    port = h["port"]
    assert port >= 7711 and h == {**h, "enabled": True, "name": "Demo", "web_ui": {"label": "Demo", "path": "/"}, "shadow_ui": {
        "label": "DEMO", "path": "/api/shadow"}, "surface": {"label": "DEMO", "color": "violet"}}, h
    assert "demo 1.2.3 on port %d" % port in log(), log()
    assert ask("GET", "/x", to=("127.0.0.1", port))[1] == b"demo /x"
    assert read(TOP + "/enabled-hacks") == b"demo\n"
    focused = lambda: surface().get("app") == "demo" and shown(5)  # noqa: E731
    good("app SurfaceOpen", "demo")
    until("its picture", 5, focused)
    good("app SurfaceLeave live", "demo")
    until("blur", 3, lambda: "blur" in log())
    # Home starts one that ended
    service("demo", "stop")
    until("its end", 5, lambda: not running("demo"))
    good("app SurfaceOpen", "demo")
    until("Home to start it", 15, focused)
    good("app SurfaceLeave live", "demo")
    # off: nowhere in Home, and it does not start with the Push
    store("disable", "demo")
    until("its end", 5, lambda: not running("demo"))
    assert installed()["demo"]["enabled"] is False and not links()
    store("enable", "demo")
    until("the hack to be connected", 10, lambda: running("demo"))
    # an update keeps the port and the files of the hack
    write(HACKS + "/demo/own.json", "x")
    store("install", "demo")
    assert os.path.exists(HACKS + "/demo/own.json") and installed()["demo"]["port"] == port
    store("remove", "demo")
    assert not os.path.exists(HACKS + "/demo") and not os.path.exists(script) and not links()


def test_manager_starts_again():
    """An update, a crash: the app hears blur and is back by itself."""
    with App("one", "app RunSurface 85,86,110") as a:
        a("SurfaceOpen")
        a.hears("focus")
        service("push-manager", "restart")
        a.hears("blur", 10)
        assert live_has_all()
        until("the app to be back", 15, lambda: running("one"))
        a("SurfaceOpen")
        a.hears("focus")
        a("SurfaceLeave live")


def main(only):
    if not os.path.exists("/.dockerenv") or os.environ.get("CONTRACT_BOX") != "1":
        sys.exit("only in the container of scripts/test/contract_test.sh")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    tests = [f for n, f in globals().items() if n.startswith("test_") and (not only or any(o in n for o in only))]
    if not tests:
        sys.exit("no such test")
    shutil.rmtree("/data", ignore_errors=True)
    install()
    live = subprocess.Popen(["python3", "-B", HERE + "/live.py", BOX + "/remote-script"])
    bad = 0
    try:
        service("push-manager", "start")
        service("push-catalog", "start")
        until("Push Manager and its screen", 20, lambda: b'"connected":true' in core("DisplayStatus")[1].replace(b" ", b""))
        until("Push Catalog", 20, lambda: ask("GET", "/api/installed", to=CATALOG)[0] == 200)
        # 200 also while nobody listens: only the text says it
        until("the script", 20, lambda: json.loads(core("Tempo")[1]).get("ok"))
        for f in tests:
            start, word = time.monotonic(), "ok"
            try:
                f()
            except Exception:  # the next one can still say something
                traceback.print_exc()
                bad, word = bad + 1, "FAIL"
            print("%s: %s (%.1f s)" % (word, f.__name__, time.monotonic() - start), flush=True)
    except BaseException:
        bad += 1
        raise
    finally:
        live.kill()
        for id_ in ("demo", "push-catalog", "push-manager"):
            if os.path.exists("/etc/init.d/push-hack-" + id_):
                subprocess.run(["sh", "/etc/init.d/push-hack-" + id_, "stop"])
            if bad and os.path.exists("%s/logs/%s.log" % (TOP, id_)):
                print("--- %s.log\n%s" % (id_, read("%s/logs/%s.log" % (TOP, id_)).decode(errors="replace")))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "-config":
        be_hack(sys.argv[2])
    else:
        main(sys.argv[1:])
