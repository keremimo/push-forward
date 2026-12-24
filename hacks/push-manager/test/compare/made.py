"""Plugins that load, presets, archives, Live's plugin list, and an https server for the recipes: all made
by the test, nothing of anybody else. For push.py, and for measure.py and load.py on a Push: so nothing
here may touch a file outside of the folders that it is given."""
import gzip
import hashlib
import http.server
import io
import json
import lzma
import os
import socketserver
import sqlite3
import ssl
import struct
import subprocess
import tarfile
import threading
import time
import zipfile

FROM = "/box"  # here are livedevice.so and recipes-real.json, the recipes of this repo
S = "/box/push"  # and here is room for us
CLASSES = S + "/classes"  # as the program sees it
SERVER = 8443
VITAL = "56535456697461766974616C00000000"
SURGE = "ABCDEF019182FAEB566D624153675854"

# A plugin that takes each preset, but those with one of three words in it. MODE 1: ends the helper,
# 2: hangs. livedevice.so takes only its own kind of preset. No library named: the old linker of the
# image cannot read the new libc, and the program that loads it has one
PLUGIN = r"""
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
struct info { unsigned char id[16]; int many; char category[32], name[64]; };
static const unsigned char id[16] = { ID };
static int no(void *t, const char *i, void **o) { if (o) *o = 0; return -1; }
static unsigned one(void *t) { return 1; }
static int zero(void *t) { return 0; }
static int none(void *t) { return -1; }
static int set_state(void *t, void ***stream) {
    static char b[1 << 20];
    int got = 0;
    ((int (*)(void *, void *, int, int *))(*stream)[3])(stream, b, sizeof b - 1, &got);
    if (memmem(b, got, "CRASH", 5)) abort();
    if (memmem(b, got, "HANG", 4)) for (;;) pause();
    return memmem(b, got, "REFUSE", 6) ? 1 : 0;
}
static void *component[] = { no, one, one, zero, zero, none, none, zero, none, none, none, zero, set_state, none };
static void *it = component;
static int about(void *t, char *o) { memset(o, 0, 580); strcpy(o, "Box"); return 0; }
static int count(void *t) { return 1; }
static int class(void *t, int n, struct info *o) {
    memset(o, 0, sizeof *o);
    memcpy(o->id, id, 16);
    o->many = 0x7FFFFFFF;
    strcpy(o->category, "Audio Module Class");
    strcpy(o->name, NAME);
    return 0;
}
static int create(void *t, const char *c, const char *i, void **o) { *o = &it; return 0; }
static void *factory[] = { no, one, one, about, count, class, create };
static void *all = factory;
void *GetPluginFactory(void) { return &all; }
__attribute__((constructor)) static void begin(void) {
    if (MODE == 1) _exit(7);
    if (MODE == 2) for (;;) pause();
}
"""


def compile(text, out, *how):
    with open(S + "/x.c", "w") as f:
        f.write("#define _GNU_SOURCE\n" + text)
    subprocess.run(["gcc", "-O1", "-w", *how, "-o", out, S + "/x.c"], check=True)


# --- plugins, presets, archives ---

COMPILED = {}


def plugin(name, id=None, version="1", mode=0, kind=None, params=3, more=None):
    """{path below the bundle's folder: (content, mode)}. kind: made from livedevice.so, with parameters
    (a number, or lines of testdata/*.tsv), id is one class or more. Else our small one."""
    top = "%s.vst3/Contents/" % name
    if kind:
        so = open(FROM + "/livedevice.so", "rb").read()
        # With a file livedevice.json it is a hack's own device, and racks leave it out
        assert so.count(b"/livedevice.json") == 1
        so = so.replace(b"/livedevice.json", b"/testplugin.json")
        rows = params if isinstance(params, list) else ["Knob %d" % i for i in range(params)]
        about = [{"key": "k%d" % i, "name": x, "min": 0, "max": 1} for i, x in enumerate(rows)]
        ids = [id] if isinstance(id, str) else id
        with open("%s/classes/%s.json" % (S, name), "w") as f:
            json.dump({"classes": [{"uid": u, "name": name + (" %d" % n if n else ""), "kind": kind, "params": about} for n, u in enumerate(ids)]}, f)
        extra = {top + "Resources/testplugin.json": (json.dumps({"vendor": "Box", "socket": "/none", "classes": "%s/%s.json" % (CLASSES, name)}).encode(), 0o644)}
    else:
        key = name, id or VITAL, mode
        if key not in COMPILED:
            compile(PLUGIN, S + "/x.so", "-shared", "-fPIC", "-nostdlib", "-DMODE=%d" % mode, '-DNAME="%s"' % name, "-DID=" + ",".join("0x" + key[1][i:i + 2] for i in range(0, 32, 2)))
            COMPILED[key] = open(S + "/x.so", "rb").read()
        so, extra = COMPILED[key], {}
    return {top + "x86_64-linux/%s.so" % name: (so, 0o755), top + "Resources/version.txt": (version.encode(), 0o644), **extra, **{top + k: (v, 0o644) for k, v in (more or {}).items()}}


def tree_of(folder):
    """The same for a bundle on the disk, of any size."""
    all, top = hashlib.sha256(), os.path.realpath(folder)
    names = [os.path.relpath(os.path.join(d, f), top).encode() for d, _, fs in os.walk(top) for f in fs]
    for rel in sorted(names):
        one = hashlib.sha256()
        with open(os.path.join(top.encode(), rel), "rb") as f:
            for piece in iter(lambda: f.read(1 << 20), b""):
                one.update(piece)
        all.update(b"%d %s %s\n" % (len(rel), rel, one.hexdigest().encode()))
    return all.hexdigest()


def tree(files):
    """Hash of a bundle, as in state.json."""
    top = next(iter(files)).split("/")[0] + "/"
    all = hashlib.sha256()
    for p in sorted(files, key=str.encode):
        rel = p[len(top):]
        all.update(b"%d %s %s\n" % (len(rel.encode()), rel.encode(), hashlib.sha256(files[p][0]).hexdigest().encode()))
    return all.hexdigest()


def vital(name, word="soft"):
    return json.dumps({"synth_version": "1.5.5", "preset_style": "Pad", "preset_name": name, "settings": {"volume": 1, "word": word}}).encode()


def vstpreset(state=b"state", id=VITAL):
    body = b"VST3" + struct.pack("<I", 1) + id.encode() + struct.pack("<Q", 48 + len(state)) + state
    return body + b"List" + struct.pack("<I", 1) + b"Comp" + struct.pack("<QQ", 48, len(state))


def fxp(name="Lead"):
    xml = ('<patch><meta name="%s" category="Leads"/></patch>' % name).encode()
    chunk = b"sub3" + struct.pack("<I", len(xml)) + bytes(24) + xml
    return b"CcnK" + struct.pack(">I", 52 + len(chunk)) + b"FPCh" + bytes(44) + struct.pack(">I", len(chunk)) + chunk


def plain(files):
    return {k: v if isinstance(v, tuple) else (v, 0o644) for k, v in files.items()}


def zipped(files, how=zipfile.ZIP_STORED):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for name, (data, mode) in plain(files).items():
            i = zipfile.ZipInfo(name, (2025, 1, 1, 0, 0, 0))
            i.external_attr, i.compress_type = (0o100000 | mode) << 16, how
            z.writestr(i, data)
    return out.getvalue()


def tarred(files, kind=""):
    """A value that is a TarInfo goes in as it is: links."""
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w", format=tarfile.GNU_FORMAT) as t:
        for name, (data, mode) in plain(files).items():
            i = data if isinstance(data, tarfile.TarInfo) else tarfile.TarInfo(name)
            i.name = name
            if isinstance(data, bytes):
                i.size, i.mode = len(data), mode
            t.addfile(i, io.BytesIO(data) if isinstance(data, bytes) else None)
    data = out.getvalue()
    return gzip.compress(data, mtime=0) if kind == "gz" else lzma.compress(data) if kind == "xz" else data


def link(to, kind=tarfile.SYMTYPE):
    i = tarfile.TarInfo()
    i.type, i.linkname = kind, to
    return i


def deb(files, kind="xz"):
    out = b"!<arch>\n"
    for name, data in ("debian-binary", b"2.0\n"), ("data.tar." + kind, tarred(files, kind)):
        out += b"%-16s%-12d%-6d%-6d%-8s%-10d`\n" % (name.encode(), 0, 0, 0, b"100644", len(data)) + data + b"\n" * (len(data) % 2)
    return out


def uuid(id):
    return "-".join((id[:8], id[8:12], id[12:16], id[16:20], id[20:])).lower()


def list_of_plugins(at, rows, how=""):
    """A database as Live's. rows: (class, name, vendor, path, type). how: "wal": the last row is only in
    the -wal file, "none": tables without a row, "no tables"."""
    for x in "", "-wal", "-shm":
        if os.path.exists(at + x):
            os.remove(at + x)
    c = sqlite3.connect(at)
    if how == "wal":
        c.execute("pragma journal_mode=wal")
    if how != "no tables":
        c.execute("create table plugin_modules (module_id integer primary key, path text)")
        c.execute("create table plugins (plugin_id integer primary key, module_id integer, dev_identifier text, name text, vendor text, enabled integer)")
    for i, (id, name, vendor, path, type, *off) in enumerate([] if how in ("none", "no tables") else rows):
        if how == "wal" and i == len(rows) - 1:
            c.commit()
            c.execute("pragma wal_checkpoint(truncate)")
        c.execute("insert into plugin_modules values (?, ?)", (i, path))
        c.execute("insert into plugins values (?, ?, ?, ?, ?, ?)", (i, i, "device:vst3:%s:%s?n=%s" % (type, uuid(id), name), name, vendor, 0 if off else 1))
    c.commit()
    out = {x: open(at + x, "rb").read() for x in (("", "-wal") if how == "wal" else ("",))}
    c.close()
    return out


# --- recipes and their server ---

FILES, HOW, HEARD, GO_ON, RUNS = {}, {}, [], threading.Event(), []


def alpha(version="2", **more):
    return plugin("Alpha", version=version, **more)


def beta(version="1.0"):
    return {**plugin("Beta", "B1" * 16, version, kind="effect"), **plugin("Beta FX", ["B2" * 16, "B3" * 16], version, kind="effect")}


def packages():
    """What the recipes bring."""
    FILES["a.zip"] = zipped({**{"p/" + k: v for k, v in alpha().items()}, "p/pre/One.vital": vital("One"), "p/pre/Two.vital": vital("Two"), "p/pre/Bad.vital": vital("Bad", "REFUSE"), "p/readme": b"x"})
    FILES["o.zip"] = zipped({"x/Three.vital": vital("Three"), "x/One again.vital": vital("One"), "x/y/Four.vital": vital("Four")}, zipfile.ZIP_DEFLATED)
    FILES["b.deb"] = deb({"usr/lib/" + k: v for k, v in beta().items()})
    FILES["g.zip"] = zipped(plugin("Gamma"))


def recipes(programs, rs=None):
    """rs, or our recipes.json, in the place of the real ones. The same length: spaces fill up. So exactly the
    program that was given is tested, only with other data. A program of an older commit has the real ones of
    that commit beside it: PROGRAM-recipes.json."""
    rs = rs or json.load(open(os.path.dirname(os.path.abspath(__file__)) + "/recipes.json"))
    for r in rs:
        for p in [r["package"], *(x for x in r["presets"] if "url" in x)]:
            data = FILES[p["url"][2:]]
            p.update(url="https://127.0.0.1:%d/%s" % (SERVER, p["url"][2:]), sha256=hashlib.sha256(data).hexdigest(), size=len(data))
    text = json.dumps(rs, separators=(",", ":")).encode()
    for path in programs:
        own = path + "-recipes.json"
        real = open(own if os.path.exists(own) else FROM + "/recipes-real.json", "rb").read()
        if len(text) > len(real):
            raise ValueError("the recipes of the test are too long: %d, not %d" % (len(text), len(real)))
        data = open(path, "rb").read()
        if data.count(real) != 1:
            raise ValueError("%s does not hold its recipes.json" % path)
        with open(path, "wb") as f:
            f.write(data.replace(real, text.ljust(len(real))))


def certificate():
    """For 127.0.0.1, three days. The program believes it by SSL_CERT_FILE."""
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "3", "-subj", "/CN=box",
                    "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", S + "/key.pem", "-out", S + "/ca.pem"], check=True, stderr=subprocess.DEVNULL)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        name = self.path[1:]
        HEARD.append("%s, %s, %s" % (name, self.headers["User-Agent"], self.headers["Accept-Encoding"]))
        how, data = HOW.get(name, "good"), FILES.get(name.split("/")[-1])
        self.close_connection = True
        if data is None or how == "none":
            return self.send_error(404)
        if how.startswith("to "):  # another address
            return self.head(302, 0, Location=how[3:].replace("@", "https://127.0.0.1:%d" % SERVER))
        if how == "round":
            return self.head(302, 0, Location="/" + name)
        if how == "other content":
            data = data[:-9] + b"X" * 9
        self.head(200, {"longer": len(data) + 5, "shorter": len(data) - 5, "no length": None, "too much": None}.get(how, len(data)))
        if how in ("cut", "hold"):
            self.wfile.write(data[:len(data) // 2])
            self.wfile.flush()
            if how == "cut":
                return
            GO_ON.wait(100)
            data = data[len(data) // 2:]
        if how == "slow":  # longer than the 30 s that other limits have
            for i in range(0, len(data), len(data) // 34 + 1):
                self.wfile.write(data[i:i + len(data) // 34 + 1])
                time.sleep(1)
            return
        if how.startswith("speed "):  # MB a second
            began, piece = time.monotonic(), 1 << 18
            for i in range(0, len(data), piece):
                self.wfile.write(data[i:i + piece])
                time.sleep(max(0, began + (i + piece) / float(how[6:]) / (1 << 20) - time.monotonic()))
            return
        self.wfile.write(data + (b"and more" if how == "too much" else b""))

    def head(self, code, size, **more):
        self.send_response(code)
        for k, v in more.items():
            self.send_header(k, v)
        if size is not None:
            self.send_header("Content-Length", str(size))
        self.send_header("Connection", "close")
        self.end_headers()

    def log_message(self, *_):
        pass


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True

    def handle_error(self, *_):  # a client that goes: many cases want it
        pass

    def finish_request(self, request, client):  # the hello of TLS not in the thread that accepts
        request.settimeout(130)
        super().finish_request(CONTEXT.wrap_socket(request, server_side=True), client)


def serve(port=8443):
    """port 0: a free one. Again: only with the new certificate."""
    global CONTEXT, SERVER
    CONTEXT = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    CONTEXT.load_cert_chain(S + "/ca.pem", S + "/key.pem")
    if not RUNS:
        RUNS.append(Server(("127.0.0.1", port), Handler))
        SERVER = RUNS[0].server_port
        threading.Thread(target=RUNS[0].serve_forever, daemon=True).start()
