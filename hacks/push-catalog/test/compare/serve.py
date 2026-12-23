"""Web server for the comparison test: catalog, release.json and archives, on
127.0.0.1, plain and with TLS. Can misbehave: see `trick`."""
import http.server
import os
import ssl
import subprocess
import threading

HTTP = "http://127.0.0.1:8080"
HTTPS = "https://localhost:8443"
UNKNOWN_CA = "https://localhost:8444"
WRONG_NAME = "https://localhost:8445"

pages = {}  # path -> page()
asked = []  # [path, User-Agent] of each request
waiting = threading.Event()  # a page with the trick "wait" is half sent
go = threading.Event()  # set: send the rest


def page(body=b"", status=200, trick=None, at=None, to=None):
    """trick: cut (closes before the end), long (says more bytes than there are),
    short (says fewer), no-length, stall (stops, stays open), wait (stops until
    `go`), no-python (403 for the name Python sends). at: where to stop."""
    return dict(body=body, status=status, trick=trick, at=len(body) // 2 if at is None else at, to=to)


def half_sent():
    """Wait until the page with the trick "wait" is half sent."""
    if not waiting.wait(20):
        raise RuntimeError("nobody asked for the page in 20 s")


def reset():
    go.set()  # let go of an old one
    pages.clear()
    asked.clear()
    globals().update(waiting=threading.Event(), go=threading.Event())


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        p, stop, release = pages.get(self.path) or page(b"not here\n", 404), waiting, go
        asked.append([self.path, self.headers.get("User-Agent")])
        body, trick, at = p["body"], p["trick"], p["at"]
        if trick == "no-python" and self.headers.get("User-Agent", "").startswith("Python"):
            p, body = page(b"no\n", 403), b"no\n"
        self.send_response(p["status"])
        if p["to"]:
            self.send_header("Location", p["to"])
        length = {"long": len(body) + 1000, "short": at}.get(trick, len(body))
        if trick != "no-length":
            self.send_header("Content-Length", str(length))
        self.end_headers()
        if trick not in ("cut", "stall", "wait"):
            self.wfile.write(body)
            return
        self.wfile.write(body[:at])
        self.wfile.flush()
        if trick == "stall":
            release.wait(200)
        if trick == "wait":
            stop.set()
            release.wait(200)
            self.wfile.write(body[at:])

    def handle(self):
        try:
            super().handle()
        except OSError:  # client gone, or it does not trust us
            pass


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    tls = None

    def finish_request(self, request, address):
        if self.tls:
            try:
                request = self.tls.wrap_socket(request, server_side=True)
            except OSError:
                return
        super().finish_request(request, address)
        if self.tls:
            request.close()


def certificates(folder):
    """Two CAs (only `ca` is given to the programs), three servers."""
    def run(*a):
        subprocess.run(["openssl", *a], cwd=folder, check=True, capture_output=True)
    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    for ca in "ca", "other-ca":
        run("req", "-x509", *key, "-days", "30", "-subj", "/CN=" + ca, "-keyout", ca + ".key", "-out", ca + ".pem")
    for name, ca, host in ("good", "ca", "localhost"), ("unknown", "other-ca", "localhost"), ("wrong", "ca", "else.test"):
        with open(os.path.join(folder, name + ".ext"), "w") as f:
            f.write("basicConstraints=CA:FALSE\nsubjectAltName=DNS:%s\n" % host)
        run("req", *key, "-subj", "/CN=" + host, "-keyout", name + ".key", "-out", name + ".csr")
        run("x509", "-req", "-in", name + ".csr", "-CA", ca + ".pem", "-CAkey", ca + ".key", "-CAcreateserial",
            "-days", "30", "-extfile", name + ".ext", "-out", name + ".pem")


def start(folder):
    certificates(folder)
    for port, name in (8080, None), (8443, "good"), (8444, "unknown"), (8445, "wrong"):
        s = Server(("127.0.0.1", port), Handler)
        if name:
            s.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            s.tls.load_cert_chain(os.path.join(folder, name + ".pem"), os.path.join(folder, name + ".key"))
        threading.Thread(target=s.serve_forever, daemon=True).start()
