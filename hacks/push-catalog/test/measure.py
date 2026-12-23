#!/usr/bin/env python3
"""What Push Catalog costs: time, memory, processor. Linux only, reads /proc. Takes 13 minutes.

  measure.py PROGRAM [CATALOG]   CATALOG: an address. Default: a server of its own, https, 16 hacks

Starts PROGRAM beside the installed one: own port, and all of its files in a new folder, so it
touches no hack and no list. IDLE=seconds: shorter than 10 minutes, to try this script.
"""
import http.server
import json
import os
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

TICK = os.sysconf("SC_CLK_TCK")
HACKS = 16


def processes(top):
    """top and all below it."""
    below = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open("/proc/%s/stat" % pid) as f:
                below.setdefault(int(f.read().rpartition(")")[2].split()[1]), []).append(int(pid))
        except OSError:  # just ended
            pass
    out = [top]
    for pid in out:
        out += below.get(pid, [])
    return out


def memory(pid):
    """VmRSS in MB."""
    try:
        with open("/proc/%d/status" % pid) as f:
            return next((int(x.split()[1]) / 1024 for x in f if x.startswith("VmRSS:")), 0)
    except OSError:
        return 0


def used(pid):
    """Processor seconds, with the children that have ended."""
    with open("/proc/%d/stat" % pid) as f:
        return sum(map(int, f.read().rpartition(")")[2].split()[11:15])) / TICK


class Peak(threading.Thread):
    """Looks every 50 ms: the program alone, and with all children."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.alone, self.all, self.end = pid, 0, 0, threading.Event()
        self.start()

    def run(self):
        while True:
            each = [memory(p) for p in processes(self.pid)]
            self.alone, self.all = max(self.alone, each[0]), max(self.all, sum(each))
            if self.end.wait(0.05):
                return

    def stop(self):
        self.end.set()
        self.join()
        return self.alone, self.all


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        base = "https://localhost:%d" % self.server.server_port
        if self.path == "/catalog.json":
            hacks = [dict(id="hack-%d" % i, name="Hack %d" % i, description="x" * 200, author="me",
                          release_url="%s/%d.json" % (base, i)) for i in range(HACKS)]
            body = dict(catalog_version=2, hacks=hacks)
        else:
            body = dict(version="2", download_url=base + "/none", released_at="2026-01-01T00:00:00Z")
        body = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


def serve(folder):
    """Address of the catalog, and the file with its CA."""
    def run(*a):
        subprocess.run(["openssl", *a], cwd=folder, check=True, capture_output=True)
    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    run("req", "-x509", *key, "-days", "30", "-subj", "/CN=ca", "-keyout", "ca.key", "-out", "ca.pem")
    with open(folder + "/ext", "w") as f:
        f.write("basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\n")
    run("req", *key, "-subj", "/CN=localhost", "-keyout", "key", "-out", "csr")
    run("x509", "-req", "-in", "csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "30",
        "-extfile", "ext", "-out", "pem")
    http.server.ThreadingHTTPServer.request_queue_size = 64  # with 5, some of 8 at once wait 1 s
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(folder + "/pem", folder + "/key")
    server.socket = tls.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "https://localhost:%d/catalog.json" % server.server_port, folder + "/ca.pem"


def main(program, registry=None):
    idle = int(os.environ.get("IDLE", "600"))
    folder = tempfile.mkdtemp(prefix="push-catalog-measure-")
    daemon = None
    try:
        env = {k: v for k, v in os.environ.items() if not k.startswith(("PUSH_HACK", "PUSH_CATALOG", "PIDF"))}
        if not registry:
            registry, env["SSL_CERT_FILE"] = serve(folder)
        for name in "data/logs", "initd", "rc", "vst3", "presets":
            os.makedirs(folder + "/" + name)
        for i in range(HACKS):
            os.makedirs(folder + "/data/hacks/hack-%d" % i)
            with open(folder + "/data/hacks/hack-%d/hack.json" % i, "w") as f:
                json.dump(dict(id="hack-%d" % i, name="Hack", version="1", port=7711 + i), f)
        env.update(PUSH_HACK_DIR=folder + "/data", PUSH_HACK_INITD_DIR=folder + "/initd",
                   PUSH_HACK_RC_DIR=folder + "/rc", PUSH_CATALOG_VST3_DIR=folder + "/vst3",
                   PUSH_CATALOG_PRESETS_DIR=folder + "/presets")
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        with open(folder + "/hack.json", "w") as f:
            json.dump(dict(id="push-catalog", port=port, settings=dict(registry=registry)), f)

        def ask(path):
            with urllib.request.urlopen("http://127.0.0.1:%d%s" % (port, path), timeout=120) as a:
                return json.load(a)

        def show(what, value, unit):
            print("%-52s %9.2f %s" % (what, value, unit), flush=True)

        with open(folder + "/log", "w") as log:
            begin = time.monotonic()
            daemon = subprocess.Popen([program, "-config", folder + "/hack.json"], env=env, stdin=subprocess.DEVNULL,
                                      stdout=log, stderr=log)
        while True:
            try:
                there = ask("/api/installed")
                break
            except OSError:
                if daemon.poll() is not None or time.monotonic() - begin > 60:
                    sys.exit("does not answer:\n" + open(folder + "/log").read())
                time.sleep(0.002)
        show("start to first answer of /api/installed", (time.monotonic() - begin) * 1000, "ms")
        if len(there) != HACKS:
            sys.exit("/api/installed is wrong: %s" % there)
        pid = daemon.pid
        time.sleep(min(60, idle))
        show("memory after 60 s idle", memory(pid), "MB")
        show("the same, with children", sum(map(memory, processes(pid))), "MB")

        peak, before, begin = Peak(pid), used(pid), time.monotonic()
        hacks = ask("/api/catalog")
        took = time.monotonic() - begin
        alone, both = peak.stop()
        if not hacks or not any(h["version"] for h in hacks):
            sys.exit("/api/catalog is wrong: %s" % hacks)
        time.sleep(0.5)  # children are counted when they have ended
        show("/api/catalog", took * 1000, "ms")
        show("processor time of it", (used(pid) - before) * 1000, "ms")
        show("memory at its peak", alone, "MB")
        show("the same, with children", both, "MB")
        time.sleep(min(60, idle))
        show("memory 60 s after it", memory(pid), "MB")
        show("the same, with children", sum(map(memory, processes(pid))), "MB")

        before, begin = used(pid), time.monotonic()
        for _ in range(100):
            ask("/api/installed")
        took = time.monotonic() - begin
        time.sleep(0.5)
        show("100 times /api/installed", took * 1000, "ms")
        show("processor time of it", (used(pid) - before) * 1000, "ms")

        before = used(pid)
        time.sleep(idle)
        show("processor time of %d s idle" % idle, (used(pid) - before) * 1000, "ms")
    finally:
        if daemon and daemon.poll() is None:
            daemon.terminate()
            try:
                daemon.wait(10)
            except subprocess.TimeoutExpired:
                daemon.kill()
        shutil.rmtree(folder, ignore_errors=True)


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    main(*sys.argv[1:])
