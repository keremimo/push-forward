# Dispatch: turns client messages into replies and pushes subscribed events.
# No Live imports, no sockets: the caller passes send(client, text) and
# get_song(). Everything runs on Live's engine thread.

import time

from . import protocol
from .errors import CommandError, Later
from .registry import NULL, Registry
from . import ns as namespaces


class _Waiting(object):
    """A line of a client that goes on in a later tick. go: see Later."""

    def __init__(self, client, line, go=None, turns=0):
        self.client, self.line, self.go, self.turns = client, line, go, turns


class _Gone(object):
    """In place of a client that has closed its line. What it said before is done, nobody gets the answer."""


class Hub(object):
    def __init__(self, get_song, send, close=None, log=None, clock=None):
        self._live_song = get_song
        self._song = None
        self._clock = clock or time.time
        self._tstate = {}   # topic -> [ticks seen, next recompute tick, last value]
        self._send = lambda client, text: None if isinstance(client, _Gone) else send(client, text)
        self._close = close
        self._log = log or (lambda msg: None)
        self.registry = Registry()
        self.registry.log = self._log
        namespaces.register_all(self.registry)
        self._subs = {}    # client -> {topic: last sent data (None = not sent yet)}
        self._waiting = []

    def _get_song(self):
        song = self._live_song()
        try:
            other = self._song is not None and song != self._song
        except Exception:          # the old one is gone
            other = True
        if other:
            self._end_waiting()
            self.registry.new_set()
        self._song = song
        self.registry.start(song)
        return song

    # ---- input ----
    def on_line(self, client, line):
        if any(w.client is client for w in self._waiting):      # one after the other
            self._waiting.append(_Waiting(client, line))
        else:
            self._run(client, line)

    def _go_on(self):
        """What waited, in the order it came. Who has to wait again keeps the rest of his."""
        waiting, self._waiting = self._waiting, []
        while waiting:
            w = waiting.pop(0)
            if any(x.client is w.client for x in self._waiting):
                self._waiting.append(w)
            else:
                self._run(w.client, w.line, w.go, w.turns)

    def _end_waiting(self):
        """Another Set is open: the numbers of tracks in what waits mean others there."""
        waiting, self._waiting = self._waiting, []
        for w in waiting:
            msg = protocol.decode(w.line)
            if msg is None or msg.get("ns") is None:        # subscribe: has no track
                self._run(w.client, w.line)
            else:
                self._send(w.client, protocol.err(msg.get("id"), "bad_track"))

    MAX_TURNS = 20      # a client never waits for ever

    def _run(self, client, line, go=None, turns=0):
        msg = protocol.decode(line)
        if msg is None:
            self._send(client, protocol.err(None, "bad_json"))
            return
        req_id = msg.get("id")
        ns = msg.get("ns")
        cmd = msg.get("cmd")
        if not isinstance(cmd, str):
            self._send(client, protocol.err(req_id, "no_cmd"))
            return
        if ns is None:
            if not isinstance(client, _Gone):
                self._builtin(client, req_id, cmd, msg)
            return
        fn = self.registry.find_command(ns, cmd)
        if fn is None:
            code = "unknown_cmd" if self.registry.has_namespace(ns) else "unknown_ns"
            self._send(client, protocol.err(req_id, code))
            return
        try:
            song = self._get_song()
            if go is None:
                self.registry.before(song, ns, cmd, msg, client)
                data = fn(song, msg)
            else:
                data = go(song)
        except Later as e:
            if turns < self.MAX_TURNS:
                self._waiting.append(_Waiting(client, line, e.go, turns + 1))
                return
            self._log("PushHack: %s.%s waited too long" % (ns, cmd))
            self._send(client, protocol.err(req_id, "failed"))
            return
        except CommandError as e:
            self._send(client, protocol.err(req_id, e.code, e.data))
            return
        except Exception as e:
            self._log("PushHack: %s.%s failed: %r" % (ns, cmd, e))
            self._send(client, protocol.err(req_id, "failed"))
            return
        self._send(client, protocol.ok(req_id, data))

    def _builtin(self, client, req_id, cmd, msg):
        if cmd == "hello":
            self._send(client, protocol.ok(req_id, {
                "protocol": protocol.PROTOCOL,
                "script_version": protocol.SCRIPT_VERSION,
                "namespaces": self.registry.namespaces(),
                "topics": self.registry.topics(),
            }))
        elif cmd in ("subscribe", "unsubscribe"):
            topics = msg.get("topics")
            if not isinstance(topics, list) or not all(
                    isinstance(t, str) and self.registry.topic_fn(t) for t in topics):
                self._send(client, protocol.err(req_id, "unknown_topic"))
                return
            subs = self._subs.setdefault(client, {})
            for t in topics:
                if cmd == "subscribe":
                    subs.setdefault(t, None)  # None: send current state next tick
                else:
                    subs.pop(t, None)
            self._send(client, protocol.ok(req_id, {"topics": sorted(subs)}))
        else:
            self._send(client, protocol.err(req_id, "unknown_cmd"))

    # ---- output ----
    def tick(self):
        """Run tick hooks and push changed topics."""
        song = self._get_song()
        self._go_on()
        for fn in self.registry.tick_fns():
            try:
                fn(song)
            except Exception as e:
                self._log("PushHack: tick hook failed: %r" % (e,))
        if not self._subs:
            return
        for t in self.registry.take_again():
            for subs in self._subs.values():
                if t in subs:
                    subs[t] = None
        current = {}
        for subs in self._subs.values():
            for t in subs:
                if t not in current:
                    current[t] = self._topic_value(t, song)
        for client, subs in self._subs.items():
            for t in list(subs):
                value = current.get(t)
                if value is not None and value != subs[t]:
                    subs[t] = value
                    self._send(client, protocol.event(t, None if value is NULL else value))

    # A topic is recomputed at most every `every` ticks, and after a slow
    # build it waits (seconds x BUDGET_TICKS_PER_SEC) ticks, so building uses
    # about 5% of the time at most. In between, subscribers see the last value.
    BUDGET_TICKS_PER_SEC = 200

    def _topic_value(self, t, song):
        st = self._tstate.setdefault(t, [0, 0, None])
        st[0] += 1
        if not self.registry.take_renewed(t) and st[2] is not None and st[0] < st[1]:
            return st[2]
        t0 = self._clock()
        try:
            st[2] = self.registry.topic_fn(t)(song)
        except Exception as e:
            self._log("PushHack: topic %s failed: %r" % (t, e))
            st[2] = None
        took = self._clock() - t0
        st[1] = st[0] + max(self.registry.topic_every(t), int(took * self.BUDGET_TICKS_PER_SEC))
        return st[2]

    def drop_client(self, client):
        self._subs.pop(client, None)
        gone = _Gone()
        for w in self._waiting:
            if w.client is client:
                w.client = gone
