"""The cases of the comparison test. Each gets new, empty disks and a Case (drive.py).
Expectations (status=, says= ...) are only what every good program does: they prove that a case
tests what its name says. All else is recorded, not demanded: faults of Go are repaired one by one."""
import collections
import concurrent.futures
import contextlib
import ctypes
import glob
import hashlib
import json
import mmap
import os
import random
import re
import signal
import socket
import sqlite3
import stat
import struct
import subprocess
import sys
import threading
import time
import urllib.parse
import zipfile
import zlib

import drive
import push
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


# All others of Push Manager. A request must not end in the wrong place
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


# --- others: updates, safe start, presets, the Remote Script ---

@case("others", "updates: a build without an address")
def _(t):
    t.start()
    t.do("/api/update/status", status=200)
    for route, body in ("check", None), ("apply", {"version": "9.9.9"}), ("apply", {}), ("dismiss", {"version": "9.9.9"}), ("dismiss", {}), ("settings", {"auto_check": False}), ("settings", {}), ("ack", None):
        t.do("/api/update/" + route)  # wrong method
        t.post("update/" + route, body)
    t.do("/api/update/status", name="after it", status=200)
    t.start()
    t.do("/api/update/status", name="after a restart", status=200)


@case("others", "safe start: nothing installed, and prepared")
def _(t):
    t.start()
    t.do("/api/safestart", status=200)
    t.post("safestart", None)
    for route in "prepare", "on":
        t.do("/api/safestart/" + route)
        t.post("safestart/" + route, None)
    for name, text in ("prepared-off", "update\n"), ("newest-plugins", "Vital\nA\n"):
        t.write(HACKS + "/push-display/guard/" + name, text)
    t.do("/api/safestart", name="with files", status=200)


@case("others", "presets: list, filters, facets, favourites")
def _(t):
    for path in ("Core Library/Devices/Instruments/Drift/Low <1>.adv", "Core Library/Racks/Audio Effects/Wide.adg", "Factory Packs/P1/Presets/Instruments/Pads/a.adg",
                 "User Library/Presets/Instruments/Wavetable/Mine.adv", "User Library/Samples/One Shots/kick ä.wav", "User Library/Samples/x.txt"):
        t.write("/data/Music/Ableton/" + path, "a")
    t.start()
    t.post("presets/refresh", None, status=200)
    t.do("/api/presets/refresh")
    for query in "", "?q=w", "?filter=Instruments", "?type=sample", "?rack=rack", "?rack=preset", "?device=Drift", "?subtype=One%20Shots", "?source=User%20Library", "?q=none":
        t.do("/api/presets" + query, status=200)
    t.do("/api/presets/facets", status=200)
    path = "/data/Music/Ableton/User Library/Samples/One Shots/kick ä.wav"
    for body in {"path": path, "favourite": True}, {"path": path, "tags": ["b", "a<"]}, {"path": path, "favourite": False}, {"path": path, "tags": []}, {}, b"x":
        t.post("presets/meta", body)
        t.do("/api/presets?fav=1", name="favourites", status=200)
        t.do("/api/presets?tag=a", name="a tag", status=200)


class Script:
    """The Remote Script PushHack in Live, made up."""

    def __init__(self, says):
        self.says, self.heard, self.server = says, [], socket.create_server(("127.0.0.1", 7704))
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        with contextlib.suppress(OSError):
            while True:
                with self.server.accept()[0] as c:
                    ask = json.loads(c.makefile().readline())
                    self.heard.append(ask)
                    says = self.says.get((ask.get("ns", ""), ask["cmd"]), {"ok": False, "error": "unknown_cmd"})
                    c.sendall((says if isinstance(says, str) else json.dumps(says)).encode() + b"\n")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.server.shutdown(socket.SHUT_RDWR)
        self.server.close()


LIVE = "play", "stop", "playing", "tempo", "scale", "plugins", "plugin-tree", "listen", "script"


@case("others", "live: the Remote Script")
def _(t):
    t.write("/data/Music/Ableton/User Library/Remote Scripts/PushHack/__init__.py", "")
    t.write("/data/Music/Ableton/User Library/Remote Scripts/PushHack/protocol.py", 'SCRIPT_VERSION = "0.2.0"\n')
    t.write("/data/Music/Ableton/User Library/Remote Scripts/PushHackBrowser/__init__.py", "")
    t.start()
    for route in LIVE:
        t.do("/api/live/" + route, name=route + ": it does not run", status=200)
    good = {"ok": True, "id": 1}
    says = {("", "hello"): {**good, "data": {"protocol": 1, "script_version": "0.1.0"}}, ("transport", "get"): {**good, "data": {"playing": True, "tempo": 128.0}},
            ("transport", "play"): good, ("transport", "stop"): good, ("notes", "scale"): {**good, "data": {"supported": True, "root": 9, "name": "Minor", "intervals": [0, 2, 3], "mode": True}},
            ("browser", "list_plugins"): {**good, "data": {"plugins": [{"vendor": "Acme", "name": "Synth", "presets": ["Warm <1>"]}, {"vendor": "", "name": "x"}]}},
            ("browser", "load"): {**good, "data": {}}, ("browser", "load_sample"): {"ok": False, "error": "not_found"}, ("browser", "load_plugin"): {**good, "data": {}},
            ("listen", "get"): {**good, "data": {"on": False, "ok": True, "input": None, "x": 1.0}}, ("listen", "on"): {**good, "data": {"on": True}}, ("listen", "off"): {**good, "data": {"on": False}}}
    with Script(says) as script:
        for route in LIVE:
            t.do("/api/live/" + route, name=route + ": it runs", status=200)
        for body in ({"name": "a", "category": "Drums"}, {"name": "a", "type": "sample"}, {"name": "a", "type": "plugin", "preset": "b"}, {"name": "a", "type": "plugin"}, {}, b"x"):
            t.post("live/load", body)
        for body in {"on": True, "port": "P"}, {"on": True}, {"on": False}:
            t.post("live/listen", body)
        t.do("/api/live/load")
        for body in {"name": "PushHack"}, {"name": "PushHackBrowser"}, {"name": "PushHackBrowser"}, b"x":
            t.post("live/script/remove-old", body)
        t.do("/api/live/script/remove-old")
        t.add("what it was asked", {"heard": script.heard})
    with Script({k: "OK" for k in says}):
        for route in LIVE:
            t.do("/api/live/" + route, name=route + ": an old one", status=200)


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
    most = {"framebuf": 2 if t.parts.get("screen") == "rust" else 1, "mirror": 1, "midiflt": 1, "midipass": 1}
    t.must("each once, framebuf also where it is drawn", all(have.count(f) <= most[f.split("/")[-1]] for f in have), str(have))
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


# --- the Plugins page: helpers and rules. The made-up Push is in push.py ---

P, VST3 = push.P, push.VST3
TEXTS = re.compile(r"|Starting|Uploading|(Downloading|Unpacking|Looking at|Checking|Installing) .+|Adding presets (from|to) .+")
# Go from before Task 2 breaks these rules when stop or start go wrong. Later programs may not
REPAIRED = b"live-guard" in open(getattr(drive, "PROGRAM", drive.BOX + "/push-manager"), "rb").read()


def push_up(t, live="12.4", scan=True, rows=(), up=True):
    """The Push as Live left it: settings, library, database. up: Live runs."""
    t.write("%s/Live %s/Preferences.cfg" % (push.CONFIGS, {"12.4": "12.4.17", "12.3": "12.3.8"}[live]), push.preferences(live, scan))
    t.write(push.CONFIGS + "/Live 11.3.42/Preferences.cfg", push.preferences("12.3", not scan))  # not this one
    for d in push.VST3, push.PRESETS, push.LIBRARY + "/Presets/Instruments", push.LIBRARY + "/Presets/Audio Effects":
        t.folder(d)
    push.database(t, rows)
    for d in "/data/push-hack", HACKS, SCREEN, SCREEN + "/guard":
        t.folder(d, owner=(0, 0))
    t.write(push.GUARD, push.NOTE, 0o755, (0, 0))
    t.write(push.CATALOG, push.HACKS_OFF, 0o755, (0, 0))
    t.env["SSL_CERT_FILE"] = push.S + "/ca.pem"
    t.mine, t.replaced, t.down, t.new_go = {}, {}, False, False
    if up:
        push.start_live()


def mine(t, path, data, mode=0o644, owner=(1000, 100)):
    """A file of the user: at the end it is as it was, at its place."""
    t.write(path, data, mode, owner)
    t.mine[path] = kept(path)


def mine_bundle(t, files, at=push.VST3):
    push.put(t, files, at)
    t.mine.update({at + "/" + p: kept(at + "/" + p) for p in files})


def kept(path):
    try:
        s = os.lstat(path)
        return s.st_mode, s.st_uid, s.st_gid, s.st_mtime_ns, os.readlink(path) if stat.S_ISLNK(s.st_mode) else drive.content(path, s)
    except OSError as e:
        return type(e).__name__


def in_replaced(t):
    """What lies in replaced/ stays there for ever."""
    now = {p: kept(p) for p in drive.files(t.began, (push.REPLACED,)) if not os.path.isdir(p)}
    t.must("nothing in replaced/ changed or went", all(now.get(p) == x for p, x in t.replaced.items()), str(sorted(set(t.replaced) - set(now))))
    t.replaced.update(now)


def originals(t):
    """F58. Files for the browsers of the plugins: those of the list, no other. A set that is not done may lack some."""
    sets = json.load(open(drive.ORIGINALS))["sets"] if os.path.exists(drive.ORIGINALS) else []
    want = {p: x for s in sets for p, x in s["files"].items()}
    there = {p: hashlib.sha256(open(p, "rb").read()).hexdigest() for d in drive.IN_WINDOWS for r, _, all in os.walk(d) for p in (os.path.join(r, n) for n in all)}
    lacks = [p for s in sets if s["done"] and not s["away"] for p in s["files"] if p not in there]
    wrong = sorted(p for p, x in there.items() if want.get(p) != x)
    t.must("the originals are those of the list", not lacks and not wrong, str((lacks[:3], wrong[:3])))


def page(t):
    """GET /api/plugins without a record."""
    r = t.ask("/api/plugins", raw=True)
    return json.loads(r[2]) if r != "no answer" and r[0] == 200 else {"job": {"running": True}, "restarting": True}


def free(t, limit=60):
    """Until a change may begin: after the start, and after the work that follows a restart."""
    def asked():
        r = t.ask("/api/plugins/remove", "POST", {"id": "none"}, raw=True)
        return r != "no answer" and r[0] not in (409, 503)
    until(asked, limit, "for the end of the clean-up")


def follow(t, limit=60, after=None):
    """Until the job has ended, with the rules for the time while it runs. after: called once it runs."""
    seen, bad = {}, []

    def ended():
        nonlocal after
        job = page(t)["job"]
        step, done = job.get("step", ""), job.get("done", 0)
        if not TEXTS.fullmatch(step):
            bad.append("step %r" % step)
        if done < seen.get(step, 0):
            bad.append("%s: %d after %d" % (step, done, seen[step]))
        seen[step] = done
        if after and job["running"]:
            after, now = None, after
            now()
        return not job["running"]
    until(ended, limit, "for the end of the job")
    t.must("while it runs, `done` never goes down and `step` is a known text", not bad, str(bad[:3]))


def racks_done(t, limit=60):
    until(lambda: not json.loads(t.ask("/api/pluginracks", raw=True)[2])["running"], limit, "for the racks")


def settle(t, limit=60):
    """Nothing goes on any more: no job, no restart, no racks, no helper."""
    until(lambda: (lambda p: not p["job"]["running"] and not p["restarting"])(page(t)), limit, "for the end of the restart")
    for _ in range(3):  # a look at Live's database begins after the answer
        racks_done(t)
        until(lambda: not [p for p in push.helpers() if ".py" in p[3]], 60, "for the helper")
        time.sleep(0.05)


def state_of(t):
    """The page and the racks, without times and without the order of errors."""
    racks = json.loads(t.ask("/api/pluginracks", raw=True)[2])
    racks.pop("last_run", None)
    for k in "errors", "failed":
        if racks["last"].get(k):
            racks["last"][k] = sorted(racks["last"][k])
    return {"page": page(t), "racks": racks}


def act(t, route, body=None, headers=None, method="POST", name=None, after=None, limit=60, says=(), lacks=(), job=True, **want):
    """A request, then until all is quiet. The record: answer, page, racks and all files at the end."""
    r = t.ask("/api/" + route, method, body, headers)
    if job and r["status"] == 200:
        follow(t, limit, after)
    settle(t, limit)
    if job:
        free(t)
    what = "" if not isinstance(body, dict) else " " + json.dumps(body)
    return t.add(name or method + " " + route + what, {**r, "body": {"answer": r.get("body"), **state_of(t)}}, says, lacks, **want)


def install(t, id="alpha", **more):
    return act(t, "plugins/install", {"id": id}, **more)


def add(t, *files, name=None, **more):
    """files: (path, content). As the page sends it: the path first."""
    body, headers = form(*(x for p, data in files for x in (("relativePath", p), ("file", os.path.basename(p), data))))
    return act(t, "plugins/add", body, headers, name=name or "add " + ", ".join(p for p, _ in files[:4]), **more)


def restart(t, name="Restart Live", limit=90, runs=True, route="plugins/restart", body=None, new=True, **more):
    """Restart Live, or the scan switch. runs: Live must run after it. new: and be another one."""
    before, began = push.live(), time.time()
    r = t.ask("/api/" + route, "POST", body)
    if r["status"] == 200:
        until(lambda: not page(t)["restarting"], limit, "for Live")
        settle(t)
        free(t)
        if "ok" in str(r.get("body")) or "true" in str(r.get("body")).lower():
            with contextlib.suppress(RuntimeError):  # "start" ends before Live is there
                until(lambda: not runs or not new or len(set(push.live()) - set(before)) == 2, 10)
            now = push.live()
            t.must(name + (": it is a new Live" if new else ": Live runs"), not runs or now and not (new and set(now) & set(before)), "%s %s" % (before, now), None if REPAIRED else "plugins")
    in_replaced(t)
    return t.add(name, {**r, "body": {"answer": r.get("body"), **state_of(t)}, "calls": [x.strip() for x in push.calls()], "marker": os.path.exists(push.MARKER)}, **more)


def rules(t, runs=True, part=None):
    """After each case. No line in wanted.txt can excuse them."""
    push.let_go()
    push.GO_ON.set()
    if t.daemon:
        settle(t)
    if runs:
        with contextlib.suppress(RuntimeError):
            until(lambda: push.live() and not os.path.exists(push.MARKER), 40)
        t.must("Live runs", bool(push.live()), "", part)
        t.must("no marker", not os.path.exists(push.MARKER), "", part)
    in_replaced(t)
    originals(t)
    gone = {p: (x, kept(p)) for p, x in t.mine.items() if kept(p) != x}
    t.must("each file of the user is as it was", not gone, str(dict(list(gone.items())[:3])))
    with contextlib.suppress(RuntimeError):
        until(lambda: not push.helpers(), 5)
    t.must("no helper and no pm-live is left", not push.helpers(), str(push.helpers()))
    if t.daemon:
        held = push.holders(drive.LOCK)
        t.must("one owner at most", len(held) <= 1 and (bool(held) or not os.path.exists(drive.LOCK)), str(held))


def plugin_case(group, name, *args, data="4g", runs=True, repaired=False, **up):
    """runs: Live runs at the end. repaired: Go from before Task 2 may break that. up: for push_up."""
    def add(f):
        def do(t, *args):
            push_up(t, **up)
            f(t, *args)
            rules(t, runs, "plugins" if repaired and not REPAIRED else None)
        case(group, name, *args, data=data)(do)
        return f
    return add


def begin(t, **more):
    t.start(**more)
    free(t)
    racks_done(t)
    t.changed()


# A row in Live's list for each bundle that the tests use
ROWS = {"Alpha": (push.VITAL, "Alpha", "Box", VST3 + "/Alpha.vst3", "instr"), "Beta": ("B1" * 16, "Beta", "Box", VST3 + "/Beta.vst3", "audiofx"),
        "Beta FX": ("B2" * 16, "Beta FX", "Box", VST3 + "/Beta FX.vst3", "audiofx"), "Beta FX 1": ("B3" * 16, "Beta FX 1", "Box", VST3 + "/Beta FX.vst3", "audiofx")}


def live_sees(t, *names, how="", more=()):
    """Live wrote its list. Racks look every 3 s, if they are on."""
    push.database(t, [ROWS[n] for n in names] + list(more), how)
    time.sleep(3.4)
    settle(t)


# --- plugins ---

@plugin_case("plugins", "install, again, update of what is there, Restart Live, remove")
def _(t):
    begin(t)
    t.do("/api/plugins", status=200)
    install(t, status=200, says=['"phase": "restart"', "could not be used", "Racks and encoders on Push are on now."])
    t.add("what the server heard", {"heard": push.HEARD[:]})
    install(t, name="again", says="Alpha is already installed.")
    restart(t, says='"phase": "ready"')
    act(t, "plugins/remove", {"id": "alpha"}, job=False, says='"phase": "removing"')
    install(t, name="install takes the removal back", says='"phase": "ready"')
    act(t, "plugins/remove", {"id": "alpha"}, job=False)
    restart(t, lacks='"phase": "removing"')
    t.expect(not os.path.exists(VST3 + "/Alpha.vst3") and not os.path.exists(push.PRESETS + "/Alpha/In"), "the plugin is still there")


@plugin_case("plugins", "two bundles from a .deb, without presets")
def _(t):
    begin(t)
    install(t, "beta", status=200, says='"phase": "restart"')
    restart(t)
    act(t, "plugins/remove", {"id": "beta"}, job=False)
    restart(t)


@plugin_case("plugins", "an update waits for Restart Live")
def _(t):
    old = push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})
    push.state(t, [old])
    begin(t)
    install(t, status=200, says='"phase": "staged"')
    act(t, "plugins/remove", {"id": "alpha"}, job=False, says='"phase": "removing"')
    install(t, name="taken back while it waits", says='"phase": "staged"')
    restart(t, says='"phase": "ready"')
    t.expect(open(VST3 + "/Alpha.vst3/Contents/Resources/version.txt").read() == "2", "not the new version")


@plugin_case("plugins", "Manage: the user's own copy goes to replaced/")
def _(t):
    push.put(t, push.alpha("the user's"))
    push.put(t, {"Alpha.vst3/x": b"older"}, push.REPLACED)
    begin(t)
    in_replaced(t)
    install(t, status=200, says='"phase": "staged"')
    restart(t, says="Your own copy of Alpha.vst3 is now")
    t.expect(len(os.listdir(push.REPLACED)) == 2, "not two copies")
    act(t, "plugins/remove", {"id": "alpha"}, job=False)
    restart(t)


@plugin_case("plugins", "missing presets, and a set that the user took away")
def _(t):
    push.HOW["o.zip"] = "none"
    begin(t)
    install(t, status=200, says="The presets from Out could not be downloaded")
    push.HOW.clear()
    install(t, name="only the missing set", says='"name": "Out"')
    act(t, "plugins/pack/remove", {"plugin": "Alpha", "pack": "In"}, job=False, status=200)
    t.expect('"removed": ["In"]' in json.dumps(page(t)), "not in the list of removed sets")
    install(t, name="the set comes back")


for id, how, says in (("a.zip", "other content", "wrong SHA-256"), ("a.zip", "longer", "the file changed"), ("a.zip", "shorter", "the file changed"), ("a.zip", "no length", None),
                      ("a.zip", "too much", None), ("a.zip", "cut", "could not be downloaded"), ("a.zip", "none", "404"), ("a.zip", "to http://127.0.0.1:8443/a.zip", "not https"),
                      ("a.zip", "to @/else/a.zip", None), ("a.zip", "round", "too many redirects"), ("a.zip", "slow", None), ("o.zip", "cut", "Out could not be downloaded"), ("o.zip", "other content", "wrong SHA-256")):
    @plugin_case("plugins", "download of %s: %s" % (id, how), id, how, says)
    def _(t, id, how, says):
        push.HOW[id] = how
        begin(t)
        r = install(t, status=200, limit=100, **({"says": says} if says else {}))
        t.expect(says or not r["body"]["page"]["job"]["error"], "it fails: %r" % r["body"]["page"]["job"]["error"])
        t.add("what the server heard", {"heard": push.HEARD[:]})
        push.HOW.clear()
        install(t, name="and now a good one")


@plugin_case("plugins", "download: silent for a minute")
def _(t):
    push.HOW["a.zip"] = "hold"
    begin(t)
    install(t, status=200, limit=90, says="no data came for too long")
    push.GO_ON.set()


@plugin_case("plugins", "a package that is not what the recipe says")
def _(t):
    begin(t)
    install(t, "gamma", status=200, says="holds another plugin")
    install(t, "none", status=404)


@plugin_case("plugins", "not enough space", data="1500m")
def _(t):
    begin(t)
    install(t, status=200, says="3 GB are needed")
    add(t, ("One.vital", push.vital("One")), says="3 GB are needed")


def cancel(t):
    r = t.ask("/api/plugins/cancel", "POST")
    job = page(t)["job"]
    t.must("cancel is heard", r["status"] == 200 and (job["stopping"] or not job["running"]), str((r, job)))
    push.let_go()


for step in "a.zip", "unpack", "info", "digests", "convert", "try", "o.zip":
    @plugin_case("plugins", "cancel an install at: " + step, step)
    def _(t, step):
        mine(t, push.PRESETS + "/Alpha/Mine/One.vstpreset", push.vstpreset())
        begin(t)
        if ".zip" in step:
            push.HOW[step] = "hold"
        else:
            push.hold(step)

        def now():
            if ".zip" in step:
                until(lambda: any(x.startswith(step) for x in push.HEARD), 30, "for the download")
                time.sleep(0.4)  # some of it is there
            else:
                push.at(step)
            other = [t.ask("/api/" + route, "POST", body)["status"] for route, body in (
                ("plugins/install", {"id": "beta"}), ("plugins/remove", {"id": "alpha"}), ("plugins/restart", None), ("vst3", {"enabled": False}), ("safestart/prepare", None))]
            t.must("nothing else begins during a job", other == [409] * 5, str(other))
            cancel(t)
        install(t, name="cancelled", after=now, says="The job was stopped.")
        push.GO_ON.set()
        push.HOW.clear()
        t.expect(not os.path.exists(VST3 + "/Alpha.vst3"), "the plugin is there")
        install(t, name="and now to its end")


@plugin_case("plugins", "cancel an update: the version before stays")
def _(t):
    push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    push.HOW["o.zip"] = "hold"

    def now():
        until(lambda: any(x.startswith("o.zip") for x in push.HEARD), 30)
        cancel(t)
    install(t, name="cancelled", after=now, says=["The job was stopped.", '"phase": "ready"'])
    t.do("/api/plugins/cancel", "POST", status=409)


SMALL = {"Two.vital": push.vital("Two"), "s/Three.vital": push.vital("Three")}
for what, files in (("a zip", [("x.zip", lambda: push.zipped(push.alpha()))]), ("a packed zip", [("x.zip", lambda: push.zipped(push.alpha(), zipfile.ZIP_DEFLATED))]),
                    ("a .deb", [("x.deb", lambda: push.deb({"usr/" + k: v for k, v in push.alpha().items()}))]), ("a .deb with gzip", [("x.deb", lambda: push.deb(push.alpha(), "gz"))]),
                    ("a .deb with zstd", [("x.deb", lambda: push.deb(push.alpha(), "zst"))]),
                    ("a tar", [("x.tar", lambda: push.tarred(push.alpha()))]), ("a tar.gz", [("x.tar.gz", lambda: push.tarred(push.alpha(), "gz"))]), ("a tar.xz", [("x.tar.xz", lambda: push.tarred(push.alpha(), "xz"))]),
                    ("a folder", lambda: [("down/" + k, v[0]) for k, v in push.alpha().items()]),
                    ("a folder with a bundle, presets and an archive", lambda: [("down/" + k, v[0]) for k, v in push.alpha().items()] + [("down/a/One.vital", push.vital("One")), ("down/more.zip", push.zipped(SMALL)), ("down/.DS_Store", b"x"), ("down/readme", b"x")]),
                    ("a plugin whose name has odd letters", lambda: [(k, v[0]) for k, v in push.plugin("Säge Ω 2").items()])):
    @plugin_case("plugins", "add " + what, files)
    def _(t, files):
        begin(t)
        add(t, *(files() if callable(files) else [(n, f()) for n, f in files]), status=200)
        restart(t)
        ids = [r["id"] for r in page(t)["rows"] if r["managed"]]
        for id in ids:
            act(t, "plugins/remove", {"id": id}, job=False)
        restart(t, name="and out again")


@plugin_case("plugins", "add presets of each kind")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"}), push.ours(t, push.plugin("Lead", push.SURGE), "user-lead", "Lead", classes={push.SURGE: "Lead.vst3"})])
    mine(t, push.PRESETS + "/Alpha/Mine/Same.vstpreset", push.vstpreset())
    begin(t)
    add(t, ("One.vital", push.vital("One")), says="1 preset added")
    add(t, ("Bank.vitalbank", push.zipped({"a/One.vital": push.vital("One"), "Five.vital": push.vital("Five"), "Bad.vital": b"{", "x.txt": b""})), says="already")
    add(t, ("Lead.fxp", push.fxp()), says="Lead: 1 preset added")
    add(t, ("Six.vstpreset", push.vstpreset(b"six")), says="1 preset added")
    add(t, ("Again.vstpreset", push.vstpreset()), says="already")
    add(t, *(("Set/" + n, d) for n, d in SMALL.items()), says="2 presets added")
    add(t, ("Set/Other.vital", push.vital("Other")), name="a set whose name is used", says="Set (2)")
    add(t, ("x.zip", push.zipped({"d/" + n: d for n, d in SMALL.items()})), says="already")
    add(t, ("Bad.vital", push.vital("Bad", "REFUSE")), ("Good.vital", push.vital("Good")), says="could not be used")
    add(t, ("Crash.vital", push.vital("Crash", "CRASH")), ("Last.vital", push.vital("Last")), says="could not be used")
    add(t, ("cut.vstpreset", push.vstpreset()[:50]), ("text.txt", b"hello"))
    add(t, ("Diva/Pads/Soft.h2p", b"/*@Meta\n#AM=Diva\n"), says="These presets need Diva")


@plugin_case("plugins", "a preset that hangs the plugin")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    add(t, ("a.vital", push.vital("a", "HANG")), ("b.vital", push.vital("b")), says=["could not be used", "1 preset added"])


@plugin_case("plugins", "presets without their plugin, and with a plugin of the user")
def _(t):
    begin(t)
    add(t, ("One.vital", push.vital("One")), says="These presets need Alpha")
    add(t, ("One.vstpreset", push.vstpreset(id="C7" * 16)), says="for a plugin that is not installed")
    mine_bundle(t, push.alpha("the user's"))
    mine_bundle(t, push.plugin("Bad", mode=1))
    mine_bundle(t, push.plugin("Below", push.SURGE), VST3 + "/bridge")
    add(t, ("One.vital", push.vital("One")), says="1 preset added")
    add(t, ("Lead.fxp", push.fxp()), says="1 preset added")
    act(t, "plugins/pack/remove", {"plugin": "Alpha", "pack": "One"}, job=False, status=200)


@plugin_case("plugins", "add what is no plugin for the Push")
def _(t):
    mine_bundle(t, push.plugin("Mine", "D1" * 16))
    begin(t)
    good = {k: v[0] for k, v in push.plugin("Mine", "D1" * 16, "2").items()}
    add(t, ("W.vst3", b"MZ"), says="This is a Windows plugin")
    add(t, ("W.vst3/Contents/x86_64-win/W.vst3", b"MZ"), says="This is a Windows plugin")
    add(t, ("M.vst3/Contents/MacOS/M", b"x"), says="This is a Mac plugin")
    add(t, ("O.vst3/Contents/readme", b"x"), says="holds no plugin")
    add(t, *good.items(), says="Mine is already installed. Nothing changed.")
    add(t, ("text.txt", b"x"), says="No plugin or known preset")
    add(t, ("a.zip", push.zipped(SMALL)[:200]), says="could not be unpacked")
    add(t, ("Bad.vst3/Contents/x86_64-linux/Bad.so", b"no program"), says="does not work on Push")
    add(t, *((k, v[0]) for k, v in push.plugin("Ends", mode=1).items()), says="does not work on Push")
    for what, files in (("a path that goes up", push.zipped({"../../x": b"x"})), ("a full path", push.tarred({"/x": b"x"})), ("a link", push.tarred({"Alpha.vst3/a": push.link("/etc")})),
                        ("a hard link", push.tarred({"Alpha.vst3/a": push.link("b", b"1")})), ("a name twice", push.tarred({"a": b"1"})[:1024] + push.tarred({"a": b"1"})),
                        ("33 folders deep", push.zipped({"d/" * 33 + "f": b"x"})), ("junk of a Mac", push.zipped({"__MACOSX/x": b"x", "._a": b"x", ".DS_Store": b"x"}))):
        add(t, ("x.zip", files), name="add an archive with " + what)


@plugin_case("plugins", "a plugin that hangs when it is loaded")
def _(t):
    begin(t)
    add(t, *((k, v[0]) for k, v in push.plugin("Hangs", mode=2).items()), says="timeout after 20s")


@plugin_case("plugins", "uploads that are wrong")
def _(t):
    begin(t)
    x = ("file", "f", b"x")
    for what, parts in (("nothing", []), ("a field only", [("relativePath", "a")]), ("a path that goes up", [("relativePath", "../a"), x]), ("a full path", [("relativePath", "/a"), x]),
                        ("a backslash", [("relativePath", "a\\b"), x]), ("a dot", [("relativePath", "./a"), x]), ("a line break", [("relativePath", "a\nb"), x]), ("an empty path", [("relativePath", ""), x]),
                        ("no UTF-8", [("relativePath", b"a\xff"), x]), ("a long name", [("relativePath", "n" * 256), x]), ("33 parts", [("relativePath", "d/" * 32 + "f"), x]), ("32 parts", [("relativePath", "d/" * 31 + "f"), x]),
                        ("8193 letters", [("relativePath", "d/" * 4096 + "f"), x]), ("the same path twice", [("relativePath", "a"), x, ("relativePath", "a"), x]), ("a file that is a folder", [("relativePath", "a"), x, ("relativePath", "a/b"), x]),
                        ("no path: the name of the file", [x])):
        body, headers = form(*[(p[0], "f", p[2]) if len(p) == 3 else p for p in parts])
        act(t, "plugins/add", body, headers, name="upload: " + what)
    act(t, "plugins/add", b"x", {"Content-Type": "text/plain"}, name="upload: no form", status=400)
    body, headers = form(("file", "f", noise(50000)))
    act(t, "plugins/add", body[:-20], headers, name="upload: without its end", status=400)


@plugin_case("plugins", "20,000 files, and one more")
def _(t):
    begin(t)
    for n in 20001, 20000:
        body, headers = form(*(x for i in range(n) for x in (("relativePath", "d%d/%d" % (i // 1000, i)), ("file", "f", b""))))
        act(t, "plugins/add", body, headers, name="%d files" % n, limit=200, status=413 if n > 20000 else 200)
    act(t, "plugins/add", *form(("file", "x.zip", push.zipped({"%d" % i: b"" for i in range(20001)}))), name="an archive with 20,001 files", limit=200)


@plugin_case("plugins", "2 GB, and one byte more", data="6g")
def _(t):
    begin(t)
    head, tail = b'--b\r\nContent-Disposition: form-data; name="file"; filename="f"\r\n\r\n', b"\r\n--b--\r\n"
    for more in 1, 0:
        size = (2 << 30) + more
        with t.connect(100) as s:
            s.sendall(t.head("/api/plugins/add", "POST", {"Content-Type": "multipart/form-data; boundary=b", "Connection": "close"}, size + len(head) + len(tail)) + head)
            block = memoryview(bytes(4 << 20))
            with contextlib.suppress(OSError):
                for at in range(0, size, len(block)):
                    s.sendall(block[:min(len(block), size - at)])
                s.sendall(tail)
            r = t.answer(s, "POST", "/api/plugins/add")
        follow(t, 100)
        settle(t)
        t.add("2 GB and %d byte" % more, {**r, "body": {"answer": r.get("body"), **state_of(t)}}, status=413 if more else 200)


@plugin_case("plugins", "a client that leaves, and an upload that is cancelled")
def _(t):
    begin(t)
    body, headers = form(("relativePath", "a/f"), ("file", "f", noise(6 << 20)))
    for how in "leaves", "cancelled":
        with t.connect() as s:
            s.sendall(t.head("/api/plugins/add", "POST", headers, len(body)))
            for i in range(5):  # the page hears of it every 200 ms
                s.sendall(body[i << 20:i + 1 << 20])
                time.sleep(0.25)
            until(lambda: page(t)["job"]["done"] > 1 << 20, 20, "for the upload")
            if how == "cancelled":
                cancel(t)
                t.add("its answer", {k: v for k, v in t.answer(s, "POST", "/api/plugins/add").items() if k in ("status", "body")})
        follow(t)
        settle(t)
        now = state_of(t)
        if how == "leaves":  # the words of the reason are chance: reset or end
            now["page"]["job"]["error"] = now["page"]["job"]["error"].partition(":")[0]
        t.add("a client that " + how, {"body": now}, says="cut off" if how == "leaves" else "The job was stopped.")
    add(t, ("One.vital", push.vital("One")), name="and now a good one", status=200)


@plugin_case("plugins", "remove preset sets: changed, shared and missing files")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    add(t, ("First/a.vital", push.vital("a")), ("First/b.vital", push.vital("b")), ("First/c.vital", push.vital("c")))
    add(t, ("Second/a.vital", push.vital("a")), ("Second/d.vital", push.vital("d")), says="already")
    add(t, ("Third/e.vital", push.vital("e")), ("Third/f.vital", push.vital("f")))
    first = push.PRESETS + "/Alpha/First"
    names = sorted(os.listdir(first))
    mine(t, first + "/" + names[1], b"changed by the user")
    os.remove(first + "/" + names[2])
    mine(t, first + "/mine.vstpreset", b"put there by the user")
    t.changed()
    act(t, "plugins/pack/remove", {"plugin": "Alpha", "pack": "First"}, job=False, status=200)
    act(t, "plugins/pack/remove", {"plugin": "Alpha", "pack": "First"}, job=False, name="once more", status=404)
    act(t, "plugins/pack/remove", {"plugin": "Alpha", "pack": "Second"}, job=False, status=200)
    act(t, "plugins/remove", {"id": "alpha"}, job=False)
    restart(t, name="a plugin goes, the sets of the user stay")


@plugin_case("plugins", "a bundle that the user changed is not ours any more")
def _(t):
    a, l = push.alpha(), push.plugin("Lead", push.SURGE)
    push.state(t, [push.ours(t, a, "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"}), push.ours(t, l, "user-lead", "Lead", classes={push.SURGE: "Lead.vst3"})])
    for p in {**a, **l}:
        if p.endswith("version.txt"):
            mine(t, VST3 + "/" + p, b"changed by the user")
    begin(t)
    act(t, "plugins/remove", {"id": "user-lead"}, job=False, status=200)
    act(t, "plugins/remove", {"id": "alpha"}, job=False, status=200)
    restart(t, says="was changed, so it stays")
    t.mine = {p: x for p, x in t.mine.items() if "/Alpha" not in p}
    install(t, name="Install over the changed one", says='"phase": "staged"')
    restart(t, says="Your own copy of Alpha.vst3 is now")


for what, text in (("no JSON", "{"), ("empty", ""), ("another version", '{"version": 2, "plugins": []}'), ("no version", "{}"), ("null", '{"version": 1, "plugins": null, "packs": null}'),
                   ("a field more", '{"version": 1, "plugins": [], "packs": [], "x": 1}'), ("a bad note of a set", '{"version": 1, "plugins": [], "packs": [], "pending": {"plugin": "A", "name": "B", "folder": "../../x"}}')):
    @plugin_case("plugins", "state.json: " + what, text)
    def _(t, text):
        mine_bundle(t, push.plugin("Mine", "D1" * 16))
        t.write(push.STATE, text, owner=(0, 0))
        t.start()
        with contextlib.suppress(RuntimeError):
            free(t, 5)
        page(t)  # Rust tries to end a cut set beside the answer: the next one tells
        time.sleep(1)
        t.do("/api/plugins", status=200)
        install(t)
        act(t, "plugins/remove", {"id": "alpha"}, job=False)
        restart(t)


@plugin_case("plugins", "200 looks at the page during a job")
def _(t):
    begin(t)
    push.HOW["a.zip"] = "hold"

    def now():
        until(lambda: push.HEARD, 20)
        began, bad = time.time(), []
        for _ in range(200):
            r = t.ask("/api/plugins", raw=True)
            if r == "no answer" or r[0] != 200 or not json.loads(r[2])["job"]["running"]:
                bad.append(r)
        t.must("200 good answers in 20 s", not bad and time.time() - began < 20, "%d bad, %.1f s" % (len(bad), time.time() - began))
        push.GO_ON.set()
    install(t, after=now, status=200)


@plugin_case("plugins", "read-only mode")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2")])
    t.config["settings"]["read_only"] = True
    t.start()
    t.do("/api/plugins", status=200)
    for route, body in ("install", {"id": "alpha"}), ("cancel", None), ("remove", {"id": "alpha"}), ("pack/remove", {"plugin": "Alpha", "pack": "In"}), ("restart", None):
        t.post("plugins/" + route, body, status=403)


def cut(t, n, do, pids=None):
    """do() begins something. After rename number n in the folders of the store all of the program is
    killed. True: it was. False: there are fewer renames."""
    r = push.Renames([t.daemon.pid, *t.part()], n)
    do()
    end = time.time() + 40
    try:
        while not r.stopped.wait(0.05):
            p = page(t)
            if not p["job"]["running"] and not p["restarting"] or time.time() > end:
                time.sleep(0.5)
                if not r.stopped.is_set():
                    return False
        kill(t)
        return True
    finally:
        r.end()


def kill(t):
    for p in [t.daemon.pid, *t.part()]:
        with contextlib.suppress(ProcessLookupError):
            os.kill(p, signal.SIGKILL)
    t.daemon.wait()
    t.daemon = None
    until(lambda: not t.part_left(), 5, "for the end of the Rust part")


def cuts(t, setup, do, end):
    """Cut at each rename, then go on with the same owner and with the other one. The end is the same by value."""
    n, begin_at = 0, len(t.steps)
    while n < 40:
        n += 1
        again = False
        for first, then in ((None, None), (False, True), (True, False)):
            t.stop()
            for d in P, VST3, push.PRESETS, "/data/push-hack/pluginracks", push.LIBRARY + "/Presets", *drive.IN_WINDOWS:
                subprocess.run(["rm", "-rf", d], check=True)
            for d in VST3, push.PRESETS, push.LIBRARY + "/Presets/Instruments", push.LIBRARY + "/Presets/Audio Effects":
                t.folder(d)
            t.replaced = {}
            setup()
            if not push.live():
                push.start_live()
            t.start(go=first)
            free(t)
            was = cut(t, n, do)
            again = again or was
            if not was and first is None:
                break
            t.start(go=then)
            free(t, 100)
            in_replaced(t)
            t.must("cut at rename %d: Live runs" % n, bool(push.live()), "")
            end(n)
            settle(t)
            free(t)
            got = {p: x for p, x in drive.files(t.began, (P, VST3, push.PRESETS)).items() if "/helper" not in p and p != drive.ORIGINALS}
            originals(t)
            t.steps.append({"step": "after a cut at each rename and the same work again", "files": got}) if n == 1 and first is None else \
                t.must("cut at rename %d: the same end" % n, got == next(s["files"] for s in t.steps if "files" in s), str({p: (got.get(p), x) for p, x in next(s["files"] for s in t.steps if "files" in s).items() if got.get(p) != x})[:600])
            if not t.rust("plugins") and not (drive.NEW and not drive.GO):
                break  # only Go here: one owner is enough
        if not again:
            break
    # Go is cut once at each rename, Rust three times: one line for each rule. One "no" is a no
    rules, others = {}, []
    for s in t.steps[begin_at:]:
        if s["step"].startswith("must: "):
            rules.setdefault(re.sub(r"at rename \d+", "at each rename", s["step"]), []).append(s["holds"])
        else:
            others.append(s)
    t.steps[begin_at:] = others + [{"step": x, "holds": "no" if "no" in all else "yes"} for x, all in rules.items()]
    t.part_ends[:], t.ends[:] = dict.fromkeys(t.part_ends), dict.fromkeys(t.ends)
    t.changed()
    t.must("there were renames to cut at", n > 3, str(n))


@plugin_case("plugins", "kill -9 at each rename of an install")
def _(t):
    def end(n):
        install_quiet(t)
    cuts(t, lambda: None, lambda: t.ask("/api/plugins/install", "POST", {"id": "alpha"}), end)


@plugin_case("plugins", "kill -9 at each rename of an update")
def _(t):
    def setup():
        push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
    cuts(t, setup, lambda: t.ask("/api/plugins/install", "POST", {"id": "alpha"}), lambda n: install_quiet(t))


def install_quiet(t):
    t.ask("/api/plugins/install", "POST", {"id": "alpha"})
    until(lambda: not page(t)["job"]["running"], 60, "for the job")


# --- restart ---

def shuffle(t):
    """Something of each kind for one restart: in, out, replaced, dropped, and the user's own copy."""
    lead, old = push.plugin("Lead", push.SURGE), push.plugin("Old", "D2" * 16)
    entries = [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"}), push.ours(t, lead, "user-lead", "Lead", classes={push.SURGE: "Lead.vst3"}),
               push.ours(t, old, "user-old", "Old", classes={"D2" * 16: "Old.vst3"}, there=False)]
    push.state(t, entries)
    push.put(t, push.plugin("Beta", "B1" * 16, "the user's", kind="effect"))
    mine_bundle(t, push.plugin("Mine", "D1" * 16))


def staged(t):
    begin(t)
    install(t, status=200, says='"phase": "staged"')
    install(t, "beta", status=200, says='"phase": "staged"')
    act(t, "plugins/remove", {"id": "user-lead"}, job=False, status=200)


@plugin_case("restart", "plugins in, out, replaced, dropped")
def _(t):
    shuffle(t)
    staged(t)
    restart(t, says="Your own copy of Beta.vst3 is now")
    t.expect(not os.path.exists(VST3 + "/Lead.vst3") and open(VST3 + "/Alpha.vst3/Contents/Resources/version.txt").read() == "2", "not all was done")
    restart(t, name="once more, with nothing to do")


@plugin_case("restart", "a plugin that waits was changed on the disk")
def _(t):
    push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    install(t, says='"phase": "staged"')
    for p in glob.glob(P + "/staged/**/version.txt", recursive=True):
        t.write(p, b"changed")
    t.changed()
    restart(t)
    install(t, name="Install again")
    subprocess.run(["rm", "-rf", P + "/staged"], check=True)
    t.changed()
    restart(t, name="the folder is gone")


for live in "12.3", "12.4":
    for scan in True, False:
        @plugin_case("restart", "scanning is %s in Live %s" % ("on" if scan else "off", live), live, scan, live=live, scan=scan)
        def _(t, live, scan):
            shuffle(t)
            staged(t)
            t.do("/api/vst3", status=200, says='"state": "%s"' % ("on" if scan else "off"))
            restart(t)
            t.do("/api/vst3", name="Restart Live turned it on", says='"state": "on"')
            restart(t, name="off", route="vst3", body={"enabled": False}, says='"restarting": true')
            restart(t, name="off, as it is", route="vst3", body={"enabled": False}, says='"restarting": false', runs=False)
            t.do("/api/vst3", name="and off", says='"state": "off"')
            restart(t, name="on", route="vst3", body={"enabled": True}, says='"restarting": true')


for what, data in (("broken", b"nothing"), ("missing", None), ("empty", b""), ("cut", push.preferences()[:300]), ("a wrong count", push.preferences().replace(b"\3\0\0\0", b"\7\0\0\0"))):
    @plugin_case("restart", "Preferences.cfg is " + what, data, scan=False)
    def _(t, data):
        path = push.CONFIGS + "/Live 12.4.17/Preferences.cfg"
        t.write(path, data) if data is not None else os.remove(path)
        push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
        begin(t)
        t.do("/api/vst3", status=200)
        before = push.live()
        t.post("vst3", {"enabled": True})
        time.sleep(1)
        t.must("Live was not stopped for a switch that cannot be made", push.live() == before, "")
        restart(t)


@plugin_case("restart", "wrong requests")
def _(t):
    begin(t)
    for body in b"", b"{", b"{}", b'{"enabled": "yes"}', b'{"enabled": null}', b'{"enabled": 1}', b'{"Enabled": true}', b'{"enabled": true} x', b'{"enabled": true, "x": 1}', b'{"enabled": true' + b" " * 5000 + b"}":
        t.do("/api/vst3", "POST", body, {"Content-Type": "application/json"}, name="POST vst3 %r" % body[:30])
    t.must("Live was not stopped", not push.calls(), str(push.calls()))


# Go from before Task 2 has no time limit and believes an exit code of 0: it would wait for ever, or
# leave the Push without Live
FAULTS = (("stop fails", {"stop": ["fail"]}, True, False), ("stop says 1, but Live is gone", {"stop": ["gone"]}, True, False), ("stop hangs", {"stop": ["hang"]}, True, True),
          ("start fails once", {"start": ["fail"]}, True, False), ("start fails twice", {"start": ["fail"] * 2}, True, False), ("start fails three times", {"start": ["fail"] * 9}, False, False),
          ("start says 0 and brings no Live", {"start": ["nothing"]}, True, True), ("start says 0 three times and brings no Live", {"start": ["nothing"] * 9}, False, True),
          ("start hangs", {"start": ["hang"]}, True, True), ("a child of start keeps the output", {"start": ["child"]}, True, True),
          ("start-guard hangs", {"guard": ["hang"]}, True, False), ("each fault once", {"stop": ["gone"], "start": ["fail", "nothing"]}, True, True))
for what, how, runs, new in FAULTS:
    @plugin_case("restart", what, how, runs, new, runs=runs, repaired=True)
    def _(t, how, runs, new):
        if new and not REPAIRED:
            t.add("left out: a Go without the guard cannot do this", {})
            return
        push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
        begin(t)
        act(t, "plugins/remove", {"id": "alpha"}, job=False)
        for x, words in how.items():
            push.switch(x, *words)
        restart(t, limit=200, runs=runs, new=how.get("stop", [""])[0] not in ("fail", "hang"))
        for x in how:
            push.switch(x)
        if runs:
            restart(t, name="and now a good one")
            return
        t.must("the marker stays, for the next start", os.path.exists(push.MARKER))
        t.start()
        until(lambda: push.live() and not os.path.exists(push.MARKER), 60, "for Live")
        free(t)
        t.do("/api/plugins", name="the next start brings Live back", status=200)


@plugin_case("restart", "another process with Live in its arguments", repaired=True)
def _(t):
    push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
    others = [subprocess.Popen(a, stdin=subprocess.DEVNULL) for a in (["sleep", "1000"], ["/usr/bin/python3", "-c", "import time; time.sleep(1000)", "/opt/push3/Live"], ["tail", "-f", "/opt/push3/push3-launcher.pyc"])]
    try:
        begin(t)
        act(t, "plugins/remove", {"id": "alpha"}, job=False)
        push.switch("start", "fail")
        push.switch("stop", "gone")
        restart(t, name="start fails once, and the other process is no Live", runs=REPAIRED)
        if not push.live():
            t.must("the other process is not taken for Live", False, "", "plugins")
            push.start_live()
            with contextlib.suppress(FileNotFoundError):
                os.remove(push.MARKER)
    finally:
        for p in others:
            p.kill()
            p.wait()


@plugin_case("restart", "no marker possible")
def _(t):
    push.state(t, [push.ours(t, push.alpha("1"), "alpha", "Alpha", version="1", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    act(t, "plugins/remove", {"id": "alpha"}, job=False)
    t.write(push.MARKER + "/x", b"", owner=(0, 0))
    t.changed()
    restart(t, runs=False)
    t.must("no marker, no stop", "stop" not in push.calls(), str(push.calls()), None if REPAIRED else "plugins")
    subprocess.run(["rm", "-r", push.MARKER], check=True)
    t.changed()
    restart(t, name="and now a good one")


@plugin_case("restart", "a bundle that takes longer than 20 s to hash")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"}), push.ours(t, push.plugin("Lead", push.SURGE), "user-lead", "Lead", classes={push.SURGE: "Lead.vst3"})])
    begin(t)
    for id in "alpha", "user-lead":
        act(t, "plugins/remove", {"id": id}, job=False)
    big = VST3 + "/Alpha.vst3/big"
    with push.big_files():
        open(big, "w").close()
        os.truncate(big, 200 << 30)  # sparse: takes no room
    began = time.time()
    t.ask("/api/plugins/restart", "POST")
    until(lambda: not page(t)["restarting"], 90, "for Live")
    took = time.time() - began
    calls = push.calls()
    os.remove(big)  # before the test itself reads all files
    settle(t)
    free(t)
    t.must("Live is back after 20 s and what stop and start take", took < 45, "%.0f s" % took)
    t.add("the time was not enough", {"calls": calls, **state_of(t)})
    restart(t, name="the rest at the next restart")


@plugin_case("restart", "only one at a time")
def _(t):
    push.state(t, [push.ours(t, push.alpha(), "alpha", "Alpha", version="2", classes={push.VITAL: "Alpha.vst3"})])
    begin(t)
    push.hold("stop")
    t.expect(t.ask("/api/plugins/restart", "POST")["status"] == 200, "no restart")
    push.at("stop")
    t.must("the marker is there before the stop", os.path.exists(push.MARKER))
    t.restarts = True
    for route, body in ("plugins/restart", None), ("plugins/install", {"id": "beta"}), ("plugins/remove", {"id": "alpha"}), ("vst3", {"enabled": False}), ("safestart/prepare", None):
        r = t.ask("/api/" + route, "POST", body)
        t.add("during a restart: " + route, {k: r[k] for k in ("status", "body")}, status=409)
    t.do("/api/plugins", name="the page meanwhile", says='"restarting": true')
    push.let_go()
    until(lambda: not page(t)["restarting"], 60)
    settle(t)
    free(t)
    t.restarts = False
    t.do("/api/plugins", name="after it, nothing is held open", status=200)


for alive in True, False:
    @plugin_case("restart", "a marker at the start of Push Manager, Live %s" % ("runs" if alive else "does not run"), alive, up=alive)
    def _(t, alive):
        t.write(push.MARKER, b"", owner=(0, 0))
        t.start()
        until(lambda: push.live() and not os.path.exists(push.MARKER), 60, "for Live")
        free(t)
        t.add("Live", {"calls": push.calls(), "page": page(t)})
        t.must("a Live that runs is not started again", not alive or "start" not in push.calls(), str(push.calls()))


# --- folders ---

@plugin_case("folders", "GET, PUT, add, remove")
def _(t):
    t.start()
    t.do("/api/live/plugin-folders", status=200)
    good = {"folders": [{"name": "Synths", "plugins": ["Alpha", "Säge"], "folders": [{"name": "Old", "plugins": ["Lead"]}]}, {"name": "FX"}]}
    t.do("/api/live/plugin-folders", "PUT", good, status=200)
    t.do("/api/live/plugin-folders", name="and back")
    for route, plugin, path in (("add", "Beta", ["FX"]), ("add", "Beta", ["Synths", "Old"]), ("add", "Beta", ["New", "Deep"]), ("add", "Beta", ["FX"]), ("add", "Beta", []), ("add", "", ["FX"]), ("add", "B", ["a/b"]), ("add", "B", [""]),
                                ("add", "B", [" x"]), ("add", "B", ["ä"]), ("add", "B", ["n" * 40]), ("add", "B", ["n" * 41]), ("add", "B", ["d"] * 8), ("add", "B", ["d"] * 9), ("add", "Q\"<&>\u2028", ["FX"]),
                                ("remove", "Beta", ["FX"]), ("remove", "Beta", ["FX"]), ("remove", "Beta", ["none"]), ("remove", "Beta", []), ("remove", "Beta", ["New", "Deep"])):
        t.post("live/plugin-folders/" + route, {"plugin": plugin, "path": path})
        t.do("/api/live/plugin-folders", name="then")


@plugin_case("folders", "wrong requests")
def _(t):
    t.write("/data/push-hack/plugin-folders.json", '{"folders": [{"name": "A", "plugins": ["x"]}]}', owner=(0, 0))
    t.start()

    def deep(n):
        return {"folders": [{"name": "d", **(deep(n - 1) if n > 1 else {})}]}
    for body in (b"", b"{", b"null", b"[]", b"{}", b'{"folders": null}', b'{"folders": {}}', b'{"folders": [{"name": 1}]}', b'{"folders": [{"name": "a"}]} x', b'{"FOLDERS": [{"NAME": "a"}]}', b'{"folders": [], "x": 1}',
                 b'{"folders": [{"name": "a", "plugins": ["\xff"]}]}', b'{"folders": [{"name": "a", "plugins": null}]}', b'{"folders": [{"name": "\\u0041"}]}', b'{"folders": [{"name": "a", "name": "b"}]}'):
        t.do("/api/live/plugin-folders", "PUT", body, {"Content-Type": "application/json"}, name="PUT %r" % body)
        t.do("/api/live/plugin-folders", name="then")
    for n in 8, 9, 200:
        t.do("/api/live/plugin-folders", "PUT", deep(n), name="PUT, %d deep" % n)
    for name in "", " a", "a ", "a/b", "ä", "a\n", "\x7f", "~", "n" * 40, "n" * 41:
        t.do("/api/live/plugin-folders", "PUT", {"folders": [{"name": name}]}, name="PUT, name %r" % name)
    for size in (1 << 20) - 1, 1 << 20, (1 << 20) + 1, 3 << 20:
        head, tail = b'{"folders": [{"name": "a", "plugins": ["', b'"]}]}'
        t.do("/api/live/plugin-folders", "PUT", head + b"p" * (size - len(head) - len(tail)) + tail, name="PUT, %d bytes" % size)
    for body in b"", b"{", b"{}", b'{"plugin": "a"}', b'{"plugin": 1, "path": []}', b'{"plugin": "a", "path": "b"}', b'{"plugin": "a", "path": null}', b'{"plugin": "' + b"a" * 70000 + b'", "path": ["b"]}':
        for route in "add", "remove":
            t.do("/api/live/plugin-folders/" + route, "POST", body, name="%s %r" % (route, body[:30]))


for what, text in (("broken", "{"), ("empty", ""), ("null", "null"), ("a bad name", '{"folders": [{"name": "a/b"}]}'), ("too deep", '{"folders": [' * 1 + '{"name":"d","folders":[' * 9 + "]}" * 9 + "]}")):
    @plugin_case("folders", "the file is " + what, text)
    def _(t, text):
        t.write("/data/push-hack/plugin-folders.json", text, owner=(0, 0))
        t.start()
        t.do("/api/live/plugin-folders")
        t.post("live/plugin-folders/add", {"plugin": "a", "path": ["b"]})
        t.post("live/plugin-folders/remove", {"plugin": "a", "path": ["b"]})
        t.do("/api/live/plugin-folders", "PUT", {"folders": [{"name": "now good"}]})
        t.do("/api/live/plugin-folders", name="then")


@plugin_case("folders", "the file is a link, a folder, a pipe")
def _(t):
    path = "/data/push-hack/plugin-folders.json"
    t.write("/data/push-hack/other.json", '{"folders": [{"name": "A"}]}', owner=(0, 0))
    os.symlink("other.json", path)
    t.start()
    t.do("/api/live/plugin-folders")
    t.post("live/plugin-folders/add", {"plugin": "a", "path": ["b"]})
    t.do("/api/live/plugin-folders", "PUT", {"folders": []}, name="a link: PUT")
    os.remove(path)
    os.mkdir(path)
    t.changed()
    t.do("/api/live/plugin-folders", name="a folder")
    t.post("live/plugin-folders/add", {"plugin": "a", "path": ["b"]}, name="a folder: add")
    t.do("/api/live/plugin-folders", "PUT", {"folders": []}, name="a folder: PUT")


@plugin_case("folders", "40 changes at the same time")
def _(t):
    t.start()
    def one(n):
        return t.ask("/api/live/plugin-folders/add", "POST", {"plugin": "p%d" % n, "path": ["f%d" % (n % 4)]})
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        rs = list(pool.map(one, range(40)))
    t.must("all are taken", [r["status"] for r in rs] == [200] * 40, str(rs)[:300])
    now = json.loads(t.ask("/api/live/plugin-folders", raw=True)[2])["config"]["folders"]
    t.must("none is lost", sorted((f["name"], p) for f in now for p in f["plugins"]) == sorted(("f%d" % (n % 4), "p%d" % n) for n in range(40)), str(now)[:300])
    t.do("/api/live/plugin-folders", "PUT", {"folders": []})  # the order was chance
    until(lambda: not [n for n in os.listdir("/data/push-hack") if n.endswith(".tmp")], 5)


# --- racks ---

def rack(t, on, **more):
    r = t.ask("/api/pluginracks", "POST", {"enabled": on})
    settle(t)
    return t.add("racks on" if on else "racks off", {**r, "body": {"answer": r.get("body"), **state_of(t)}}, **more)


def rebuild(t, name="rebuild", **more):
    r = t.ask("/api/pluginracks/rebuild", "POST")
    settle(t)
    return t.add(name, {**r, "body": {"answer": r.get("body"), **state_of(t)}}, **more)


def three(t):
    mine_bundle(t, push.plugin("Alpha", push.VITAL, kind="instrument"))
    mine_bundle(t, push.plugin("Beta", "B1" * 16, kind="effect"))
    mine_bundle(t, push.plugin("Beta FX", ["B2" * 16, "B3" * 16], kind="effect", params=20))
    push.database(t, list(ROWS.values()))


@plugin_case("racks", "on, again, off, on")
def _(t):
    three(t)
    begin(t)
    rebuild(t, "rebuild while they are off", status=409)
    made = rack(t, True, status=200)
    t.expect(made["body"]["racks"]["last"]["written"] >= 4, "no racks: %r" % made["body"]["racks"])
    rebuild(t)
    rack(t, True)
    t.start()
    racks_done(t)
    t.add("after a new start", state_of(t))
    rack(t, False)
    rebuild(t, "rebuild while they are off again", status=409)
    rack(t, True)
    for body in b"", b"{", b"{}", b'{"enabled": 1}', b'{"enabled": null}', b"[]", b"x" * 5000:
        r = t.ask("/api/pluginracks", "POST", body)
        settle(t)  # some of them start a run
        t.add("POST pluginracks %r" % body[:20], r)


@plugin_case("racks", "Live's list changes: a plugin more, one less, folders, an empty list")
def _(t):
    three(t)
    begin(t)
    rack(t, True)
    mine_bundle(t, push.plugin("Lead", push.SURGE, kind="instrument"))
    live_sees(t, *ROWS, more=[(push.SURGE, "Lead", "Säge, Ltd./x", VST3 + "/Lead.vst3", "instr")])
    t.add("one more", state_of(t))
    live_sees(t, "Alpha")
    t.add("only one", state_of(t))
    t.ask("/api/live/plugin-folders", "PUT", {"folders": [{"name": "Mine", "folders": [{"name": "Deep", "plugins": ["Alpha"]}]}]})
    time.sleep(3.4)
    settle(t)
    t.add("in a folder of the user", state_of(t))
    t.write("/data/push-hack/plugin-folders.json", "{", owner=(0, 0), when=time.time_ns())
    time.sleep(3.4)
    settle(t)
    t.add("a bad file of folders: nothing goes", state_of(t))
    os.remove("/data/push-hack/plugin-folders.json")
    for how in "wal", "none", "no tables":
        live_sees(t, *ROWS, how=how)
        t.add("the database: " + how, state_of(t))
    push.database(t, list(ROWS.values()))
    rebuild(t)
    t.write(push.DB, b"no database", when=time.time_ns())
    rebuild(t, "a damaged database: nothing goes")
    os.remove(push.DB)
    rebuild(t, "no database: nothing goes")


@plugin_case("racks", "the database is locked by Live")
def _(t):
    three(t)
    begin(t)
    rack(t, True)
    with contextlib.closing(sqlite3.connect(push.DB, isolation_level=None)) as c:
        c.execute("begin exclusive")
        rebuild(t, "locked", status=200)
        c.execute("rollback")
    rebuild(t, "free again")


@plugin_case("racks", "plugins that do not load, that hang, that are gone, that are hacks")
def _(t):
    three(t)
    mine_bundle(t, push.plugin("Ends", "E1" * 16, mode=1))
    mine_bundle(t, push.plugin("Other", "E2" * 16))
    mine_bundle(t, push.plugin("Hack", "E3" * 16, more={"Resources/livedevice.json": b"{}"}))
    row = lambda name, id, type="instr", *off: (id * 16, name, "Box", VST3 + "/%s.vst3" % name, type, *off)
    push.database(t, [*ROWS.values(), row("Ends", "E1"), row("Other", "E2"), row("Hack", "E3"), row("Gone", "E4"), row("Off", "E5", "instr", 1), row("Odd", "E6", "midifx"), (push.VITAL, "Alpha", "Box", VST3 + "/Alpha.vst3", "instr"),
                      ("E7" * 16, "In a file", "", VST3 + "/Beta.vst3/Contents/x86_64-linux/Beta.so", "audiofx")])
    begin(t)
    rack(t, True)
    rebuild(t, "again")
    mine_bundle(t, push.plugin("Ends", "E1" * 16, "2", kind="instrument"))
    t.changed()
    rebuild(t, "one works now")


@plugin_case("racks", "a plugin that hangs")
def _(t):
    three(t)
    mine_bundle(t, push.plugin("Hangs", "E1" * 16, mode=2))
    push.database(t, [*ROWS.values(), ("E1" * 16, "Hangs", "Box", VST3 + "/Hangs.vst3", "instr")])
    begin(t)
    rack(t, True)


@plugin_case("racks", "files of the user at our names")
def _(t):
    three(t)
    top = push.RACKS["instr"]
    mine(t, top + "/Box/Alpha.adg", b"the user's")
    os.makedirs(push.RACKS["audiofx"] + "/Box")
    os.symlink("/none", push.RACKS["audiofx"] + "/Box/Beta.adg")
    os.mkfifo(push.RACKS["audiofx"] + "/Box/Beta FX.adg")
    mine(t, push.LIBRARY + "/Defaults/Plug-In Configurations/x.txt", b"the user's")
    begin(t)
    rack(t, True)
    t.expect(os.path.exists(top + "/Box/Alpha (2).adg"), "no second name")
    rack(t, False)


@plugin_case("racks", "saved over ours, moved, and files beside ours")
def _(t):
    three(t)
    begin(t)
    rack(t, True)
    made = sorted(glob.glob(push.RACKS["instr"] + "/**/*.adg", recursive=True) + glob.glob(push.LIBRARY + "/Defaults/**/*.*", recursive=True))
    t.expect(len(made) >= 2, "too few files: %r" % made)
    for p in made:
        t.write(p, b"saved by the user", when=time.time_ns())
    keep = [p for p in made if not p.endswith(".adg") or REPAIRED]  # G19: Go of before writes over a rack
    t.mine.update({p: kept(p) for p in keep})
    mine(t, push.RACKS["audiofx"] + "/Box/mine.adg", b"beside")
    t.changed()
    rebuild(t, "saved over ours")
    rack(t, False)
    rack(t, True)


for what in "a link to a folder", "a file", "a bad list", "a list that names other files":
    @plugin_case("racks", "in the place of our folder: " + what, what)
    def _(t, what):
        three(t)
        top = push.RACKS["instr"]
        mine(t, "/data/outside/x.adg", b"the user's")
        if what == "a link to a folder":
            t.folder(top)
            os.symlink("/data/outside", top + "/Box")
        elif what == "a file":
            mine(t, top + "/Box", b"a file")
        else:
            t.write(top + "/.pluginracks", "{" if what == "a bad list" else json.dumps(["../../../../../outside/x.adg", "/data/outside/x.adg", "Box/../../x.adg", ".pluginracks", "Box/gone.adg", "Box/"]))
        begin(t)
        rack(t, True)
        rack(t, False)


@plugin_case("racks", "30 plugins, and 371 and 775 parameters")
def _(t):
    rows = []
    for i in range(30):
        id = "%02X" % (0x20 + i) * 16
        push.put(t, push.plugin("Many %02d" % i, id, kind="instrument" if i % 3 else "effect", params=i))
        rows.append((id, "Many %02d" % i, "Maker %d" % (i % 5), VST3 + "/Many %02d.vst3" % i, "instr" if i % 3 else "audiofx"))
    for name, id in ("Surge", push.SURGE), ("Vital", push.VITAL):
        names = [x.split("\t")[1] for x in open("%s/testdata/%s-params.tsv" % (drive.BOX, name.lower()), encoding="utf-8").read().splitlines()]
        push.put(t, push.plugin(name, id, kind="instrument", params=names))
        rows.append((id, name, "Maker", "%s/%s.vst3" % (VST3, name), "instr"))
    push.database(t, rows)
    begin(t)
    rack(t, True)
    rebuild(t, "a second time")


for what, text in (("no list of racks", None), ("a broken list of racks", "{")):
    @plugin_case("racks", "a cut before: " + what, text)
    def _(t, text):
        three(t)
        begin(t)
        rack(t, True)
        for p in glob.glob("/data/push-hack/pluginracks/c*.json"):
            os.remove(p) if text is None else t.write(p, text, owner=(0, 0))
        t.changed()
        rebuild(t)
        rack(t, False)


# --- turns: at the same time ---

TURNS = {"install": ("plugins/install", lambda n: {"id": "alpha"}), "restart": ("plugins/restart", lambda n: None), "scan": ("vst3", lambda n: {"enabled": n % 2 == 1}), "Prepare": ("safestart/prepare", lambda n: None),
         "remove a set": ("plugins/pack/remove", lambda n: {"plugin": "Alpha", "pack": "none"})}


def turns(t, rounds, *names):
    """All at the same time. One gets the turn and holds it until the others have their answer."""
    begin(t)
    wrong, won = [], collections.Counter()
    for n in range(rounds):
        push.GO_ON.clear()
        push.HOW["a.zip"] = "hold"
        push.hold("catalog")
        flag = (t.ask("/api/vst3")["body"]["state"] == "off") + 2  # the scan switch must have something to do
        gate = threading.Barrier(len(names))

        def one(name):
            route, body = TURNS[name]
            gate.wait()
            return t.ask("/api/" + route, "POST", body(flag), limit=60)["status"]
        with concurrent.futures.ThreadPoolExecutor(len(names)) as pool:
            jobs = {name: pool.submit(one, name) for name in names}
            with contextlib.suppress(RuntimeError):  # two that got the turn: one of them waits for us
                until(lambda: sum(j.done() and j.result() != 200 for j in jobs.values()) >= len(names) - 1, 10)
            t.ask("/api/plugins/cancel", "POST")
            push.let_go()
            push.GO_ON.set()
        got = {k: j.result() for k, j in jobs.items()}
        if sorted(got.values()) != [200] + [409] * (len(names) - 1):
            wrong.append(got)
        won.update(k for k, s in got.items() if s == 200)
        until(lambda: (lambda p: not p["job"]["running"] and not p["restarting"])(page(t)), 60, "for the end")
        free(t)
        if got.get("Prepare") == 200:
            t.ask("/api/safestart/on", "POST", limit=60)
            free(t)
    settle(t)
    t.must("each time one gets the turn and the others get 409", not wrong, "%d of %d: %s" % (len(wrong), rounds, wrong[:3]))
    print("turns: %s" % dict(won), file=sys.stderr)  # chance: not compared
    subprocess.run("rm -rf %s/guard/* /data/push-hack/plugins/tmp/*" % SCREEN, shell=True)
    t.changed()


for rounds, names in ((500, ("install", "Prepare")), (12, ("install", "restart")), (12, ("install", "scan")), (12, ("restart", "scan")), (12, ("restart", "Prepare")), (12, ("scan", "Prepare")), (10, ("install", "restart", "scan", "Prepare"))):
    @plugin_case("turns", " and ".join(names) + ", %d times" % rounds, rounds, names)
    def _(t, rounds, names):
        turns(t, rounds, *names)
        t.add("the page", {k: v for k, v in page(t).items() if k in ("rows", "error", "restarting")})  # who won the last round is chance: scan, job


@plugin_case("turns", "two installs, 200 times")
def _(t):
    begin(t)
    wrong = []
    for n in range(200):
        push.GO_ON.clear()
        push.HOW["a.zip"] = push.HOW["b.deb"] = "hold"
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            got = list(pool.map(lambda id: t.ask("/api/plugins/install", "POST", {"id": id})["status"], ("alpha", "beta")))
        if sorted(got) != [200, 409]:
            wrong.append(got)
        t.ask("/api/plugins/cancel", "POST")
        push.GO_ON.set()
        until(lambda: not page(t)["job"]["running"], 30)
        free(t)
    t.must("each time one job", not wrong, str(wrong[:3]))
