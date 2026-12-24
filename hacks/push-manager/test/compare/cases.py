"""The cases of the comparison test. Each gets new, empty disks and a Case (drive.py).
Expectations (status=, says= ...) are only what every good program does: they prove that a case
tests what its name says. All else is recorded, not demanded: faults of Go are repaired one by one."""
import contextlib
import ctypes
import glob
import json
import mmap
import os
import random
import re
import signal
import socket
import stat
import struct
import subprocess
import threading
import time
import urllib.parse
import zlib

from drive import FAKE, HACKS, MEDIA, MUSIC, OURS, OUTSIDE, SCREEN, descriptors, meminfo, mount, only_in_box, open_files, png, processes, until

only_in_box()
ALL = []
M = MUSIC
JSON = {"Content-Type": "application/json"}
SECRET = b"SECRET: nobody may read this\n"


def case(group, name, *args, data="1500m"):
    def add(f):
        ALL.append((group, name, data, (lambda t: f(t, *args)) if args else f))
        return f
    return add


def q(path):
    return urllib.parse.quote(path if isinstance(path, bytes) else path.encode("utf-8", "surrogateescape"))


def noise(size, seed=1):
    return random.Random(seed).getrandbits(8 * size).to_bytes(size, "big") if size else b""


def form(*parts, boundary="xXxBoundaryxXx"):
    """(name, data) is a field, (name, filename, data) a file. Returns body and headers."""
    out = b""
    for p in parts:
        name = p[1] if isinstance(p[1], bytes) and len(p) == 3 else str(p[1]).encode()
        out += b"--" + boundary.encode() + b'\r\nContent-Disposition: form-data; name="' + p[0].encode() + b'"'
        out += b'; filename="' + name + b'"\r\nContent-Type: application/octet-stream' if len(p) == 3 else b""
        out += b"\r\n\r\n" + (p[-1] if isinstance(p[-1], bytes) else p[-1].encode()) + b"\r\n"
    return out + b"--" + boundary.encode() + b"--\r\n", {"Content-Type": "multipart/form-data; boundary=" + boundary}


def upload(t, folder, *parts, name=None, **want):
    body, headers = form(*parts)
    what = ", ".join("%s=%s" % (p[0], p[1]) for p in parts)
    return t.do("/api/upload?path=" + q(folder), "POST", body, headers, name=name or "upload to %s: %s" % (folder, what), **want)


def listed(t, path, more="", **want):
    return t.do("/api/list?path=" + q(path) + more, **want)


def download(t, path, more="", headers=None, **want):
    return t.do("/api/download?path=" + q(path) + more, headers=headers, **want)


def delete(t, path, more="", **want):
    return t.do("/api/delete?path=" + q(path) + more, "DELETE", **want)


def copy(t, src, dst, **want):
    return t.post("copy", {"src": src, "dst": dst}, **want)


def rename(t, old, new, **want):
    return t.post("rename", {"old": old, "new": new}, **want)


# --- web ---

READ = {"roots": "", "list": "?path=" + M, "download": "?path=" + M + "/a.wav", "stats": "", "status": "", "input/usbhid/status": "",
        "display/screenshot": "", "display/mirror": "", "display/mirror/frame": ""}
WRITE = "upload", "delete", "rename", "copy", "unmount", "input/usbhid"
METHODS = "GET", "POST", "DELETE", "HEAD", "OPTIONS", "PUT"


def modprobe(t, text="exit 0"):
    with open(FAKE + "/modprobe", "w") as f:
        f.write("#!/bin/sh\necho \"$*\" >>/tmp/modprobe\n%s\n" % text)
    os.chmod(FAKE + "/modprobe", 0o755)


def acting(t, route, n):
    """A request that really does something: (query, body, headers)."""
    f = "%s/%s-%s" % (M, route.replace("/", "-"), n)
    if route == "upload":
        return "?path=" + M, *form(("file", os.path.basename(f), "new"))
    if route == "unmount":
        t.drive("d-%s" % n)
        return "?path=%s/d-%s" % (MEDIA, n), None, {}
    t.write(f, "old")
    if route == "delete":
        return "?path=" + f, None, {}
    return "", json.dumps({"enabled": True} if route == "input/usbhid" else {"old": f, "new": f + "-2"} if route == "rename" else {"src": f, "dst": f + "-2"}).encode(), JSON


@case("web", "each reading route with each method")
def _(t):
    t.write(M + "/a.wav", "sound")
    hook_files(t)
    for route, query in READ.items():
        for m in METHODS:
            t.do("/api/%s%s" % (route, query), m)
    t.expect(t.steps[1]["step"].startswith("POST") and all(s["status"] == 200 for s in t.steps if s["step"].startswith("GET")), "a GET is not good")


for route in WRITE:
    @case("web", "%s with each method, also from other web sites" % route, route)
    def _(t, route):
        modprobe(t)
        for m in METHODS:
            query, body, headers = acting(t, route, m)
            t.do("/api/%s%s" % (route, query), m, body, headers)
        for n, more in enumerate(({"Origin": "http://else.test"}, {"Origin": "http://push.local:7701"}, {"Origin": "http://push.local:7702"},
                                  {"Origin": "null"}, {"Sec-Fetch-Site": "cross-site"}, {"Sec-Fetch-Site": "same-site"}, {"Sec-Fetch-Site": "same-origin"},
                                  {"User-Agent": "Mozilla/5.0"}, {"User-Agent": "curl/8"})):
            for m in "GET", "POST":
                query, body, headers = acting(t, route, "%s%d" % (m, n))
                r = t.do("/api/%s%s" % (route, query), m, body, {**headers, **more})
                t.expect(m == "GET" or "else.test" not in str(more) or r["status"] == 403, "another web site gets in")


@case("web", "reading from another web site, and answers for a browser")
def _(t):
    t.write(M + "/a.wav", "sound")
    hook_files(t)
    for route, query in READ.items():
        for headers in ({"Origin": "http://else.test"}, {"Origin": "http://else.test:7701", "Sec-Fetch-Site": "cross-site"}, {"Origin": "http://push.local:7701"}, {"Origin": "http://push.local:7711"},
                        {"Origin": "https://PUSH.local"}, {"Origin": "http://push.local.else.test"}, {"Origin": "null"}, {"Origin": "file://push.local"}, {"Origin": "x"}, {"Origin": ""},
                        {"Sec-Fetch-Site": "cross-site"}, {"Sec-Fetch-Site": "same-site"}, {"Sec-Fetch-Site": "same-origin"}, {"Referer": "http://else.test/"},
                        {"Host": "192.0.2.7:7701", "Origin": "http://192.0.2.7"}, {"Host": "[::1]:7701", "Origin": "http://[::1]:80"}, {"Host": "", "Origin": "http://"},
                        {"User-Agent": "Mozilla/5.0", "Accept-Encoding": "gzip, br"}):
            t.do("/api/%s%s" % (route, query), headers=headers)
    for route in [*READ, *WRITE]:
        for origin in "http://else.test", "http://push.local:7711":
            t.do("/api/" + route, "OPTIONS", headers={"Origin": origin, "Access-Control-Request-Method": "POST"})


@case("web", "addresses that are a little wrong")
def _(t):
    t.write(M + "/a.wav", "sound")
    for path in ("//api/list", "/api//list?path=" + M, "/api/list/", "/api/list/?path=" + M, "/api/LIST", "/api/../api/list?path=" + M, "/api/./roots",
                 "/api/%6cist?path=" + M, "/api/list%2f", "/api/roots?", "/api/none", "/api/", "/api/display/mirror/", "/api/display/mirror/none",
                 "/api/download/a.wav", "http://push.local:7701/api/list?path=" + M, "*"):
        t.do(path)
        t.do(path, "POST", b"")


@case("web", "values that are missing, empty, double or badly escaped")
def _(t):
    t.write(M + "/a.wav", "a")
    t.write(M + "/b.wav", "b")
    t.write(M + "/a b+c.wav", "c")
    for route in "list", "download", "delete", "unmount", "upload":
        body, headers = form(("file", "u.wav", "u")) if route == "upload" else (None, {})
        for query in ("", "?", "?path", "?path=", "?PATH=" + M, "?path=%zz", "?path=" + M + "%", "?path=%2", "?path=" + M + "%2Fa.wav;x=1", "?x=%zz&path=" + M + "/none",
                      "?path=%s/a.wav&path=%s/b.wav" % (M, M), "?path=" + M + "/a+b%2Bc.wav", "?path=" + M + "/a%20b+c.wav", "?path=%00", "?path=" + M + "/a%00b",
                      "?path=.", "?path=..", "?path=/", "?path=a.wav", "?path=" + M + "/../../etc", "?path=/data/Musical", "?path=/data", "?path=%20" + M, "?path=" + M + "%0A"):
            t.do("/api/%s%s" % (route, query), "POST" if body or route in ("delete", "unmount") else "GET", body, headers)
    for query in "?advanced", "?advanced=0", "?advanced=1", "?advanced=true", "?advanced=1&advanced=0", "?advanced=0&advanced=1", "?advanced=%31":
        t.do("/api/roots" + query)
        t.do("/api/list" + query + "&path=/data")
    for query in "?recursive=1", "?recursive=TRUE", "?recursive=", "?recursive=true&recursive=false", "?recursive=false&recursive=true":
        t.write(M + "/full/a", "a")
        t.do("/api/delete%s&path=%s/full" % (query, M), "DELETE")


BODIES = [("nothing", b""), ("no JSON", b"src=a"), ("null", b"null"), ("a list", b"[]"), ("a text", b'"a"'), ("empty", b"{}"), ("cut", b'{"%s": "'),
          ("keys in capitals", b'{"%S": "@/a", "%D": "@/caps"}'), ("a key more", b'{"%s": "@/a", "%d": "@/more", "x": {"y": [1]}}'),
          ("keys twice", b'{"%s": "@/none", "%s": "@/a", "%d": "@/twice"}'), ("text behind it", b'{"%s": "@/a", "%d": "@/behind"} and more'),
          ("a second one behind it", b'{"%s": "@/a", "%d": "@/second"}{}'), ("line break behind it", b'{"%s": "@/a", "%d": "@/line"}\n \r\n'),
          ("a number", b'{"%s": 1, "%d": "@/number"}'), ("null as value", b'{"%s": null, "%d": "@/null"}'), ("empty values", b'{"%s": "", "%d": ""}'),
          ("escapes", b'{"%s": "\\u0040/\\u0061", "%d": "@/\\u00e4\\ud83d\\ude00"}'), ("half an escape", b'{"%s": "@/a", "%d": "@/half\\ud83d"}'),
          ("bytes that are no text", b'{"%s": "@/a", "%d": "@/b\xff"}'), ("a mark in front", b'\xef\xbb\xbf{"%s": "@/a", "%d": "@/mark"}'),
          ("64 KiB and more", b'{"%s": "@/a", "%d": "@/big", "x": "' + b"x" * 70000 + b'"}'), ("a zero byte", b'{"%s": "@/a", "%d": "@/z\\u0000z"}')]

for route, one, two in ("copy", b"src", b"dst"), ("rename", b"old", b"new"), ("input/usbhid", b"enabled", b"x"):
    @case("web", "%s: bodies that are a little wrong" % route, route, one, two)
    def _(t, route, one, two):
        modprobe(t)
        for name, body in BODIES:
            t.write(M + "/a", "a")
            t.changed()  # a refused step before must not show in this one
            body = body.replace(b"%s", one).replace(b"%d", two).replace(b"%S", one.upper()).replace(b"%D", two.upper())
            body = body.replace(b"@", M.encode()).replace(b"\\u0040", M.encode())
            t.do("/api/" + route, "POST", body, JSON, name="%s: %s" % (route, name))
        t.write(M + "/a", "a")
        body = json.dumps({"enabled": True} if two == b"x" else {one.decode(): M + "/a", two.decode(): M + "/type"}).encode()
        t.do("/api/" + route, "POST", body, {"Content-Type": "text/plain"}, status=200)
        if two == b"x":
            for v in b"false", b"1", b'"true"':
                t.do("/api/" + route, "POST", b'{"enabled": ' + v + b"}", name="%s: %s" % (route, v.decode()))


@case("web", "input/usbhid: capitals in the key, no key")
def _(t):
    modprobe(t)
    for body in b'{"Enabled": true}', b'{"ENABLED": false}', b'{"enabled": true, "Enabled": false}', b"{}", b'{"enabled": true} x', b"{", b"":
        with contextlib.suppress(FileNotFoundError):
            os.remove("/tmp/modprobe")
        t.changed()
        t.do("/api/input/usbhid", "POST", body, JSON, name="usbhid: %s" % body.decode())


@case("web", "private headers from outside have no effect, and never come out")
def _(t):
    t.write(M + "/a.wav", "sound")
    t.write(M + "/f/b", "b")
    hook_files(t)
    lie = {"Push-Part-File": "1", "Push-Part-Battery": "50;Charging", "Push-Part-Else": "x", "push-part-file": "2"}
    for route, query in {**READ, "download ": "?path=" + M + "/f"}.items():
        r = t.do("/api/%s%s" % (route.strip(), query), headers=lie)
        t.expect(not any(h.startswith("push-part") for h in r["headers"]), "a private header comes out")
        t.expect("battery" not in (r["body"] if isinstance(r["body"], dict) else {}), "battery from outside")
    body, headers = form(("file", "u.wav", "u"))
    t.do("/api/upload?path=" + M, "POST", body, {**headers, **lie}, status=200)
    t.do("/api/delete?path=" + M + "/u.wav", "DELETE", headers=lie, status=200)


@case("web", "one connection for many requests, HTTP/1.0, Expect, and pieces")
def _(t):
    t.write(M + "/a.wav", noise(70000))
    body, headers = form(("file", "u.wav", noise(5000)))
    copied = json.dumps({"src": M + "/a.wav", "dst": M + "/c.wav"}).encode()
    todo = [("/api/roots", "GET", None, {}), ("/api/download?path=%s/a.wav" % M, "GET", None, {}), ("/api/download?path=" + M, "GET", None, {}),
            ("/api/upload?path=" + M, "POST", body, headers), ("/api/list", "GET", None, {}), ("/api/copy", "POST", copied, JSON), ("/api/copy", "POST", copied, JSON),
            ("/api/list?path=/etc", "GET", None, {}), ("/api/download?path=%s/a.wav" % M, "HEAD", None, {}), ("/api/delete?path=%s/c.wav" % M, "DELETE", None, {}), ("/api/none", "GET", None, {}), ("/api/roots", "GET", None, {})]
    with t.connect() as s:
        for path, method, data, more in todo:
            s.sendall(t.head(path, method, more, None if data is None else len(data)) + (data or b""))
            t.add("same connection: %s %s" % (method, path), t.answer(s, method, path))
    with t.connect() as s:  # sent before the first answer is there
        s.sendall(b"".join(t.head(p) for p in ("/api/roots", "/api/list", "/api/download?path=%s/a.wav" % M)))
        for p in "/api/roots", "/api/list", "/api/download":
            t.add("all at once: " + p, t.answer(s, "GET", p))
    with t.connect() as s:
        s.sendall(b"GET /api/list HTTP/1.0\r\n\r\n")
        t.add("HTTP/1.0", t.answer(s, "GET", "/api/list"), status=200)
    with t.connect() as s:  # curl does this with every bigger upload
        s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Expect": "100-continue"}, len(body)))
        first = s.recv(1000)
        s.sendall(body)
        t.add("Expect: 100-continue", {"first": first.decode(), **t.answer(s, "POST", "/api/upload")}, status=200)
    with t.connect() as s:
        s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Transfer-Encoding": "chunked"}))
        for at in range(0, len(body), 777):
            piece = body[at:at + 777]
            s.sendall(b"%x\r\n%s\r\n" % (len(piece), piece))
        s.sendall(b"0\r\n\r\n")
        t.add("an upload without a length", t.answer(s, "POST", "/api/upload"), status=200)


def go_on(t, s):
    """20 more requests on this connection. None: each was truly answered, or the connection was closed."""
    for i in range(20):
        a, b = "%s/more%d" % (M, i), "%s/more%d-2" % (M, i)
        for f in a, b:
            with contextlib.suppress(FileNotFoundError):
                os.remove(f)
        with open(a, "w") as f:
            f.write("x")
        route, method, body = (("delete?path=" + a, "DELETE", None), ("roots", "GET", None), ("copy", "POST", json.dumps({"src": a, "dst": b}).encode()),
                               ("list?path=" + M, "GET", None))[i % 4]
        try:
            s.sendall(t.head("/api/" + route, method, JSON if body else {}, None if body is None else len(body)) + (body or b""))
        except OSError:
            return None
        got = t.answer(s, method, "/api/" + route)
        if got["status"] == "connection closed":
            return None
        said = got.get("body")
        done = got["status"] == 200 and (not os.path.exists(a) if i % 4 == 0 else os.path.exists(b) if i % 4 == 2 else said and said != "[]" and not str(said).startswith("bad JSON"))
        if not done:
            return "%d. request after it, %s: %s %r, but not done" % (i + 1, route.partition("?")[0], got["status"], said)
    return None


def sizes(*n):
    return [("%d bytes" % x, noise(x, x)) for x in n]


def refused():
    """(name, head, body) of requests that are refused, or whose body nobody needs."""
    def up(where, data, how="file"):
        return ("/api/upload?path=" + where, "POST"), *form((how, "f", data))[::-1]
    for n, data in sizes(10, 5000, 10000, 50000, 200000, 900000):
        yield "upload to a wrong place, " + n, *up("/etc", data)
    for n, data in sizes(1200000, 3000000):
        yield "upload too big, " + n, *up(M, data)
    for n, data in sizes(5000, 200000):
        body, headers = form(("file", "f", data))
        yield "upload without a boundary, " + n, ("/api/upload?path=" + M, "POST"), {"Content-Type": "multipart/form-data"}, body
        yield "upload without its end, " + n, ("/api/upload?path=" + M, "POST"), headers, body[:-20]
        for route, method in ("list?path=" + M, "GET"), ("list?path=/etc", "GET"), ("delete?path=/etc/x", "DELETE"), ("unmount?path=/etc", "POST"), ("download?path=/etc/passwd", "GET"), ("display/screenshot", "POST"):
            yield "%s %s with a body, %s" % (method, route, n), ("/api/" + route, method), {}, data
        for route in "copy", "rename", "input/usbhid":
            yield "%s: no JSON, %s" % (route, n), ("/api/" + route, "POST"), JSON, data
    for route in "copy", "rename", "input/usbhid":
        yield "%s: wrong JSON" % route, ("/api/" + route, "POST"), JSON, b'{"src": 5, "old": 5, "enabled": 5}'
        yield "%s: text behind the JSON" % route, ("/api/" + route, "POST"), JSON, b'{"src": "/etc/a", "dst": "/etc/b", "old": "/etc/a", "new": "/etc/b", "enabled": 5}' + b" " * 5000


def one_refused(t, name, what, headers, body, cut, wait, chunked):
    """One connection: the request, its last bytes after a pause, then 20 more. What is wrong, or None."""
    with t.connect(10) as s:
        head = t.head(*what, {**headers, **({"Transfer-Encoding": "chunked"} if chunked else {})}, None if chunked else len(body))
        if chunked:
            body = b"%x\r\n%s\r\n0\r\n\r\n" % (len(body), body)
        with contextlib.suppress(OSError):
            s.sendall(head + body[:-cut])
            time.sleep(wait)
            s.sendall(body[-cut:])
        first = t.answer(s, what[1], what[0])
        bad = None if first["status"] == "connection closed" else go_on(t, s)
        return first["status"], bad


@case("web", "after a refused request the connection is good, or closed")
def _(t):
    """A client connection that still answers must still act: 200 for a delete that nobody did is the worst fault."""
    import concurrent.futures
    modprobe(t)
    t.config["settings"]["max_upload_size_mb"] = 1
    for read_only in False, True:
        t.config["settings"]["read_only"] = read_only
        t.start()
        for name, what, headers, body in refused():
            if read_only and not name.startswith(("upload to", "upload too")):
                continue
            seen, faults = set(), []
            for n in range(6):  # n odd: the last bytes come later
                status, bad = one_refused(t, name, what, headers, body, min(97, len(body) - 1), 0.04 * (n % 2), n > 3)
                if read_only and bad and ("delete" in bad or "copy" in bad) and ": 403 " in bad:
                    bad = None
                seen.add(status)
                faults += [bad] if bad else []
            name += " (read-only)" if read_only else ""
            t.must(name + ": then each request is done, or the connection is closed", not faults, "%d of 6, first: %s" % (len(faults), faults[:1]))
            t.must(name + ": a real answer", all(x == "connection closed" or isinstance(x, int) and x not in (502, 504) for x in seen), str(seen))
            t.steps.append({"step": name, "status": sorted(x for x in seen if isinstance(x, int))})
    for path in glob.glob(M + "/more*"):
        os.remove(path)
    t.calm()
    t.changed()


@case("web", "200 requests at the same time")
def _(t):
    import concurrent.futures
    for i in range(20):
        t.write("%s/%d.wav" % (M, i), noise(5000 + i, i))
    paths = ["/api/roots", "/api/list"] + ["/api/download?path=%s/%d.wav" % (M, i) for i in range(18)]
    t.start()
    with concurrent.futures.ThreadPoolExecutor(50) as pool:
        got = list(pool.map(lambda i: (paths[i % 20], t.ask(paths[i % 20])), range(200)))
    for p in paths:
        same = {json.dumps(r, sort_keys=True) for path, r in got if path == p}
        t.add("10 times " + p, {"answers": sorted(same)})
        t.expect(len(same) == 1, "answers differ")


# All others of Push Manager. They stay in Go: a request must not end in the wrong place
OTHERS = """/ /app.css /app.js /none /api/assets/ /api/assets/a.png /api/assets/../a.png /api/hacks/installed /api/ui/tabs /api/surface /api/surface/session
/api/surface/status /api/surface/input /api/surface/leave /api/surface/open /api/surface/star /api/vst3 /api/safestart /api/safestart/prepare /api/safestart/on
/api/display/status /api/display/mode /api/display/image /api/display/direct /api/display/frame /api/midi/events /api/midi/stream /api/midi/filter
/api/midi/filter/status /api/midi/ports /api/midi/subscribe /api/midi/chords /api/midi/led /api/midi/led/states /api/midi/led/config /api/midi/forward
/api/midi/palette /api/midi/mapping /api/midi/mapping/config /api/presets /api/presets/refresh /api/presets/facets /api/presets/meta /api/live/load
/api/live/plugins /api/pluginracks /api/pluginracks/rebuild /api/plugins /api/plugins/install /api/plugins/add /api/plugins/cancel /api/plugins/remove
/api/plugins/pack/remove /api/plugins/restart /api/live/plugin-tree /api/live/plugin-folders /api/live/plugin-folders/add /api/live/plugin-folders/remove
/api/live/tempo /api/live/scale /api/live/listen /api/live/script /api/live/script/remove-old /api/live/playing /api/live/play /api/live/stop
/api/update/status /api/update/check /api/update/apply /api/update/ack /api/update/dismiss /api/update/settings""".split()


@case("web", "all other routes: status and kind of the answer")
def _(t):
    t.start()
    for path in OTHERS:
        with t.connect(8) as s:  # not the body: a stream has no end
            s.sendall(t.head(path, headers={"Connection": "close"}))
            s.settimeout(8)
            first = b""
            with contextlib.suppress(OSError):
                while b"\r\n\r\n" not in first:
                    piece = s.recv(4096)
                    if not piece:
                        break
                    first += piece
        lines = first.partition(b"\r\n\r\n")[0].decode("latin-1").split("\r\n")
        t.steps.append({"step": "GET " + path, "status": lines[0], "headers": sorted(x for x in lines[1:] if not re.match("(?i)date|content-length|transfer-encoding|connection", x))})


# --- read ---

@case("read", "roots: drives, a swap folder, a folder without a mount")
def _(t):
    t.do("/api/roots", status=200)
    t.drive("STICK")
    t.drive("My drive ä")
    t.drive("swap1-nvme0n1p2")
    t.folder(MEDIA + "/pulled out")
    t.write(MEDIA + "/file", "x")
    t.link(MEDIA + "/link", "STICK")
    t.do("/api/roots", status=200, says="STICK", lacks=["swap1", "pulled out"])
    t.do("/api/roots?advanced=1", says="read-only")
    listed(t, MEDIA, status=200)
    listed(t, MEDIA, "&advanced=1")
    listed(t, MEDIA + "/swap1-nvme0n1p2")
    listed(t, MEDIA + "/link")


@case("read", "roots: other roots in hack.json")
def _(t):
    t.folder("/data/else")
    t.write("/data/file", "x")
    for roots in ["/data/none", "/data/else/", "/data/file", M], [MEDIA], [], ["/data"], ["/"], None, [M + "/../else", MEDIA + "/"]:
        t.config["allowed_roots"] = roots
        t.start()
        for path in "/api/roots", "/api/list", "/api/list?path=" + M, "/api/list?path=/data/else", "/api/status", "/api/stats":
            got = t.ask(path)
            if roots == ["/"] and path == "/api/list":  # folders of the container: sizes and times are chance
                got["body"] = [(e["name"], e["path"], e["is_dir"]) for e in got["body"]]
            t.add("%s: %s" % (roots, path), got)


@case("read", "list: hidden files, advanced, all kinds of entries")
def _(t):
    t.write(M + "/.hidden", "h")
    t.write(M + "/.dir/x", "h")
    t.write(M + "/Zebra.WAV", "z")
    t.write(M + "/apple.Tar.GZ", "a")
    t.write(M + "/no ending", "")
    t.write(M + "/dot.", "")
    t.write(M + "/swapfile", "")
    t.write(M + "/zdir/x", "")
    t.folder(M + "/Adir.wav")
    os.mkfifo(M + "/pipe")
    os.mknod(M + "/device", 0o600 | stat.S_IFCHR, os.makedev(1, 3))
    with socket.socket(socket.AF_UNIX) as s:
        s.bind(M + "/socket")
    for p in "/pipe", "/device", "/socket", "/zdir", "/Adir.wav", "/.dir":
        t.finish(M + p, 0o755)
    t.write("/data/else/a", "a")
    for hidden in False, True:
        t.config["settings"]["show_hidden_files"] = hidden
        t.start()
        listed(t, M, status=200)
        listed(t, M, "&advanced=1", says=".hidden")
    listed(t, "/data/else", status=500, says="path not allowed")
    listed(t, "/data/else", "&advanced=1", status=200)
    listed(t, "/data", "&advanced=1", status=200)
    for p in "/etc", "/", "/data/../etc", "/data/../data/else", "/database":
        listed(t, p, "&advanced=1")
    for p in M + "/", M + "//zdir/.", M + "/zdir/..", M + "/none", M + "/no ending", M + "/no ending/x", M + "/pipe", MEDIA + "/none":
        listed(t, p)


NAMES = [b"with space", b"a+b", b"100%", b"%41", b'say "hi"', b"it's", b"line\nbreak", b"tab\there", b"back\\slash", b"\xc3\xa4\xc3\xb6\xc3\xbc.wav", b"a\xcc\x88.wav",
         b"no-utf8-\xff\xfe.wav", b"\xe4.wav", b"\xf0\x9f\x8e\xb9.mid", b"<b>&amp;", b"a;b", b"a#b?c=d&e", b"...", b"..x", b"-rf", b"*", b"$(id)", b"\x7f\x01",
         b"n" * 251 + b".wav", b"UPPER.WAV", b"\xc4\xb0stanbul", b"\xe2\x84\xaa.wav", b"\xe2\x80\xa8"]


@case("read", "names that are hard: list and download")
def _(t):
    for n in NAMES:
        t.write(M.encode() + b"/" + n, b"I am " + n)
        t.write(M.encode() + b"/dirs/" + n + b"/x", b"in " + n)
    listed(t, M, status=200)
    listed(t, M, "&advanced=1")
    listed(t, M + "/dirs")
    for n in NAMES:
        download(t, M.encode() + b"/" + n)
        listed(t, M.encode() + b"/dirs/" + n)
        download(t, M.encode() + b"/dirs/" + n)
    download(t, M + "/dirs", status=200)


@case("read", "list: 10,000 entries, and small and capital letters")
def _(t):
    for i in range(10000):
        with open("%s/%05d.wav" % (M, i * 7919 % 10000), "wb"):
            pass
    os.makedirs(M + "/z")
    for n in "b", "A", "a1", "Ä", "ä1", "_", "B1", "Z", "[":
        t.write(M + "/z/" + n)
        t.folder(M + "/z/dir " + n)
    t.start()
    r = t.ask("/api/list?path=" + M, raw=True)
    got = json.loads(r[2])
    t.expect(len(got) == 10001, "%d entries" % len(got))
    t.add("10,000 entries", {"status": r[0], "body": [e["name"] for e in got] == ["z"] + ["%05d.wav" % i for i in range(10000)]}, body=True)
    listed(t, M + "/z", status=200)


@case("read", "download: whole, ranges, conditions")
def _(t):
    f = M + "/a.wav"
    t.write(f, noise(100000))
    t.write(M + "/empty.wav")
    t.write(M + "/no ending", "just text\n")
    t.write(M + "/page.html", "<html>x")
    t.write(M + "/index.html", "<html>index")
    t.write(M + "/f/index.html", "<html>index")
    for n in "a.wav", "empty.wav", "no ending", "page.html", "index.html", "f/index.html":
        download(t, M + "/" + n)
        t.do("/api/download?path=" + q(M + "/" + n), "HEAD")
    for r in ("0-0", "0-99", "99999-", "-100", "-200000", "100000-", "50-10", "0-9,20-29", "0-9,5-14", "0-0,-1", "0-99999", "0-200000", "a-b", "", "0-9,200000-", "5-,0-3", "0-,0-,0-"):
        # many: the boundary is chance, so the parts are compared
        many = t.ask("/api/download?path=" + f, headers={"Range": "bytes=" + r}, raw=True)
        kind = many[1].get("Content-Type", "")
        if kind.startswith("multipart/byteranges; boundary="):
            t.add("Range " + r, {"status": many[0], "body": many[2].replace(kind.partition("=")[2].encode(), b"BOUNDARY").decode("latin-1")[:3000], "sum": zlib.crc32(many[2].replace(kind.partition("=")[2].encode(), b"BOUNDARY"))})
        else:
            download(t, f, headers={"Range": "bytes=" + r})
    download(t, f, headers={"Range": "lines=1-2"})
    download(t, M + "/empty.wav", headers={"Range": "bytes=0-9"})
    then, before = "Sun, 15 Jun 2025 15:06:40 GMT", "Sun, 15 Jun 2025 15:06:39 GMT"
    for h in ({"If-Modified-Since": then}, {"If-Modified-Since": before}, {"If-Modified-Since": "nonsense"}, {"If-Unmodified-Since": before}, {"If-Unmodified-Since": then},
              {"Range": "bytes=0-9", "If-Range": then}, {"Range": "bytes=0-9", "If-Range": before}, {"If-None-Match": "*"}, {"If-Match": '"x"'}):
        download(t, f, headers=h)
    t.expect(any(s.get("status") == 304 for s in t.steps) and any(s.get("status") == 206 for s in t.steps), "no 304 or no 206")


@case("read", "download: what is not there, not allowed, or no file")
def _(t):
    t.write("/data/else/a", "a")
    t.write("/data/else/f/b", "b")
    t.write(M + "/a", "a")
    t.write(M + "/closed", "closed", 0o000)
    for p in M + "/none", "/data/else/a", "/etc/passwd", M + "/a/b", M + "/a/", M + "/closed":
        download(t, p)
    for p in "/data/else/a", "/data/else/f", "/data/else/none", "/data", "/etc/passwd", M + "/a", M, "/data/../etc/passwd":
        download(t, p, "&advanced=1")
    with socket.socket(socket.AF_UNIX) as s:
        s.bind(M + "/socket")
    download(t, M + "/socket")


@case("read", "download of a pipe and of a device")
def _(t):
    os.mkfifo(M + "/pipe")
    os.mknod(M + "/null", 0o666 | stat.S_IFCHR, os.makedev(1, 3))
    os.mknod(M + "/zero", 0o666 | stat.S_IFCHR, os.makedev(1, 5))
    t.start()
    for n in "pipe", "null", "zero":
        t.add("download " + n, t.ask("/api/download?path=%s/%s" % (M, n), limit=3))
    listed(t, M, status=200)
    with contextlib.suppress(OSError):  # let go of a program that waits
        os.close(os.open(M + "/pipe", os.O_WRONLY | os.O_NONBLOCK))


@case("read", "download of 3 GB, and a client that goes away")
def _(t):
    f = M + "/big.wav"
    with open(f, "wb") as out:
        for at in 0, 2**31 - 5, 3 * 2**30 - 10:
            out.seek(at)
            out.write(b"0123456789")
    t.finish(f)
    t.start()
    for r in "bytes=%d-%d" % (2**31 - 10, 2**31 + 10), "bytes=-20", "bytes=3221225472-":
        download(t, f, headers={"Range": r})
    with t.connect(60) as s:
        s.sendall(t.head("/api/download?path=" + f, headers={"Connection": "close"}))
        head = b""
        while b"\r\n\r\n" not in head:
            head += s.recv(1)
        size, wrong, zero, view = 0, [], bytes(1 << 20), memoryview(bytearray(1 << 20))
        while True:
            n = s.recv_into(view)
            if not n:
                break
            want = zero[:n]
            for at in 0, 2**31 - 5, 3 * 2**30 - 10:
                if at < size + n and at + 10 > size:
                    piece = bytearray(want)
                    for i in range(10):
                        if 0 <= at + i - size < n:
                            piece[at + i - size] = 48 + i
                    want = bytes(piece)
            if view[:n] != want:
                wrong.append(size)
            size += n
    lines = head.partition(b"\r\n\r\n")[0].decode().split("\r\n")
    t.add("3 GB whole", {"head": [lines[0], *sorted(x for x in lines[1:] if not re.match("(?i)date|connection", x))], "size": size, "wrong from": wrong[:3]}, size=3 * 2**30)
    t.expect(not wrong, "another content came")
    for n in range(5):
        with t.connect() as s:
            s.sendall(t.head("/api/download?path=" + f))
            s.recv(100000)
        t.add("client %d leaves" % n, {})
    download(t, f, headers={"Range": "bytes=0-9"}, status=206)


@case("read", "ZIP: nested, empty, many and large files")
def _(t):
    for i in range(12):
        t.write("%s/set/Samples/%s/%d.wav" % (M, "abc"[i % 3], i), noise(i * 40000, i))
    t.write(M + "/set/.hidden", "h")
    t.write(M + "/set/empty.wav")
    t.folder(M + "/set/empty folder/more")
    t.folder(M + "/nothing/at/all")
    t.write(M + "/zeros/z", bytes(40 << 20))
    t.write(M + "/one/noise", noise(30 << 20))
    for i in range(3000):
        t.write("%s/many/%d/%d" % (M, i % 50, i), "%d" % i)
    stick = t.drive("STICK")
    t.write(stick + "/on it", "x")
    for p in M + "/set", M + "/set/", M + "/nothing", M + "/zeros", M + "/one", M + "/many", stick, MEDIA:
        download(t, p, status=200)
    t.do("/api/download?path=%s/set" % M, "HEAD")
    download(t, M + "/set", headers={"Range": "bytes=0-9"})
    r = t.ask("/api/download?path=%s/set" % M, raw=True)
    open("/tmp/a.zip", "wb").write(r[2] or b"")
    t.expect(subprocess.run(["unzip", "-tqq", "/tmp/a.zip"], capture_output=True).returncode == 0, "unzip does not like it")
    os.remove("/tmp/a.zip")
    for n in range(3):
        with t.connect() as s:
            s.sendall(t.head("/api/download?path=%s/one" % M))
            s.recv(100000)
        t.add("client %d leaves" % n, {})


@case("read", "ZIP: links, a pipe, and other errors in the middle")
def _(t):
    def folder(name):
        for n in "a", "z":
            t.write("%s/%s/%s" % (M, name, n), n * 5000)
    t.write(M + "/file", "a file\n")
    for name, to in (("link to a file", "../file"), ("link to a folder", "../file folder"), ("broken link", "none"), ("link to itself", "m")):
        folder(name)
        t.write(M + "/file folder/x", "x")
        t.link("%s/%s/m" % (M, name), to)
        t.do("/api/download?path=" + q(M + "/" + name))
    folder("pipe")
    os.mkfifo(M + "/pipe/m")
    t.add("ZIP with a pipe", t.ask("/api/download?path=%s/pipe" % M, limit=3))
    with contextlib.suppress(OSError):
        os.close(os.open(M + "/pipe/m", os.O_WRONLY | os.O_NONBLOCK))


@case("read", "ZIP and download: a file changes while it is read")
def _(t):
    """F3: a ZIP that is not whole must not look whole. The first file fills all buffers, so the program waits for us in the middle of it."""
    def slow(name, path, change, whole):
        with t.connect(30) as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 300000)
            s.sendall(t.head("/api/download?path=" + q(path), headers={"Connection": "close"}))
            time.sleep(0.5)
            change()
            r = t.answer(s, "GET", "/api/download", raw=True)
        if r == "no answer":
            what, good = r, False
        elif r[2] is None:
            what, good = "breaks off", True
        else:
            good = whole(r[2])
            what = "whole" if good else "LOOKS GOOD, but is not"
        t.must(name + ": whole, or it breaks off", good, what, part="download")
        t.add(name, {"status": r[0] if r != "no answer" else r, "whole, or it breaks off": "yes" if good else "no"})
    big, last = noise(60 << 20), "z" * 5000

    def folder():
        subprocess.run(["rm", "-rf", M + "/f"], check=True)
        t.write(M + "/f/a", big)
        t.write(M + "/f/m/x", "x" * 5000)
        t.write(M + "/f/z", last)

    def whole(data):
        import io
        import zipfile
        try:
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                return z.read("a") == big and z.read("m/x") == b"x" * 5000 and z.read("z") == last.encode()
        except (KeyError, OSError, zipfile.BadZipFile, zlib.error):
            return False

    def to_folder():
        os.remove(M + "/f/z")
        os.mkdir(M + "/f/z")
    for name, change in (("a later file is gone", lambda: os.remove(M + "/f/z")), ("a later folder is gone", lambda: subprocess.run(["rm", "-r", M + "/f/m"], check=True)),
                         ("a later file is a folder now", to_folder), ("the file that is read gets short", lambda: os.truncate(M + "/f/a", 50 << 20)), ("nothing changes", lambda: None)):
        folder()
        t.changed()
        slow("ZIP: " + name, M + "/f", change, whole)
    folder()
    slow("download: the file gets short", M + "/f/a", lambda: os.truncate(M + "/f/a", 50 << 20), lambda data: data == big)


@case("read", "ZIP: made by which system")
def _(t):
    """F29. The other cases compare only names and contents."""
    import io
    import zipfile
    for f in "f/a", "f/ä/日本", "f/empty":
        t.write(M + "/" + f, "" if f == "f/empty" else "sound" * 100)
    r = t.ask("/api/download?path=" + M + "/f", raw=True)
    with zipfile.ZipFile(io.BytesIO(r[2])) as z:
        all = z.infolist()
    t.expect(len(all) >= 3, "not all files")
    for what, get in (("system (0 DOS, 3 Unix)", lambda i: i.create_system), ("mode", lambda i: oct(i.external_attr >> 16)), ("names are UTF-8", lambda i: bool(i.flag_bits & 0x800) or i.filename.isascii())):
        t.add("ZIP: " + what, {"is": sorted({str(get(i)) for i in all})})


# --- write ---

@case("write", "copy: the file gets shorter meanwhile")
def _(t):
    """F28. Not by luck: cut while less than half of it is there. If the copy was faster all the same, it is made
    again. How much is there, the disk says: Go writes beside the target, Rust in a work folder."""
    import concurrent.futures
    big, short, from_, d = noise(150 << 20), 1 << 20, M + "/a", "/to"
    for what, disk in ("on one disk", M), ("to another disk", t.drive("STICK", "400m")):
        def used():
            s = os.statvfs(disk)
            return (s.f_blocks - s.f_bfree) * s.f_frsize
        t.folder(disk + d)
        t.write(from_, big)
        copy(t, from_, disk + d + "/b", status=200)  # it is the cut that is refused, not the file
        for _ in range(50):
            subprocess.run(["rm", "-f", disk + d + "/b"], check=True)
            t.write(from_, big)
            before, cut = used(), False
            with concurrent.futures.ThreadPoolExecutor(1) as pool:
                job = pool.submit(t.ask, "/api/copy", "POST", {"src": from_, "dst": disk + d + "/b"}, JSON)
                while not job.done():
                    there = used() - before
                    if there > 2 << 20:
                        cut = there < len(big) / 2 and not job.done()
                        os.truncate(from_, short)
                        break
            r = job.result()
            whole = r["status"] == 200 and os.path.getsize(disk + d + "/b") == len(big)
            if not whole:  # refused, or short
                break
        # Else the case tests nothing: OLD cannot be used, NEW fails
        t.expect(cut and not whole, "%s: no copy was cut while it ran, the last one says %s" % (what, r))
        with contextlib.suppress(FileNotFoundError):
            if short <= os.path.getsize(disk + d + "/b") < len(big):
                os.truncate(disk + d + "/b", short)  # Go's short copy: how long it is, is chance
        t.add("copy %s: the file gets shorter" % what, r)
        subprocess.run(["rm", "-rf", from_, disk + d], check=True)
        t.changed()


@case("write", "upload: none, one, many files")
def _(t):
    upload(t, M, status=200)
    upload(t, M, ("file", "a.wav", noise(100000)), status=200, says="a.wav")
    upload(t, M, ("file", "empty.wav", ""), status=200)
    upload(t, M, *(("file", "%d.wav" % i, "file %d" % i) for i in range(12)), status=200)
    upload(t, M, ("file", "same.wav", "one"), ("file", "same.wav", "two"))
    upload(t, M, ("other", "other.wav", "another field"))
    upload(t, M, ("path", "/data"), ("file", "b.wav", "a field with the name path"))
    upload(t, M, ("file", "text without a name"))
    upload(t, M, ("relativePath", "x/y.wav"))
    body = noise(3000000)
    upload(t, M, ("file", "3 MB", body), status=200)
    r = t.ask("/api/download?path=" + q(M + "/3 MB"), raw=True)
    t.expect(r[2] == body, "another content came back")


@case("write", "upload: names")
def _(t):
    for n in ["a b.wav", "ä.wav", "%41.wav", "it's", "..", ".", "/", "", "../up.wav", "/etc/x.wav", "a/b/c.wav", "C:\\sounds\\x.wav", "..x", ".hidden", "x.tmp", "tab\there", "a;b", 'quote\\"d', "n" * 255, "n" * 256,
              "end/", "x/..", b"\xff\xfe.wav", b"zero\x00byte"]:
        upload(t, M, ("file", n, "I am here"))
    body, headers = form(("file", "NAME", "star"))
    t.do("/api/upload?path=" + M, "POST", body.replace(b'filename="NAME"', b"filename*=UTF-8''st%C3%A4r.wav"), headers, name="filename*")
    t.do("/api/upload?path=" + M, "POST", body.replace(b'"NAME"', b"plain.wav"), headers, name="filename without quotes")


@case("write", "upload: relativePath")
def _(t):
    file = "file", "f.wav", "sound"
    for rel in "Set/Samples/a.wav", "b.wav", "", ".", "..", "../x.wav", "a/../../x.wav", "a/../c.wav", "/etc/x.wav", "/", "Set/", "Set//d//e.wav", "..x/f.wav", "ä/ö.wav", "Set\\g.wav", "b.wav/h.wav", "n" * 256 + "/i.wav", "./j.wav":
        upload(t, M, file, ("relativePath", rel))
    upload(t, M, ("relativePath", "Before/a.wav"), file, status=200)
    upload(t, M, file, ("file", "g.wav", "second"), ("relativePath", "Two/a.wav"))
    upload(t, M, file, ("relativePath", "First/a.wav"), ("relativePath", "Second/a.wav"))
    upload(t, M, file, ("RelativePath", "Capital/a.wav"))


@case("write", "upload: places")
def _(t):
    stick = t.drive("STICK")
    t.folder(MEDIA + "/pulled out")
    t.write(M + "/file", "x")
    t.write("/data/else/x", "x")
    file = "file", "f.wav", "sound"
    for p in M + "/new/folders", M + "/file", M + "/file/x", stick, stick + "/new", MEDIA + "/pulled out", MEDIA + "/none", MEDIA, "/data/else", "/data", "/etc", M + "/../else", M + "/", "":
        upload(t, p, file)
    body, headers = form(file)
    t.do("/api/upload?path=/data/else&advanced=1", "POST", body, headers, name="advanced=1 is not for writing")
    t.expect(not os.path.exists("/data/else/f.wav"), "writes with advanced")


@case("write", "straight into /run/media")
def _(t):
    """No drive, so it would lie in memory."""
    stick = t.drive("STICK")
    t.write(M + "/a", "a")
    t.write(M + "/f/b", "b")
    upload(t, MEDIA, ("file", "x", "sound"), ("relativePath", "STICK/x"))
    upload(t, MEDIA, ("file", "x", "sound"), ("relativePath", "new/x"))
    upload(t, MEDIA + "/", ("file", "x", "sound"))
    copy(t, M + "/a", MEDIA + "/a")
    copy(t, M + "/f", MEDIA + "/f")
    upload(t, stick, ("file", "y", "sound"), status=200)
    copy(t, M + "/f", stick + "/f", status=200)


@case("write", "upload: owner and mode of new files and folders")
def _(t):
    t.folder(M + "/root's", 0o700, (0, 0))
    t.folder(M + "/other", 0o2775, (1234, 5678))
    file = "file", "f.wav", "sound"
    for d in M, M + "/root's", M + "/other":
        upload(t, d, file, status=200)
        upload(t, d, file, ("relativePath", "a/b/f.wav"), status=200)
        upload(t, d + "/c/d", file, status=200)
    copy(t, M + "/f.wav", M + "/other/copy", status=200)
    copy(t, M + "/f.wav", M + "/other/x/y/copy", status=200)
    copy(t, M + "/a", M + "/other/folder", status=200)


@case("write", "upload: a file that is there is replaced")
def _(t):
    file = "file", "a", "new"
    t.write(M + "/a", "old", 0o600, (0, 0))
    upload(t, M, file, status=200)
    t.write(M + "/b", "old, two names")
    os.link(M + "/b", M + "/b2")
    upload(t, M, ("file", "b", "new"), status=200)
    t.folder(M + "/dir/a")
    t.write(M + "/dir/a/x", "x")
    upload(t, M + "/dir", file)
    t.folder(M + "/dir2/a")
    upload(t, M + "/dir2", file)
    t.write(M + "/c", "old")
    t.write(M + "/c.tmp", "a file of the user")
    upload(t, M, ("file", "c", "new"), status=200)
    os.mkfifo(M + "/p")
    upload(t, M, ("file", "p", "new"))
    with open(M + "/a", "rb") as f:  # Live plays it
        upload(t, M, ("file", "a", "newer"))
        t.expect(f.read() == b"new", "changed under a reader")


@case("write", "upload: the limit")
def _(t):
    t.config["settings"]["max_upload_size_mb"] = 1
    t.write(M + "/there", "old")
    empty = len(form(("file", "there", ""))[0])
    for more in 0, 1, -1, 5000:
        upload(t, M, ("file", "there", noise((1 << 20) - empty + more)), name="limit and %d bytes" % more, **({"status": 200} if more <= 0 else {}))
    body, headers = form(("file", "big", noise(3 << 20)))
    with t.connect() as s:  # only half of what it says
        s.sendall(t.head("/api/upload?path=" + M, "POST", headers, len(body)) + body[:(1 << 20) + 5000])
        t.add("more than the limit is promised", t.answer(s, "POST", "/api/upload"))
    with t.connect() as s:
        s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Transfer-Encoding": "chunked"}))
        with contextlib.suppress(OSError):
            for at in range(0, (1 << 20) + 70000, 65536):
                s.sendall(b"10000\r\n" + body[at:at + 65536] + b"\r\n")
        t.add("too big, without a length", t.answer(s, "POST", "/api/upload"))
    for mb in 0, -1:
        t.config["settings"]["max_upload_size_mb"] = mb
        t.start()
        upload(t, M, ("file", "limit %d" % mb, "x"))


@case("write", "upload: the client leaves")
def _(t):
    t.write(M + "/f.wav", "old")
    body, headers = form(("file", "g.wav", noise(50000, 2)), ("file", "f.wav", noise(8 << 20)), ("relativePath", "New/f.wav"))
    t.start()
    for how in 0, 0.5, 0.99:
        before = t.handled("upload")
        with t.connect() as s:
            s.sendall(t.head("/api/upload?path=" + M, "POST", headers, len(body)) + body[:int(len(body) * how)])
            time.sleep(0.1)
        until(lambda: t.handled("upload") > before, name="for the end of the upload")
        t.add("leaves at %d %%" % (how * 100), {})
        t.expect(open(M + "/f.wav").read() == "old", "half an upload was placed")
    upload(t, M, ("file", "f.wav", "new"), status=200)


@case("write", "upload: 80 MB, where it lies half way")
def _(t):
    body, headers = form(("file", "f.wav", noise(1 << 20) * 80))
    with t.connect(60) as s:
        s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Connection": "close"}, len(body)) + body[:len(body) // 2])
        time.sleep(1)
        t.steps.append({"step": "half way", "something lies in /tmp": bool(os.listdir("/tmp")), "seen in the folder": sorted(n for n in os.listdir(M) if not n.startswith("."))})
        s.sendall(body[len(body) // 2:])
        t.add("the rest", t.answer(s, "POST", "/api/upload"), status=200)


@case("write", "upload: bad forms")
def _(t):
    body, headers = form(("file", "f.wav", "sound"))
    url = "/api/upload?path=" + M
    t.do(url, "POST", b"", name="no body")
    t.do(url, "POST", body, name="no Content-Type")
    t.do(url, "POST", body, {"Content-Type": "multipart/form-data"}, name="no boundary")
    t.do(url, "POST", body, {"Content-Type": "multipart/form-data; boundary=else"}, name="another boundary")
    t.do(url, "POST", b"a=b", {"Content-Type": "application/x-www-form-urlencoded"}, name="a plain form")
    t.do(url, "POST", body[:-6], headers, name="no end")
    t.do(url, "POST", body[:60], headers, name="cut in the head of a part")
    t.do(url, "POST", b"before\r\n" + body + b"after", headers, name="text around it")
    t.do(url, "POST", body.replace(b"\r\n", b"\n"), headers, name="only line feeds")
    t.do(url, "POST", body.replace(b"form-data; ", b"form-data; x=1; "), headers, name="a value more")


@case("write", "slow clients: a steady one for 40 s, silent ones")
def _(t):
    """Limits: 30 s for the head, 60 s without a byte, none for the whole. Go before its repair: 30 s for all."""
    t.start()

    def slow():
        body, headers = form(("file", "slow.wav", noise(4000)))
        with t.connect(100) as s:
            s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Connection": "close"}, len(body)))
            with contextlib.suppress(OSError):
                for i in range(20):
                    s.sendall(body[i * len(body) // 20:(i + 1) * len(body) // 20])
                    time.sleep(2)
            return t.answer(s, "POST", "/api/upload")

    def silent():
        body, headers = form(("file", "silent.wav", noise(4000)))
        with t.connect(80) as s:
            s.sendall(t.head("/api/upload?path=" + M, "POST", {**headers, "Connection": "close"}, len(body)) + body[:2000])
            begin = time.time()
            r = t.answer(s, "POST", "/api/upload")
            took = time.time() - begin
            return dict(r, after="under 25 s" if took < 25 else "25 to 45 s" if took < 45 else "45 to 75 s" if took < 75 else "longer")

    def no_head():
        with t.connect(50) as s:
            s.sendall(b"GET /api/roots HTTP/1.1\r\nHost: x\r\n")
            begin = time.time()
            return dict(t.answer(s), after="under 25 s" if time.time() - begin < 25 else "25 to 45 s")

    def stops_and_goes_on():
        body, headers = form(("file", "stops.wav", noise(4000)))
        with t.connect(80) as s:
            s.sendall(t.head("/api/upload?path=" + M, "POST", headers, len(body)) + body[:2000])
            time.sleep(63)
            with contextlib.suppress(OSError):
                s.sendall(body[2000:])
            first = t.answer(s, "POST", "/api/upload")["status"]
            return {"fault": None if first == "connection closed" else go_on(t, s)}
    t.together(("one piece every 2 s", slow), ("silent in the middle of the body", silent), ("silent in the middle of the head", no_head),
               ("63 s silent, then it goes on, and 20 more requests", stops_and_goes_on))
    t.must("after 63 s of silence: each request is done, or the connection is closed", not t.steps[-1]["fault"], str(t.steps[-1]["fault"]))


@case("write", "a slow reader gets the whole file")
def _(t):
    t.write(M + "/a", noise(20 << 20))
    with t.connect(20) as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 300000)  # less than one packet of the loopback: it never ends
        s.sendall(t.head("/api/download?path=%s/a" % M, headers={"Connection": "close"}))
        time.sleep(8)
        t.add("reads after 8 s", t.answer(s, "GET", "/api/download"), status=200)


def tree(t, top):
    t.write(top + "/a.wav", noise(200000))
    t.write(top + "/sub/b.wav", "b", 0o600, (0, 0))
    t.write(top + "/sub/program", "p", 0o4755, (1000, 100))
    t.write(top + "/sub/.hidden", "h", 0o444)
    t.write(top + "/x.tmp", "x")
    t.folder(top + "/empty", 0o700)
    t.folder(top + "/shared", 0o3777)
    t.write(top + "/ä ö/c", "c")


@case("write", "copy: files and folders")
def _(t):
    stick = t.drive("STICK")
    tree(t, M + "/set")
    t.write("/data/else/a", "a")
    for dst in M + "/copy.wav", M + "/new/folder/copy.wav", stick + "/copy.wav":
        copy(t, M + "/set/a.wav", dst, status=200)
    copy(t, M + "/set/sub/program", M + "/program")
    copy(t, M + "/set/sub/b.wav", M + "/b.wav")
    for dst in M + "/set2", M + "/new/set3", stick + "/set":
        copy(t, M + "/set", dst, status=200)
    copy(t, M + "/set/", M + "/set4/")
    copy(t, M + "/set/empty", M + "/empty")
    t.write(M + "/there.wav", "old")
    t.write(M + "/there", "old")
    for src, dst in ((M + "/set/a.wav", M + "/there.wav"), (M + "/set", M + "/there"), (M + "/set/a.wav", M + "/set2"), (M + "/set", M + "/set2"), (M + "/set/a.wav", M + "/set/a.wav"),
                     (M + "/none", M + "/x"), (M + "/set/a.wav", M + "/there/x"), (M + "/set", M + "/there/x"), ("/data/else/a", M + "/x"), (M + "/there", "/data/else/x"),
                     (M + "/set/a.wav", MEDIA + "/none/x"), (M + "/set/a.wav", M), (M + "/there", M + "/" + "n" * 256), ("relative", M + "/x"), (M + "/there", "relative")):
        copy(t, src, dst)
    t.expect(open(M + "/there.wav").read() == "old", "copied over a file")


@case("write", "copy: a folder into itself")
def _(t):
    t.write(M + "/set/a.wav", "a")
    t.write(M + "/set/z.wav", "z")
    copy(t, M + "/set", M + "/set/inside", limit=60)


@case("write", "copy: a folder with links and a pipe")
def _(t):
    t.write(M + "/file", "a file\n")
    for name, to in ("file", "../file"), ("folder", "../f"), ("nowhere", "none"), ("itself", "m"):
        t.write(M + "/f/x", "x")
        for n in "a", "z":
            t.write("%s/%s/%s" % (M, name + "-", n), n)
        t.link("%s/%s-/m" % (M, name), to)
        copy(t, "%s/%s-" % (M, name), "%s/copy of %s" % (M, name))
        copy(t, "%s/%s-/m" % (M, name), "%s/copy of only %s" % (M, name))


@case("write", "rename: files, folders, drives")
def _(t):
    stick = t.drive("STICK")
    t.drive("OTHER")
    t.folder(MEDIA + "/pulled out")
    tree(t, M + "/set")
    t.write(M + "/a", "a")
    t.write(M + "/b", "b")
    t.write(stick + "/s", "s")
    t.write("/data/else/a", "a")
    t.folder(M + "/void")
    for old, new in ((M + "/a", M + "/A"), (M + "/A", M + "/a c"), (M + "/a c", M + "/b"), (M + "/b", M + "/b"), (M + "/set", M + "/set2"), (M + "/set2/", M + "/set/"),
                     (M + "/set", M + "/void"), (M + "/set", M + "/set/inside"), (M + "/b", M + "/set/b"), (M + "/set/b", M + "/no/folder/b"), (M + "/none", M + "/x"),
                     (M + "/set/a.wav", stick + "/a.wav"), (M + "/set", stick + "/set"), (stick + "/s", stick + "/s2"), (stick + "/s2", M + "/s2"),
                     (stick, MEDIA + "/NEW"), (MEDIA + "/pulled out", MEDIA + "/pulled"), (M, M + "/x"), (M, "/data/x"), (MEDIA, M + "/media"), (M + "/b", "/data/else/b"), ("/data/else/a", M + "/else"),
                     (M + "/void", M), (M + "/void", M + "/" + "n" * 256), ("x", M + "/x")):
        rename(t, old, new)
    t.expect(os.path.exists(M + "/set/b"), "nothing was moved")


@case("write", "delete: files, folders, trees")
def _(t):
    t.write("/data/else/a", "a")
    for more in "", "&recursive=true":
        t.write(M + "/a", "a", 0o000)
        t.folder(M + "/void")
        tree(t, M + "/set")
        os.mkfifo(M + "/pipe")
        t.write(M + "/x/y", "y")
        for p in M + "/a", M + "/a", M + "/void", M + "/set/a.wav/x", M + "/set", M + "/pipe", M + "/none/", "/data/else/a", "/data/else", M + "/../else", "/data", "/", M + "/set/..":
            delete(t, p, more)
    t.expect(os.path.exists("/data/else/a") and not os.path.exists(M + "/set"), "too much or too little is gone")


@case("write", "delete: a root")
def _(t):
    t.write(M + "/x", "x")
    for more in "", "&recursive=true":
        for p in M, M + "/", M + "/x/..", MEDIA, MEDIA + "/":
            delete(t, p, more, status=500)
    t.expect(os.path.exists(M + "/x"), "a root was deleted")


for more in "", "&recursive=true":
    @case("write", "delete: a drive%s" % more, more)
    def _(t, more):
        stick = t.drive("STICK")
        t.write(stick + "/a/b", "b")
        t.drive("VOID")
        t.folder(MEDIA + "/pulled out")
        t.write(M + "/set/a", "a")
        t.folder(M + "/set/mnt")
        mount(M + "/set/mnt", "1m", 0o755)
        t.write(M + "/set/mnt/on another disk", "x")
        t.write(MEDIA + "/beside", "x")
        t.link(MEDIA + "/link", stick)
        # The same disk a second time, deep in a folder
        t.write(M + "/real/file", "x")
        t.folder(M + "/twice/deep/again")
        subprocess.run(["mount", "--bind", M + "/real", M + "/twice/deep/again"], check=True)
        for p in stick, MEDIA + "/VOID", MEDIA + "/pulled out", MEDIA + "/link", MEDIA + "/beside", stick + "/a", M + "/set/mnt", M + "/set", M + "/twice/deep/again", M + "/twice":
            delete(t, p, more)


@case("write", "copy and rename: a folder with another disk in it")
def _(t):
    t.write(M + "/set/a", "a")
    t.folder(M + "/set/mnt")
    mount(M + "/set/mnt", "1m", 0o755)
    t.write(M + "/set/mnt/on another disk", "x")
    t.write(MEDIA + "/beside", "x")
    copy(t, M + "/set", M + "/copy")
    rename(t, M + "/set/mnt", M + "/mnt")
    rename(t, M + "/set", M + "/set2")
    rename(t, MEDIA + "/beside", MEDIA + "/beside2")
    delete(t, M + "/set2", "&recursive=true")
    upload(t, M + "/set2/mnt", ("file", "new", "new"))


@case("write", "delete and copy: 3,000 folders")
def _(t):
    for i in range(3000):
        os.makedirs("%s/many/%d/%d" % (M, i % 60, i))
    copy(t, M + "/many", M + "/more", status=200)
    delete(t, M + "/many", status=500, says="not empty")
    delete(t, M + "/many", "&recursive=true", status=200)


@case("write", "folders in folders: 150 and 250 levels")
def _(t):
    for n in 150, 250:
        top = "%s/%d" % (M, n)
        t.write(top + "/f" * n + "/x", "x")
        t.changed()
        copy(t, top, top + " copy")
        t.do("/api/download?path=" + top)
        rename(t, top, top + " new", status=200)
        delete(t, top + " new", "&recursive=true")
        t.expect(n == 250 or not os.path.exists(top + " new"), "150 levels are still there")


@case("write", "advanced=1 gives no right to write")
def _(t):
    file = "/data/else/f/a"
    t.write(file, "a")
    t.write("/data/else/b", "b")
    t.write(M + "/in", "in")
    t.drive("STICK")
    before = t.changed() and {p: v for p, v in t.seen.items() if p.startswith("/data/else")}
    for more in "&advanced=1", "&advanced=1&recursive=true", "&recursive=true&advanced=1", "&advanced=true&recursive=true":
        for p in "/data/else/b", file, "/data/else/f", "/data/else/none", "/data/else":
            delete(t, p, more)
            t.do("/api/delete?" + more[1:] + "&path=" + p, "POST")
    for route, a, b in ("copy", "src", "dst"), ("rename", "old", "new"):
        for x, y in (file, M + "/out"), ("/data/else/f", M + "/out folder"), (M + "/in", "/data/else/in"), (M + "/in", "/data/else/new/in"), ("/data/else/b", "/data/else/c"):
            t.do("/api/%s?advanced=1" % route, "POST", {a: x, b: y})
            t.do("/api/%s" % route, "POST", {a: x, b: y, "advanced": True})
            t.do("/api/%s" % route, "POST", {a: x, b: y, "advanced": 1})
    body, headers = form(("file", "u", "new"))
    more, _ = form(("advanced", "1"), ("file", "u", "new"))
    for path in "/data/else", "/data/else/f", "/data/else/new", "/data":
        t.do("/api/upload?advanced=1&path=" + path, "POST", body, headers)
        t.do("/api/upload?path=" + path, "POST", more, headers, name="upload to %s with a field advanced" % path)
    for path in "/data/else", "/data", M, MEDIA, "/tmp":
        t.do("/api/unmount?advanced=1&path=" + path, "POST")
    t.changed()
    now = {p: v for p, v in t.seen.items() if p.startswith("/data/else")}
    t.must("nothing outside the roots changes", now == before, str(sorted(p for p in {*before, *now} if before.get(p) != now.get(p))[:3]))
    t.expect(os.path.exists(M + "/in"), "the file in the root is gone")


def at_once(t, *requests):
    """All at the same moment: each lacks only its last byte, then these come one right after the other."""
    links = [t.connect() for _ in requests]
    try:
        whole = []
        for s, (path, method, body, headers) in zip(links, requests):
            if isinstance(body, dict):
                body = json.dumps(body).encode()
            text = t.head(path, method, {"Connection": "close", **(headers or {})}, None if body is None else len(body)) + (body or b"")
            s.sendall(text[:-1])
            whole.append(text)
        time.sleep(0.002)
        for s, text in zip(links, whole):
            s.sendall(text[-1:])
        return [t.answer(s, r[1], r[0])["status"] for s, r in zip(links, requests)]
    finally:
        for s in links:
            s.__exit__()


def read(path):
    try:
        with open(path, "rb") as f:
            return f.read()
    except OSError as e:
        return type(e).__name__


@case("write", "two clients, one target")
def _(t):
    """No file is lost, none is mixed, and who is told 200 has it."""
    a, b, there = noise(70000, 1), noise(90000, 2), b"this was there"
    t.start()
    wrong = {}

    def rule(what, good, detail=""):
        wrong.setdefault(what, [])
        if not good:
            wrong[what].append(str(detail))

    def rename_to(src, dst):
        return "/api/rename", "POST", {"old": src, "new": dst}, JSON

    def copy_to(src, dst):
        return "/api/copy", "POST", {"src": src, "dst": dst}, JSON

    def upload_to(folder, name, data, rel=None):
        body, headers = form(("file", name, data), *([("relativePath", rel)] if rel else []))
        return "/api/upload?path=" + folder, "POST", body, headers
    d = M + "/d"
    for n in range(120):
        subprocess.run(["rm", "-rf", d], check=True)
        t.write(d + "/a", a)
        t.write(d + "/b", b)
        for name, one, two in ("rename and rename", rename_to, rename_to), ("copy and copy", copy_to, copy_to), ("copy and rename", copy_to, rename_to):
            for f, data in (d + "/a", a), (d + "/b", b):
                t.write(f, data)
            with contextlib.suppress(FileNotFoundError):
                os.remove(d + "/x")
            got = at_once(t, one(d + "/a", d + "/x"), two(d + "/b", d + "/x"))
            rule(name + ": one has it, the other is refused", sorted(got) in ([200, 409], [200, 500]), got)
            if got.count(200) == 1:
                rule(name + ": the winner's content", read(d + "/x") == (a, b)[got.index(200)], got)
                loser = 1 - got.index(200)
                rule(name + ": the loser's file is still there", read((d + "/a", d + "/b")[loser]) == (a, b)[loser], got)
        t.write(d + "/x", there)
        t.write(d + "/a", a)
        t.write(d + "/b", b)
        got = at_once(t, rename_to(d + "/a", d + "/x"), copy_to(d + "/b", d + "/x"))
        rule("an existing file is never replaced", 200 not in got and [read(d + "/" + x) for x in "xab"] == [there, a, b], got)
        got = at_once(t, upload_to(d, "x", a), upload_to(d, "x", b))
        rule("upload and upload: one of the two, whole", got == [200, 200] and read(d + "/x") in (a, b), got)
        os.remove(d + "/x")
        got = at_once(t, rename_to(d + "/a", d + "/x"), upload_to(d, "x", b))
        rule("rename and upload: nothing lost", got[1] == 200 and read(d + "/x") in (a, b) and (got[0] == 200 or read(d + "/a") == a and read(d + "/x") == b), got)
        got = at_once(t, upload_to(d, "f", a, "new/deep/one"), upload_to(d, "f", b, "new/deep/two"), copy_to(d + "/b", d + "/new/deep/three"), copy_to(d + "/b", d + "/new2/x/four"), copy_to(d + "/b", d + "/new2/x/five"))
        rule("new folders on the way: all are there", got == [200] * 5 and [read(d + p) for p in ("/new/deep/one", "/new/deep/two", "/new/deep/three", "/new2/x/four", "/new2/x/five")] == [a, b, b, b, b], got)
        now = {p: os.stat(d + p) for p in ("/new", "/new/deep", "/new/deep/one", "/new/deep/two", "/new2", "/new2/x", "/new2/x/four", "/new2/x/five") if os.path.exists(d + p)}
        foreign = ["%s %o %d:%d" % (p, x.st_mode & 0o7777, x.st_uid, x.st_gid) for p, x in now.items() if (x.st_uid, x.st_gid, x.st_mode & 0o7777) != (1000, 100, 0o755 if x.st_mode & 0o40000 else 0o644)]
        rule("new folders on the way: owner and mode", not foreign, foreign)
        left = [x for x in os.listdir(d) if x not in ("a", "b", "x", "new", "new2")]
        rule("no temporary file is left", not left, left)
    for what, faults in wrong.items():
        t.must(what, not faults, "%d of %d, first %s" % (len(faults), n + 1, faults[:1]))
    subprocess.run(["rm", "-rf", d], check=True)
    t.calm()
    t.changed()


@case("write", "somebody else makes the target while a copy runs")
def _(t):
    """Live saves a Set under the name that a copy is about to get."""
    import concurrent.futures
    t.write(M + "/big", noise(1 << 20) * 200)
    t.folder(M + "/to")
    t.start()
    ours, wrong = 0, []
    with concurrent.futures.ThreadPoolExecutor(1) as pool:
        for n in range(12):
            job = pool.submit(t.ask, "/api/copy", "POST", {"src": M + "/big", "dst": M + "/to/x"})
            while not job.done() and not os.listdir(M + "/to") and not t.shelf():
                pass
            try:
                with open(M + "/to/x", "x") as f:
                    f.write("the Set")
                ours += 1
                got = job.result()["status"]
                if got == 200 or read(M + "/to/x") != b"the Set":
                    wrong.append(got)
            except FileExistsError:
                job.result()
            subprocess.run(["rm", "-rf", M + "/to/x"], check=True)
    t.expect(ours >= 3, "came in time only %d times" % ours)
    t.must("the new file stays, and the copy is refused", not wrong, "%d of %d: %s" % (len(wrong), ours, wrong[:3]))
    t.calm()
    t.changed()


@case("write", "umask 077")
def _(t):
    t.start(umask=0o077)
    tree(t, M + "/set")
    t.changed()
    upload(t, M, ("file", "f.wav", "sound"), ("relativePath", "a/b/f.wav"), status=200)
    copy(t, M + "/set", M + "/set2", status=200)
    copy(t, M + "/a/b/f.wav", M + "/new/f.wav", status=200)


@case("write", "nothing stays open after many actions")
def _(t):
    modprobe(t)
    hook_files(t)
    t.write(M + "/f/a", noise(3000000))
    t.write(M + "/f/b", "b")
    body, headers = form(("file", "u", noise(200000)))
    t.start()

    def cut(path, method="GET", data=b"", more=None):
        with t.connect() as s:
            s.sendall(t.head(path, method, more, len(data) or None) + data[:len(data) // 2])
            if not data:
                s.recv(1000)

    def round():
        for path in "roots", "list", "stats", "input/usbhid/status", "display/screenshot", "display/mirror", "display/mirror/frame", "download?path=%s/f/a" % M, "download?path=%s/f" % M, "download?path=%s/none" % M, "download?path=/etc/passwd":
            t.ask("/api/" + path, raw=True)
        t.ask("/api/upload?path=" + M, "POST", body, headers)
        t.ask("/api/upload?path=/etc", "POST", body, headers)
        t.ask("/api/copy", "POST", {"src": M + "/f", "dst": M + "/g"})
        t.ask("/api/copy", "POST", {"src": M + "/f", "dst": M + "/g"})
        t.ask("/api/rename", "POST", {"old": M + "/g", "new": M + "/h"})
        t.ask("/api/delete?recursive=true&path=%s/h" % M, "DELETE")
        t.ask("/api/unmount?path=%s/none" % MEDIA, "POST")
        t.ask("/api/input/usbhid", "POST", {"enabled": True})
        cut("/api/download?path=%s/f/a" % M)
        cut("/api/download?path=%s/f" % M)
        cut("/api/upload?path=" + M, "POST", body, headers)
    round()
    t.calm()
    before = descriptors(t.daemon.pid)
    for _ in range(25):
        round()
    t.calm()
    more = {}

    def back():
        now = descriptors(t.daemon.pid)
        more.clear()
        more.update({k: "%d -> %d" % (before.get(k, 0), n) for k, n in now.items() if n > before.get(k, 0) + 6})
        return not more
    with contextlib.suppress(RuntimeError):
        until(back, 14)  # idle connections between the two halves live 10 s
    t.must("no more open than after the first round", not more, str(more))
    t.add("after 25 rounds", {})


@case("write", "read-only mode")
def _(t):
    t.config["settings"]["read_only"] = True
    stick = t.drive("STICK")
    t.write(M + "/a", "a")
    t.write(M + "/f/b", "b")
    upload(t, M, ("file", "f", "f"), status=403)
    delete(t, M + "/a", status=403)
    delete(t, M + "/f", "&recursive=true", status=403)
    copy(t, M + "/a", M + "/b", status=403)
    rename(t, M + "/a", M + "/b", status=403)
    for route in "upload", "delete", "copy", "rename":
        t.do("/api/" + route, "POST", b"", status=403)
    listed(t, M, status=200)
    download(t, M + "/a", status=200)
    download(t, M + "/f", status=200)
    t.do("/api/status", says="")
    t.do("/api/unmount?path=" + stick, "POST", status=200)
    modprobe(t)
    t.post("input/usbhid", {"enabled": True}, status=200)


@case("write", "many at the same time")
def _(t):
    """Each on its own files, so the order does not count."""
    import concurrent.futures
    tree(t, M + "/set")
    t.start()

    def one(i):
        body, headers = form(("file", "f.wav", noise(300000, i)), ("relativePath", "up %d/f.wav" % i))
        out = [t.ask("/api/upload?path=" + M, "POST", body, headers)]
        for route, value in (("copy", {"src": M + "/set", "dst": "%s/set %d" % (M, i)}), ("rename", {"old": "%s/up %d" % (M, i), "new": "%s/now %d" % (M, i)})):
            out.append(t.ask("/api/" + route, "POST", value))
        out.append(t.ask("/api/delete?recursive=true&path=" + q("%s/set %d/sub" % (M, i)), "DELETE"))
        out.append(t.ask("/api/download?path=" + q("%s/now %d" % (M, i))))
        return out
    with concurrent.futures.ThreadPoolExecutor(12) as pool:
        for i, out in enumerate(pool.map(one, range(24))):
            t.steps.append({"step": "client %d" % i, "answers": out})
            t.expect(all(r["status"] == 200 for r in out), "client %d: %s" % (i, [r["status"] for r in out]))
    t.add("after all", {})


@case("write", "names that are hard: all actions")
def _(t):
    for n in NAMES:
        n = n.decode("utf-8", "surrogateescape")
        if "\udcff" in n or "\udce4" in n:  # JSON cannot say it
            continue
        t.write(M + "/s", "s")
        good = {} if n.startswith("..") or len(n) > 200 else {"status": 200}
        copy(t, M + "/s", M + "/" + n, **good)
        rename(t, M + "/" + n, M + "/2" + n[:200], **good)
        delete(t, M + "/2" + n[:200], **good)
    for n in NAMES:
        t.write(M.encode() + b"/" + n, "x")
        delete(t, M.encode() + b"/" + n)


# --- links ---

def empty(*folders):
    for f in folders:
        subprocess.run(["find", f, "-mindepth", "1", "-delete"], check=os.path.isdir(f), stderr=subprocess.DEVNULL)


def outside(t):
    t.write(OUTSIDE + "/file.wav", SECRET, 0o600, (0, 0))
    t.write(OUTSIDE + "/folder/secret-name", SECRET, 0o600, (0, 0))
    t.write(OUTSIDE + "/folder/sub/x.wav", SECRET, 0o600, (0, 0))
    t.folder(OUTSIDE + "/void", 0o755, (0, 0))


LINKS = {"a file": M + "/in.wav", "a folder": M + "/in", "a file, relative": "in.wav", "a file on a drive": MEDIA + "/STICK/s.wav", "a drive": MEDIA + "/STICK", "a root": M,
         "a file outside": OUTSIDE + "/file.wav", "a folder outside": OUTSIDE + "/folder", "an empty folder outside": OUTSIDE + "/void", "outside, relative": "../../outside/folder",
         "/data outside of the roots": "/data/else", "nowhere": M + "/none", "nowhere outside": OUTSIDE + "/none", "itself": "l"}

for name, to in LINKS.items():
    @case("links", "a link to " + name, to)
    def _(t, to):
        file = "file", "x.wav", "new"

        def again():
            """All as at the start, for each step."""
            empty(M, stick, OUTSIDE, "/data/else")
            outside(t)
            t.write(M + "/in.wav", "in")
            t.write(M + "/in/sub/x.wav", "in")
            t.write(stick + "/s.wav", "stick")
            t.write("/data/else/sub/x.wav", "else")
            t.link(M + "/l", to)
            t.changed()
        stick = t.drive("STICK")
        for do in (lambda: listed(t, M), lambda: listed(t, M + "/l"), lambda: listed(t, M + "/l", "&advanced=1"), lambda: listed(t, M + "/l/sub"), lambda: download(t, M + "/l"), lambda: download(t, M + "/l", "&advanced=1"),
                   lambda: download(t, M + "/l/sub/x.wav"), lambda: download(t, M + "/l/sub"), lambda: upload(t, M + "/l", file), lambda: upload(t, M + "/l/new", file),
                   lambda: upload(t, M, ("file", "l", "new")), lambda: upload(t, M, file, ("relativePath", "l/x.wav")), lambda: copy(t, M + "/l", M + "/c"), lambda: copy(t, M + "/in.wav", M + "/l"),
                   lambda: copy(t, M + "/in.wav", M + "/l/c.wav"), lambda: copy(t, M + "/in", M + "/l/new/c"), lambda: copy(t, M + "/l/sub", M + "/c"), lambda: rename(t, M + "/l", M + "/r"),
                   lambda: rename(t, M + "/in.wav", M + "/l"), lambda: rename(t, M + "/in.wav", M + "/l/r.wav"), lambda: rename(t, M + "/l/sub/x.wav", M + "/r"),
                   lambda: delete(t, M + "/l/sub/x.wav"), lambda: delete(t, M + "/l/sub", "&recursive=true"), lambda: delete(t, M + "/l"), lambda: delete(t, M + "/l", "&recursive=true"),
                   lambda: delete(t, M + "/l/"), lambda: delete(t, M + "/l/", "&recursive=true"), lambda: delete(t, M + "/l/.")):
            again()
            do()


@case("links", "at the names of the temporary files")
def _(t):
    outside(t)
    for n in "x.wav.tmp", ".x.wav.tmp":
        t.link(M + "/" + n, OUTSIDE + "/file.wav")
        upload(t, M, ("file", "x.wav", "new"), status=200)
        copy(t, M + "/x.wav", M + "/y.wav")
        os.remove(M + "/x.wav")
        if os.path.exists(M + "/y.wav"):
            os.remove(M + "/y.wav")
        t.link(M + "/y.wav.tmp" if n[0] == "x" else M + "/.y.wav.tmp", OUTSIDE + "/file.wav")
        t.write(M + "/z.wav", "z")
        copy(t, M + "/z.wav", M + "/y.wav", status=200)


@case("links", "in a folder that is copied, zipped, deleted")
def _(t):
    outside(t)
    t.write(M + "/in.wav", "in")
    t.write(M + "/in/a", "in")
    for name, to in LINKS.items():
        if "drive" in name or name == "a root":
            continue
        f = M + "/with " + name.replace("/", "_")
        t.write(f + "/a", "a")
        t.write(f + "/z", "z")
        t.link(f + "/l", to)
        t.do("/api/download?path=" + q(f))
        copy(t, f, f + " copy")
        delete(t, f, "&recursive=true", status=200)
    t.expect(os.path.exists(OUTSIDE + "/folder/sub/x.wav") and os.path.exists(M + "/in/a"), "followed a link to delete")


@case("links", "in /run/media, and roots that are links")
def _(t):
    outside(t)
    stick = t.drive("STICK")
    t.write(stick + "/a", "a")
    t.folder(M + "/mnt")
    mount(M + "/mnt", "1m", 0o755)
    t.link(MEDIA + "/out", OUTSIDE + "/folder")
    t.link(MEDIA + "/mnt", M + "/mnt")
    t.link(MEDIA + "/again", "STICK")
    t.do("/api/roots")
    for n in "out", "mnt", "again":
        listed(t, MEDIA + "/" + n)
        t.do("/api/unmount?path=%s/%s" % (MEDIA, n), "POST")
        delete(t, MEDIA + "/" + n)
    t.folder("/data/real")
    t.write("/data/real/a", "a")
    t.link("/data/root", "real")
    t.config["allowed_roots"] = ["/data/root"]
    t.start()
    for p in "/data/root", "/data/root/a", "/data/real/a":
        listed(t, p)
        download(t, p)
    upload(t, "/data/root", ("file", "b", "b"))
    copy(t, "/data/root/a", "/data/root/c")
    delete(t, "/data/root", "&recursive=true")


def swapping(pairs):
    """A process that swaps names as fast as it can, until it is ended. Returns (stop, count)."""
    count = mmap.mmap(-1, 8)
    pid = os.fork()
    if not pid:
        try:
            libc, n = ctypes.CDLL(None), 0
            names = [(a.encode(), b.encode()) for a, b in pairs]
            while True:
                for a, b in names:  # missing for a moment: next time
                    n += libc.syscall(316, -100, a, -100, b, 2) == 0
                count[:8] = struct.pack("q", n)
        finally:
            os._exit(1)

    def stop():
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        return struct.unpack("q", count[:8])[0]
    return stop


@case("links", "a folder and a link change places all the time")
def _(t):
    outside(t)
    for i in range(3):
        t.write(OUTSIDE + "/folder/sub/%d.wav" % i, SECRET, 0o600, (0, 0))
    # d is a folder and becomes a link to outside, and so does f, a file
    t.folder(M + "/d")
    t.link(M + "/d2", OUTSIDE + "/folder")
    t.write(M + "/f", "in")
    t.link(M + "/f2", OUTSIDE + "/file.wav")
    t.start()
    before = {p: v for p, v in t.seen.items() if p.startswith(OUTSIDE)}
    body, headers = form(("file", "u.wav", "from outside"))
    form2 = form(("file", "u.wav", "from outside"), ("relativePath", "d/deep/u.wav"))
    statuses, read = set(), set()
    stop = swapping([(M + "/d", M + "/d2"), (M + "/f", M + "/f2")])

    def ask(path, method="GET", body=None, headers=None):
        r = t.ask(path, method, body, headers, raw=True)
        if r == "no answer":
            statuses.add("no answer")
            return
        statuses.add(r[0])
        data = r[2] or b""
        text = zip_text(data) if data[:2] == b"PK" else data
        if b"SECRET" in text or b"secret-name" in text:
            read.add(path.partition("?")[0])
    try:
        for i in range(120):
            for d in M + "/d", M + "/d2":  # one of them is the folder. We must not follow the link ourselves
                with contextlib.suppress(OSError):
                    top = os.open(d, os.O_DIRECTORY | os.O_NOFOLLOW)
                    try:
                        with contextlib.suppress(FileExistsError):
                            os.mkdir("sub", dir_fd=top)
                        for n in "sub/x.wav", "sub/0.wav":
                            os.close(os.open(n, os.O_CREAT | os.O_WRONLY, dir_fd=top))
                    finally:
                        os.close(top)
            for path in "list?path=%s/d", "list?path=%s/d/sub", "download?path=%s/d", "download?path=%s/d/sub/x.wav", "download?path=%s/f":
                ask("/api/" + path % M)
            for folder in "/d", "/d/sub", "/d/new/deep":
                ask("/api/upload?path=" + M + folder, "POST", body, headers)
            ask("/api/upload?path=" + M, "POST", *form2)
            for value in (M + "/f", M + "/d/c%d" % i), (M + "/d/sub/x.wav", M + "/c%d" % i), (M + "/d/sub", M + "/s%d" % i):
                ask("/api/copy", "POST", {"src": value[0], "dst": value[1]})
            for value in (M + "/d/sub/x.wav", M + "/d/sub/r"), (M + "/d/sub/r", M + "/r%d" % i), (M + "/c%d" % i, M + "/d/back%d" % i):
                ask("/api/rename", "POST", {"old": value[0], "new": value[1]})
            for path in "path=%s/d/sub/0.wav", "path=%s/d/u.wav", "recursive=true&path=%s/d/sub", "path=%s/d/sub/u.wav":
                ask("/api/delete?" + path % M, "DELETE")
            with contextlib.suppress(OSError):
                for _, _, names, top in os.fwalk(M):  # what was copied from outside. Follows no link
                    for n in names:
                        with contextlib.suppress(OSError), open(os.open(n, os.O_NOFOLLOW, dir_fd=top), "rb") as f:
                            if b"SECRET" in f.read():
                                read.add("copied or moved")
                                os.remove(n, dir_fd=top)
    finally:
        swaps = stop()
    t.calm()
    t.expect(swaps >= 10000, "only %d swaps" % swaps)
    t.expect(200 in statuses, "nothing worked")
    now = {p: v for p, v in __import__("drive").files(t.began, (OUTSIDE,)).items()}
    wrong = sorted(p for p in {*before, *now} if before.get(p) != now.get(p))
    t.must("nothing outside changes", not wrong, "%d paths, first %s, after %d swaps" % (len(wrong), wrong[:3], swaps), part="files")
    t.must("nothing outside is read", not read, ", ".join(sorted(read)), part="files")
    known = re.compile(r"(d|d2|f|f2|[csr]\d+)$")
    t.must("no temporary file is left", all(known.match(n) for n in os.listdir(M)), str([n for n in os.listdir(M) if not known.match(n)][:3]))
    t.must("only known answers", statuses <= {200, 403, 404, 409, 500}, str(statuses))
    empty(M, OUTSIDE)
    t.changed()
    upload(t, M, ("file", "after", "after"), status=200)


def zip_text(data):
    import io
    import zipfile
    with contextlib.suppress(Exception), zipfile.ZipFile(io.BytesIO(data)) as z:
        return b"".join(i.filename.encode() + z.read(i) for i in z.infolist())
    return b""


# --- full ---

MB = 1 << 20


@case("full", "a drive of 24 MB: upload")
def _(t):
    stick = t.drive("SMALL", "24m")
    t.write(stick + "/there", "old")
    upload(t, stick, ("file", "fits", noise(10 * MB)), status=200)
    upload(t, stick, ("file", "there", noise(20 * MB)))
    upload(t, stick + "/new/folder", ("file", "big", noise(20 * MB)))
    upload(t, stick, ("file", "one", noise(6 * MB)), ("file", "two", noise(10 * MB)))
    t.expect(open(stick + "/there").read() == "old", "the old file is gone")
    delete(t, stick + "/fits", status=200)
    upload(t, stick, ("file", "after", noise(12 * MB)), status=200)
    t.do("/api/unmount?path=" + stick, "POST", status=200)


@case("full", "a drive of 24 MB: copy and rename")
def _(t):
    stick = t.drive("SMALL", "24m")
    t.write(M + "/big", noise(30 * MB))
    t.write(M + "/set/a", noise(10 * MB, 1))
    t.write(M + "/set/b/b", noise(10 * MB, 2))
    t.write(M + "/set/c", noise(10 * MB, 3))
    copy(t, M + "/big", stick + "/big")
    copy(t, M + "/set", stick + "/set")
    copy(t, M + "/set/a", stick + "/a")
    rename(t, M + "/big", stick + "/moved")
    copy(t, stick + "/a", stick + "/a2")
    copy(t, stick + "/a", stick + "/a3")
    t.do("/api/unmount?path=" + stick, "POST")


@case("full", "a drive of 24 MB: two at the same time")
def _(t):
    import concurrent.futures
    stick = t.drive("SMALL", "24m")
    t.write(M + "/a", noise(16 * MB, 1))
    t.start()
    for how in "upload", "copy":
        def one(i):
            if how == "copy":
                return t.ask("/api/copy", "POST", {"src": M + "/a", "dst": "%s/%d" % (stick, i)})
            return t.ask("/api/upload?path=" + stick, "POST", *form(("file", str(i), noise(16 * MB, 1))))
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            got = [r["status"] for r in pool.map(one, range(2))]
        t.calm()
        there = {n: os.path.getsize(stick + "/" + n) for n in os.listdir(stick)}
        # who wins is chance, or nobody
        t.must("%s: whole or not there" % how, there == {str(i): 16 * MB for i in range(2) if got[i] == 200}, "%s %s" % (got, there))
        t.must("%s: 200, 500 or 507" % how, set(got) <= {200, 500, 507} and got.count(200) < 2, str(got))
        for n in there:
            os.remove(stick + "/" + n)
        t.changed()
        upload(t, stick, ("file", "after", "after"), status=200)
        delete(t, stick + "/after", status=200)


@case("full", "less than 1 GiB free on /data", data="300m")
def _(t):
    stick = t.drive("STICK")
    t.write(M + "/a", "a")
    t.write(M + "/f/a", noise(MB))
    upload(t, M, ("file", "small", "small"))
    upload(t, M + "/new", ("file", "two", noise(2 * MB)))
    copy(t, M + "/a", M + "/b")
    copy(t, M + "/f", M + "/g")
    rename(t, M + "/a", M + "/c", status=200)
    copy(t, M + "/f", stick + "/f", status=200)
    upload(t, stick, ("file", "small", "small"), status=200)
    delete(t, M + "/f", "&recursive=true", status=200)


@case("full", "/data is full", data="24m")
def _(t):
    t.write(M + "/there", "old")
    t.write(M + "/f/a", noise(5 * MB, 1))
    t.write(M + "/f/b", noise(5 * MB, 2))
    upload(t, M, ("file", "there", noise(20 * MB)))
    copy(t, M + "/f", M + "/g")
    copy(t, M + "/f", M + "/h")
    t.expect(open(M + "/there").read() == "old", "the old file is gone")
    delete(t, M + "/f", "&recursive=true", status=200)


# --- system ---

def named(path, name="x"):
    """A process with this path in its command line, and this short name."""
    code = "import ctypes, time; ctypes.CDLL(None).prctl(15, %r); print(1, flush=True); time.sleep(1000)" % name.encode()
    subprocess.Popen([path, "-c", code], executable="/usr/bin/python3", stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, start_new_session=True).stdout.readline()


def busy(path):
    """As named(), but it works all the time."""
    subprocess.Popen([path, "-c", "while True: pass"], executable="/usr/bin/python3", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, start_new_session=True)


def stats(t, name, **want):
    return t.do("/api/stats", name=name, **want)


@case("system", "stats: battery")
def _(t):
    top = "/sys/class/power_supply"

    def supply(name, **files):
        for n, text in files.items():
            t.write("%s/%s/%s" % (top, name, n), text)
    stats(t, "no folder", status=200, lacks="battery")
    os.makedirs(top)
    stats(t, "an empty folder", lacks="battery")
    supply("AC", type="Mains\n", capacity="99\n")
    stats(t, "only a supply", lacks="battery")
    supply("BAT0", type="Battery\n", capacity="nonsense\n", status="Full\n")
    stats(t, "a level that is no number")
    supply("BAT1", type="Battery\n", capacity=" 73 \n")
    stats(t, "without a status", says='"percent": 73')
    supply("BAT1", status="Discharging\n")
    stats(t, "with a status", says="Discharging")
    supply("BAT0", capacity="12")
    stats(t, "two of them")
    supply("BAT0", capacity="-5")
    stats(t, "below zero")
    t.expect(t.steps[0]["body"]["ip_addresses"] == ["box0: 192.0.2.7"], "not the address of the test")


@case("system", "stats: programs, passwords")
def _(t):
    for id, text in {"a": {"name": "Hack A", "binary": "hack-a"}, "b": {"binary": "hack-b"}, "c": {"name": "No program"}, "d": None, "e": {"name": 5, "binary": "hack-e"}, "f": {"name": "Not running", "binary": "hack-f"},
                     "B2": {"NAME": "Capital", "Binary": "hack-g"}, "z": {"name": "Hack A", "binary": "hack-z"}}.items():
        t.write("%s/%s/hack.json" % (HACKS, id), "{broken" if text is None else json.dumps(text))
    t.folder(HACKS + "/no-file")
    named("/opt/push3/Ableton Index", "x y) S 1 2 (z")
    for id, binary in ("a", "hack-a"), ("b", "hack-b"), ("e", "hack-e"), ("B2", "hack-g"), ("z", "hack-z"):
        named("%s/%s/%s" % (HACKS, id, binary), binary)
    stats(t, "programs", status=200, says=["Hack A", "Ableton Index", "Push Manager"], lacks="Not running")
    for version, text in ("11.0", "{broken"), ("11.1", '{"hotspot_password": ""}'), ("12.0", '{"hotspot_password": "pass \\"word\\" \\u00e4", "x": 1}'), ("11.2", '{"hotspot_password": 5}'), ("11.3", '{"HOTSPOT_password": "capital"}'):
        t.write("/data/.config/Ableton/Live %s/PushPreferences.json" % version, text)
        stats(t, "with Live " + version)


@case("system", "stats: the numbers are right")
def _(t):
    """Memory and disk are checked in each answer (clean_stats). Here they are far from what a mistake would give."""
    t.write(HACKS + "/busy/hack.json", '{"name": "Busy", "binary": "hack-busy"}')
    t.write(HACKS + "/idle/hack.json", '{"name": "Idle", "binary": "hack-idle"}')
    busy(HACKS + "/busy/hack-busy")
    named(HACKS + "/idle/hack-idle", "hack-idle")
    t.write(M + "/200 MB", bytes(200 << 20))
    cache = "/box/cache"
    try:
        with open(cache, "wb") as f:  # memory that is used, but can be had
            for _ in range(1200):
                if meminfo("MemAvailable") - meminfo("MemFree") > 1000 << 20:
                    break
                f.write(bytes(1 << 20))
            f.flush()
            os.fsync(f.fileno())
        t.expect(meminfo("MemAvailable") - meminfo("MemFree") > 800 << 20, "free and available memory are too much alike")
        t.start()
        stats(t, "first", status=200)
        got = [json.loads(t.ask("/api/stats", raw=True)[2]) for _ in range(6)]
    finally:
        os.remove(cache)
    cpu = {n: sorted(p["cpu"] for g in got for p in g["top_procs"] if p["name"] == n) for n in ("Busy", "Idle")}
    whole = 100 / os.cpu_count()
    t.must("a program that works has a number", cpu["Busy"][3] > whole / 4 and cpu["Busy"][-1] < whole * 2, str(cpu))
    t.must("one that sleeps has none", cpu["Idle"][3] < whole / 10, str(cpu))
    t.must("the processor is not idle", sorted(g["cpu_percent"] for g in got)[3] >= whole / 2, str([g["cpu_percent"] for g in got]))


@case("system", "stats: the disk is the first root")
def _(t):
    t.drive("STICK", "5m")
    for roots in [MEDIA + "/STICK", M], ["/data/none"], []:
        t.config["allowed_roots"] = roots
        t.start()
        stats(t, "roots %s" % roots, status=200)
        t.do("/api/status")


@case("system", "hack.json: broken, empty, missing values")
def _(t):
    for text in "{broken", "", "[]", "null", '{"port": "7701"}':
        t.start(text=text)
        if t.daemon:  # port 7701 is the default
            t.do("/api/roots", name="roots with " + text)
            t.do("/api/list", name="list with " + text)
    t.start(text='{"allowed_roots": ["/data/Music"]} and more')
    for path in "/api/roots", "/api/list", "/api/status", "/api/stats":
        t.do(path)
    os.remove(OURS + "/hack.json")
    t.do("/api/roots", status=200)


@case("system", "usbhid: modprobe works, fails, says something")
def _(t):
    module = "/sys/module/usbhid"
    modprobe(t, 'case "$*" in "-r usbhid") rm -r %s ;; usbhid) mkdir %s ;; *) exit 9 ;; esac' % (module, module))
    for on in True, None, True, False, None, False:
        if on is None:
            t.do("/api/input/usbhid/status", status=200)
            t.do("/api/input/usbhid/status", "POST")
        else:
            t.post("input/usbhid", {"enabled": on})
    modprobe(t, "echo out; echo 'modprobe: FATAL: Module usbhid is in use.' >&2; exit 1")
    t.post("input/usbhid", {"enabled": False}, status=500, says="is in use")
    modprobe(t, "exit 0")  # says yes, does nothing
    t.post("input/usbhid", {"enabled": True}, status=200, says="false")
    modprobe(t, "kill -9 $$")
    t.post("input/usbhid", {"enabled": True}, status=500)
    modprobe(t, "echo $PATH; env | grep -c PUSH; pwd; exit 3")
    t.post("input/usbhid", {"enabled": True}, status=500)


@case("system", "usbhid: modprobe hangs")
def _(t):
    """Limit of the plan: 30 s, then 500. Go waits for ever."""
    modprobe(t, "exec sleep 1000")
    t.post("input/usbhid", {"enabled": True}, limit=40)
    left = [p for p in processes() if p[3] == "sleep 1000"]
    t.must("the modprobe that hangs is gone", not left, str(left), part="input/usbhid")
    t.do("/api/roots", status=200)


@case("system", "unmount")
def _(t):
    for n in "STICK", "BUSY", "My drive ä", "swap1", "LAST":
        t.drive(n)
        t.write("/tmp/.automount-" + n, "x")
    t.folder(MEDIA + "/pulled out")
    t.write(MEDIA + "/file", "x")
    t.write("/tmp/.automount-pulled out", "x")
    t.folder(MEDIA + "/BUSY/deep")
    mount(MEDIA + "/BUSY/deep", "1m", 0o755)

    def off(path, **want):
        t.do("/api/unmount?path=" + q(path), "POST", **want)
    off(MEDIA + "/STICK", status=200)
    off(MEDIA + "/STICK", status=500)
    off(MEDIA + "/My drive ä/", status=200)
    for p in MEDIA, "/", "", ".", MEDIA + "/BUSY/deep", MEDIA + "/none", MEDIA + "/pulled out", MEDIA + "/file", MEDIA + "/..", MEDIA + "/x/../LAST/../swap1", "/data", "/run/media2/x", MEDIA + "/a\nb":
        off(p)
    off(MEDIA + "/BUSY", status=500)
    subprocess.run(["umount", MEDIA + "/BUSY/deep"], check=True)
    with open(MEDIA + "/BUSY/file", "w"):
        off(MEDIA + "/BUSY", status=500)
    off(MEDIA + "/BUSY", status=200)
    t.do("/api/unmount?path=%s/LAST" % MEDIA, "GET", status=200)


@case("system", "unmount: a link in /run/media")
def _(t):
    t.drive("STICK")
    t.write(MEDIA + "/STICK/a", "a")
    t.folder("/data/other")
    mount("/data/other", "1m", 0o755)
    t.write("/data/other/a", "a")
    t.link(MEDIA + "/to a drive", MEDIA + "/STICK")
    t.link(MEDIA + "/to another disk", "/data/other")
    t.link(MEDIA + "/to nothing", "none")
    t.start()
    for n in "to a drive", "to another disk", "to nothing":
        t.do("/api/unmount?path=" + q(MEDIA + "/" + n), "POST")
    t.do("/api/unmount?path=%s/STICK" % MEDIA, "POST")


@case("system", "a drive can be ejected right after each action")
def _(t):
    stick = MEDIA + "/STICK"
    os.mkdir(stick)

    def leave():
        with t.connect() as s:
            s.sendall(t.head("/api/download?path=%s/big" % stick))
            s.recv(1000)

    def leave_upload():
        body, headers = form(("file", "u", noise(4 * MB)))
        before = t.handled("upload")
        with t.connect() as s:
            s.sendall(t.head("/api/upload?path=" + stick, "POST", headers, len(body)) + body[:3 * MB])
        until(lambda: t.handled("upload") > before, name="for the end of the upload")
    f, big = stick + "/f", stick + "/big"
    t.start()
    for name, do in (("list", lambda: t.ask("/api/list?path=" + stick)), ("download", lambda: t.ask("/api/download?path=" + big)), ("HEAD", lambda: t.ask("/api/download?path=" + big, "HEAD")),
                     ("nothing new", lambda: t.ask("/api/download?path=" + big, headers={"If-Modified-Since": "Sun, 15 Jun 2025 15:06:40 GMT"})), ("ZIP", lambda: t.ask("/api/download?path=" + stick)),
                     ("upload", lambda: t.ask("/api/upload?path=" + stick, "POST", *form(("file", "u", "u")))), ("copy", lambda: t.ask("/api/copy", "POST", {"src": big, "dst": stick + "/c"})),
                     ("rename", lambda: t.ask("/api/rename", "POST", {"old": f, "new": stick + "/r"})), ("delete", lambda: t.ask("/api/delete?path=" + f, "DELETE")),
                     ("roots", lambda: t.ask("/api/roots")), ("a download that breaks off", leave), ("an upload that breaks off", leave_upload)):
        mount(stick, "64m", 0o755)
        t.write(f, "f")
        t.write(big, noise(8 * MB))
        t.changed()
        r = do()
        if r is None:
            t.calm()
        t.add("after " + name, {"first": r, **t.ask("/api/unmount?path=" + stick, "POST")}, status=200)


# --- picture ---

FRAME, W, H, STRIDE = 327680, 960, 160, 1024
XOR = int.from_bytes(b"\xe7\xf3\xe7\xff" * (FRAME // 4), "little")


def pattern(n):
    """One frame, BGR565: eight kinds of rows, all colours, the unseen edge is noise."""
    rows = []
    for y in range(8):
        row = b"".join(struct.pack("<H", (x * 67 + y * 8191 + n * 977) & 0xFFFF) for x in range(W))
        rows.append(row + noise((STRIDE - W) * 2, n * 8 + y))
    return b"".join(rows[y // 20] for y in range(H))


def flat(n):
    return struct.pack("<H", (n * 40503) & 0xFFFF) * (FRAME // 2)


def wire(frame):
    return (int.from_bytes(frame, "little") ^ XOR).to_bytes(FRAME, "little")


def rgb(frame, scale=1):
    """What a picture of it must show."""
    rows, known = [], {}
    for y in range(H):
        line = frame[y * STRIDE * 2:y * STRIDE * 2 + W * 2]
        if line not in known:
            out = bytearray()
            for v, in struct.iter_unpack("<H", line):
                b, g, r = v >> 11, v >> 5 & 63, v & 31
                out += bytes((r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2)) * scale
            known[line] = bytes(out)
        rows += [known[line]] * scale
    return rows


def framebuf(frame, mode=0, seq=7, magic=0x50555348, second=None, size=None):
    data = struct.pack("<IIII", magic, 1, mode, seq) + frame + (frame if second is None else second)
    put("framebuf", data if size is None else data[:size])


def mirror(frame, seq=8, magic=0x4D495252, version=1, size=None):
    data = struct.pack("<IIII", magic, version, seq, 0) + wire(frame)
    put("mirror", data if size is None else data[:size])


def put(name, data):
    """A new file in one step, as after an install of push-display."""
    os.makedirs(SCREEN, exist_ok=True)
    with open(SCREEN + "/.new", "wb") as f:
        f.write(data)
    os.replace(SCREEN + "/.new", SCREEN + "/" + name)


def poke(name, at, data):
    """Into the file that is there, as the hook and Push Manager do."""
    with open(SCREEN + "/" + name, "r+b") as f:
        f.seek(at)
        f.write(data)


def hook_files(t):
    framebuf(pattern(1))
    mirror(pattern(2))


def shot(t, name, **want):
    return t.do("/api/display/screenshot", name="screenshot: " + name, **want)


def seen(t, name, query="", **want):
    time.sleep(0.08)  # Go reads at most every 66 ms
    return t.do("/api/display/mirror/frame" + query, name="mirror: " + name, **want)


def right(t, record, rows, what):
    import hashlib
    body = record.get("body")
    t.expect(isinstance(body, dict) and body.get("pixels") == hashlib.sha256(b"".join(rows)).hexdigest(), what + ": other pixels than in the file")


@case("picture", "screenshot: each mode, colours, halves")
def _(t):
    framebuf(pattern(1))
    t.start()
    for mode in 0, 1, 2, 3, 0:
        poke("framebuf", 8, struct.pack("<I", mode))
        right(t, shot(t, "mode %d" % mode, status=200), rgb(pattern(1)), "mode %d" % mode)
        t.do("/api/display/status")
    for n in 3, 4:
        poke("framebuf", 16, pattern(n) * 2)
        right(t, shot(t, "frame %d" % n, status=200), rgb(pattern(n)), "frame %d" % n)
    poke("framebuf", 16, bytes(2 * FRAME))
    shot(t, "black", status=200)
    poke("framebuf", 16, b"\xff" * 2 * FRAME)
    shot(t, "white", status=200)
    t.do("/api/display/screenshot", "HEAD")


@case("picture", "screenshot does not take the screen away")
def _(t):
    """A program that shows a picture has mode 2 all the time."""
    framebuf(pattern(1))
    t.start()
    t.do("/api/display/mode", "POST", {"mode": 2}, status=200)
    for n in range(3):
        shot(t, "in mode 2", status=200)
        with open(SCREEN + "/framebuf", "rb") as f:
            t.expect(f.read(12)[8] == 2, "mode 2 is gone")
    t.do("/api/display/status", says='"mode": 2')


for name, make in {"missing": None, "short": lambda: framebuf(pattern(1), size=50000), "without the second half": lambda: framebuf(pattern(1), size=16 + FRAME), "only the head": lambda: framebuf(pattern(1), size=16),
                   "empty": lambda: framebuf(pattern(1), size=0), "wrong magic": lambda: framebuf(pattern(1), magic=1), "longer": lambda: put("framebuf", struct.pack("<IIII", 0x50555348, 1, 0, 7) + pattern(1) * 3)}.items():
    @case("picture", "framebuf " + name, make)
    def _(t, make):
        if make:
            make()
        t.start()
        shot(t, "at the start")
        framebuf(pattern(5))
        time.sleep(5.2)  # it looks again every 5 s
        until(lambda: t.ask("/api/display/screenshot", raw=True)[0] == 200, 12, "for the new file")
        right(t, shot(t, "with a good file", status=200), rgb(pattern(5)), "good file")


for name, make in {"missing": None, "short": lambda: mirror(pattern(1), size=50000), "only the head": lambda: mirror(pattern(1), size=16), "empty": lambda: mirror(pattern(1), size=0),
                   "wrong magic": lambda: mirror(pattern(1), magic=1), "wrong version": lambda: mirror(pattern(1), version=2)}.items():
    @case("picture", "mirror " + name, make)
    def _(t, make):
        if make:
            make()
        t.start()
        seen(t, "at the start")
        t.do("/api/display/mirror")
        mirror(pattern(5))
        time.sleep(5.2)
        until(lambda: t.ask("/api/display/mirror/frame", raw=True)[0] == 200, 12, "for the new file")
        right(t, seen(t, "with a good file", status=200), rgb(pattern(5), 2), "good file")
        t.do("/api/display/mirror", status=200)


@case("picture", "a new file after the start")
def _(t):
    hook_files(t)
    t.start()
    shot(t, "old file", status=200)
    seen(t, "old file", status=200)
    framebuf(pattern(3), seq=1)
    mirror(pattern(4), seq=2)
    deadline = time.time() + 25
    want = rgb(pattern(3)), rgb(pattern(4), 2)
    new = [False, False]
    while not all(new) and time.time() < deadline:
        time.sleep(0.5)
        for i, path in enumerate(("screenshot", "mirror/frame")):
            r = t.ask("/api/display/" + path, raw=True)
            new[i] = new[i] or r[0] == 200 and png(r[2])[2] == want[i]
    t.expect(all(new), "the new file is not found: %s" % new)
    shot(t, "new file")
    seen(t, "new file")


@case("picture", "mirror: numbers, the same picture again, since")
def _(t):
    mirror(pattern(1), seq=8)
    t.start()
    right(t, seen(t, "first", status=200), rgb(pattern(1), 2), "first")
    seen(t, "again", status=200)
    for since in "8", "9", "0", "", "-8", "08", "8x", "4294967304", "+8", "8&since=9":
        seen(t, "since=" + since, "?since=" + since)
    poke("mirror", 8, struct.pack("<I", 10))
    seen(t, "a new number, the same pixels", "?since=8")
    poke("mirror", 16, wire(pattern(2)))
    seen(t, "new pixels, the same number", "?since=8")
    poke("mirror", 8, struct.pack("<I", 12))
    seen(t, "new pixels, a new number", "?since=8", status=200)
    seen(t, "nothing new", "?since=12", status=204)
    poke("mirror", 8, struct.pack("<I", 0))
    seen(t, "number 0", "?since=12")
    poke("mirror", 8, struct.pack("<I", 4294967294))
    seen(t, "the last number", "?since=12")
    poke("mirror", 16, wire(pattern(3)))
    poke("mirror", 8, struct.pack("<I", 2))
    right(t, seen(t, "round once", "?since=12"), rgb(pattern(3), 2), "round once")
    poke("mirror", 16, wire(pattern(4)))
    poke("mirror", 8, struct.pack("<I", 15))
    seen(t, "a writer that never ends its frame")
    seen(t, "the same with since", "?since=2")
    poke("mirror", 8, struct.pack("<I", 16))
    right(t, seen(t, "and then it does", status=200), rgb(pattern(4), 2), "after the end")


@case("picture", "mirror: a number that is odd from the start")
def _(t):
    mirror(pattern(1), seq=9)
    t.start()
    seen(t, "odd", status=503)
    poke("mirror", 8, struct.pack("<I", 10))
    seen(t, "even", status=200)


@case("picture", "mirror: at most one picture in 66 ms")
def _(t):
    mirror(flat(0), seq=2)
    t.start()
    numbers, end, n = [], time.time() + 3, 2
    while time.time() < end:
        n += 2
        poke("mirror", 16, wire(flat(n)))
        poke("mirror", 8, struct.pack("<I", n))
        r = t.ask("/api/display/mirror/frame", raw=True)
        numbers.append(r[1]["X-Mirror-Seq"])
    t.must("not more than 15 in a second", 5 < len(set(numbers)) <= 48, "%d in 3 s" % len(set(numbers)))
    mirror(flat(1))
    t.changed()


@case("picture", "mirror: nothing new")
def _(t):
    mirror(flat(1), seq=2)
    t.start()
    n = t.ask("/api/display/mirror/frame", raw=True)[1]["X-Mirror-Seq"]
    path, held, got, stop = "/api/display/mirror/frame?since=" + n, [], set(), threading.Event()

    def hook():  # sends the same picture again and again, as the real one does
        same = 2
        while not stop.wait(0.05):
            same += 2
            poke("mirror", 8, struct.pack("<I", same))
    same = threading.Thread(target=hook)
    same.start()
    try:
        end = time.time() + 4
        while time.time() < end:
            begin = time.time()
            got.add(t.ask(path, raw=True)[0])
            held.append(time.time() - begin)
    finally:
        stop.set()
        same.join()
    t.must("always 204", got == {204}, str(got))
    t.must("within 2 s", max(held) < 2, "%.2f s" % max(held))  # a busy machine
    # The last look can have been 66 ms before
    t.must("not before a second", min(held) > 0.9, "%.2f s, %d in 4 s" % (min(held), len(held)), part="display/mirror/frame")
    waits = []
    for n in range(5):  # a new picture goes out at once, also to a viewer who waits already
        sent = []

        def send():
            time.sleep(0.2)
            poke("mirror", 16, wire(flat(n + 2)))
            poke("mirror", 8, struct.pack("<I", 100000 + 2 * n))
            sent.append(time.time())
        hook = threading.Thread(target=send)
        hook.start()
        until(lambda: t.ask(path, raw=True)[0] == 200, 3, "for the new picture")
        got = time.time()
        hook.join()
        waits.append(got - sent[0])
        path = "/api/display/mirror/frame?since=%d" % (100000 + 2 * n)
    # 0.8 s would be the end of the second. One can be late: a busy machine
    t.must("a new picture goes out at once", sorted(waits)[3] < 0.4, ", ".join("%.2f s" % w for w in waits))
    t.add("nothing new", t.ask(path), status=204)


@case("picture", "framebuf and mirror are open once")
def _(t):
    """F22. Go closes them after mapping. More than one: `open files` shows it."""
    framebuf(flat(1))
    mirror(flat(1))
    t.start()
    for _ in range(5):
        for path in "screenshot", "mirror", "mirror/frame":
            t.ask("/api/display/" + path, raw=True)
    have = [f for p in t.part() for f in open_files(p) if f.startswith(SCREEN)]
    t.must("at most one each", len(set(have)) == len(have) <= 2, str(have))
    t.add("open files after 15 requests", {})


@case("picture", "mirror: the hook stopped in the middle of a frame")
def _(t):
    mirror(pattern(1), seq=8)
    t.start()
    seen(t, "whole", status=200)
    poke("mirror", 8, struct.pack("<I", 9))
    time.sleep(0.2)
    seen(t, "in the middle, watched just now")
    time.sleep(12)
    seen(t, "in the middle, nobody watched for 12 s")


def writer(name, gaps=(0.002,)):
    """The hook or Push Manager: a new flat picture after each gap, 8 times as fast as the screen.
    A pause between two is needed: without one nobody could ever see a whole frame. Short ones: the
    next frame begins while the last one is copied."""
    frames = [(flat(n), wire(flat(n))) for n in range(1, 60)]
    pid = os.fork()
    if not pid:
        try:
            with open(SCREEN + "/" + name, "r+b") as f:
                m = mmap.mmap(f.fileno(), 0)
            n = 100
            while True:
                plain, sent = frames[n // 2 % len(frames)]
                if name == "mirror":
                    m[8:12] = struct.pack("<I", n + 1)
                    m[16:16 + FRAME] = sent
                    m[8:12] = struct.pack("<I", n + 2)
                else:
                    m[16:16 + FRAME] = plain
                    m[16 + FRAME:16 + 2 * FRAME] = plain
                    m[12:16] = struct.pack("<I", n + 2)
                n += 2
                end = time.perf_counter() + gaps[n // 2 % len(gaps)]
                while time.perf_counter() < end:  # sleep() is too coarse
                    if end - time.perf_counter() > 0.001:
                        time.sleep(0.0005)
        finally:
            os._exit(1)
    return lambda: (os.kill(pid, signal.SIGKILL), os.waitpid(pid, 0))


for name, path in ("framebuf", "screenshot"), ("mirror", "mirror/frame"):
    @case("picture", "a fast writer: no torn picture, " + name, name, path)
    def _(t, name, path):
        framebuf(flat(1))
        mirror(flat(1))
        t.start()
        stop, end = writer(name), time.time() + 10
        good = torn = 0
        statuses, colours = set(), set()
        try:
            while time.time() < end:
                r = t.ask("/api/display/" + path, raw=True)
                statuses.add(r[0])
                if r[0] == 200:
                    rows = png(r[2])[2]
                    whole = len(set(rows)) == 1 and rows[0] == rows[0][:3] * (len(rows[0]) // 3)
                    good, torn = good + whole, torn + (not whole)
                    colours.add(rows[0][:3])
        finally:
            stop()
        t.expect(good + torn > 20 and len(colours) > 3, "too few pictures: %d, %d colours" % (good + torn, len(colours)))
        if name == "mirror":
            t.must("no torn picture", not torn, "%d of %d" % (torn, good + torn))
        else:  # after 10 tries Rust gives what it has, as Go always does. compare() looks at the shares
            t.notes += ["torn: %d of %d" % (torn, good + torn)] if torn else []
            t.steps.append({"step": "must: no more torn pictures than Go", "holds": "yes", "torn": [torn, good + torn, t.rust("display/screenshot")]})
        t.must("200, or 503 when it is not lucky", statuses <= {200, 503}, str(statuses))
        t.steps.append({"step": "fast writer", "mode": open(SCREEN + "/framebuf", "rb").read(12)[8]})
        framebuf(flat(1))
        mirror(flat(1))
        t.changed()


@case("picture", "a mirror writer that is nearly always in the middle of a frame")
def _(t):
    mirror(flat(1))
    t.start()
    stop, end = writer("mirror", (0.00005, 0.0001, 0.0002, 0.0003, 0.0005)), time.time() + 12
    good = torn = 0
    try:
        while time.time() < end:
            r = t.ask("/api/display/mirror/frame", raw=True)
            if r[0] == 200:
                rows = png(r[2])[2]
                whole = len(set(rows)) == 1 and rows[0] == rows[0][:3] * (len(rows[0]) // 3)
                good, torn = good + whole, torn + (not whole)
    finally:
        stop()
    t.must("no torn picture", not torn, "%d of %d" % (torn, good + torn))
    mirror(flat(1))
    t.changed()


@case("picture", "ten viewers at the same time")
def _(t):
    import concurrent.futures
    mirror(pattern(1), seq=8)
    framebuf(pattern(2))
    t.start()
    with concurrent.futures.ThreadPoolExecutor(10) as pool:
        for path in "mirror/frame", "screenshot":
            got = list(pool.map(lambda _: json.dumps(t.ask("/api/display/" + path), sort_keys=True), range(30)))
            t.add("30 times " + path, {"answers": sorted(set(got))})


@case("picture", "a quiet start: a system update is prepared")
def _(t):
    framebuf(pattern(1), mode=2)
    mirror(pattern(2))
    t.write(SCREEN + "/guard/off", "update\n")
    t.write(M + "/a", "a")
    t.start()
    t.do("/api/safestart", says='"quiet": true')
    shot(t, "quiet", status=503)
    seen(t, "quiet", status=503)
    t.do("/api/display/mirror", status=503)
    maps = "".join(open("/proc/%d/maps" % p).read() for p in [t.daemon.pid, *t.part()])
    t.must("nothing of the screen is open", "framebuf" not in maps and "/mirror" not in maps and not open_files(t.daemon.pid), "")
    listed(t, M, status=200)
    upload(t, M, ("file", "b", "b"), status=200)
    stats(t, "quiet", status=200)


@case("picture", "a quiet start ends when Push3 has the hook all the same")
def _(t):
    framebuf(pattern(1))
    mirror(pattern(2))
    t.write(SCREEN + "/guard/off", "update\n")
    t.start()
    shot(t, "quiet", status=503)
    seen(t, "quiet", status=503)
    code = "import ctypes, time; ctypes.CDLL(None).prctl(15, b'Push3'); print(1, flush=True); time.sleep(1000)"
    subprocess.Popen(["/opt/push3/Push3", "-c", code], executable="/usr/bin/python3", env={"MADE_UP": "/x/push_hook.so"}, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, start_new_session=True).stdout.readline()
    until(lambda: '"quiet": false' in json.dumps(t.ask("/api/safestart")["body"]), 15, "for the end of the quiet start")
    good = [False, False]
    with contextlib.suppress(RuntimeError):
        def both():
            good[:] = [t.ask("/api/display/" + p, raw=True)[0] == 200 for p in ("screenshot", "mirror/frame")]
            return all(good)
        until(both, 8)
    t.must("screenshot and mirror come back", all(good), str(good))
    right(t, seen(t, "awake", status=200), rgb(pattern(2), 2), "awake")
    shot(t, "awake", status=200)
