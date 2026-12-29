# How long PushHack takes to answer. Not a test: it asks a running Live, and only
# reads (transport.get). On a Push, through a tunnel:
#
#   ssh -N -L 17704:127.0.0.1:7704 ableton@push.local
#   python3 remote-script/tests/latency.py --port 17704
#
# "spaced": one request, then a random gap, as from a button. "loop": the next
# request right after each answer, the most one client can ask.

import argparse
import json
import random
import socket
import time


def ask(sock, rest, n):
    t0 = time.perf_counter()
    sock.sendall(b'{"id":%d,"ns":"transport","cmd":"get"}\n' % n)
    while b"\n" not in rest:
        got = sock.recv(65536)
        if not got:
            raise SystemExit("PushHack closed the line")
        rest += got
    line, rest = rest.split(b"\n", 1)
    if not json.loads(line).get("ok"):
        raise SystemExit("PushHack says: %s" % line.decode())
    return (time.perf_counter() - t0) * 1000, rest


def say(name, ms):
    ms = sorted(ms)
    at = lambda q: ms[min(len(ms) - 1, int(q * len(ms)))]  # noqa: E731
    print("%-7s n=%-4d p50=%6.1f ms  p95=%6.1f ms  max=%6.1f ms  %5.1f answers/s"
          % (name, len(ms), at(0.5), at(0.95), ms[-1], 1000.0 * len(ms) / sum(ms)))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=7704)
    p.add_argument("-n", type=int, default=100)
    a = p.parse_args()
    with socket.create_connection((a.host, a.port), timeout=5) as s:
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        rest, spaced, loop = b"", [], []
        for i in range(a.n):
            time.sleep(random.uniform(0.02, 0.15))
            ms, rest = ask(s, rest, i)
            spaced.append(ms)
        for i in range(a.n):
            ms, rest = ask(s, rest, i)
            loop.append(ms)
    say("spaced", spaced)
    say("loop", loop)


if __name__ == "__main__":
    main()
