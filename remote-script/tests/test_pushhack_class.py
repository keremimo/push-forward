# Wiring of the ControlSurface subclass, with a stub of Live's framework.
import json
import os
import socket
import sys
import time
import types
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from fakes import FakeSong  # noqa: E402


class StubControlSurface(object):
    song_obj = None

    def __init__(self, c_instance):
        self.logs = []

    def song(self):
        return StubControlSurface.song_obj

    def log_message(self, msg):
        self.logs.append(msg)

    def update_display(self):
        pass

    def disconnect(self):
        pass


def install_stub():
    fw = types.ModuleType("_Framework")
    cs = types.ModuleType("_Framework.ControlSurface")
    cs.ControlSurface = StubControlSurface
    fw.ControlSurface = cs
    sys.modules["_Framework"] = fw
    sys.modules["_Framework.ControlSurface"] = cs


class StubTimer(object):
    """Live.Base.Timer: calls back between ticks. A test fires it by hand."""
    made = []

    def __init__(self, callback, interval, repeat):
        self.callback, self.interval, self.repeat = callback, interval, repeat
        self.running = False
        StubTimer.made.append(self)

    def start(self):
        self.running = True

    def stop(self):
        self.running = False

    def fire(self):
        if self.running:
            self.callback()


def install_timer(timer):
    live = types.ModuleType("Live")
    live.Base = types.SimpleNamespace(Timer=timer)
    sys.modules["Live"] = live


class PushHackClassTest(unittest.TestCase):
    def setUp(self):
        install_stub()
        StubControlSurface.song_obj = FakeSong()
        from PushHack import server
        from PushHack import PushHack as mod
        self.mod = mod
        self.cls = mod.PushHack
        self.saved = (server.open_tcp, server.open_unix, self.cls._server,
                      self.cls._hub, self.cls._active, self.cls._started)
        self.server = server
        # Never bind the real port or socket path in a test.
        server.open_tcp = lambda *a: server.__dict__["_orig_tcp"]("127.0.0.1", 0)
        server._orig_tcp = self.saved[0]
        server.open_unix = lambda *a: None
        self.cls._server = self.cls._hub = self.cls._active = None
        self.cls._started = False
        self.cls._timer, self.cls._timer_after, self.cls._timer_failed = None, 0.0, False
        self.cls._listener_makers = staticmethod(lambda: [("tcp", server.open_tcp)])

    def tearDown(self):
        sys.modules.pop("Live", None)
        if self.cls._server:
            self.cls._server.close()
        (self.server.open_tcp, self.server.open_unix, self.cls._server,
         self.cls._hub, self.cls._active, self.cls._started) = self.saved
        del self.cls._listener_makers

    def test_tick_answers_a_client(self):
        surface = self.cls(object())
        addr = self.cls._server._listeners[0].getsockname()
        c = socket.create_connection(addr)
        self.addCleanup(c.close)
        c.sendall(b'{"id":1,"ns":"transport","cmd":"get"}\n')
        c.settimeout(0.05)
        reply = b""
        end = time.time() + 3
        while b"\n" not in reply and time.time() < end:
            surface.update_display()
            try:
                reply += c.recv(4096)
            except socket.timeout:
                pass
        self.assertEqual(json.loads(reply)["data"]["tempo"], 120.0)

    def test_only_active_instance_pumps_and_listeners_survive_disconnect(self):
        old = self.cls(object())
        new = self.cls(object())
        self.assertIs(self.cls._active, new)
        listeners = list(self.cls._server._listeners)
        old.disconnect()
        self.assertIs(self.cls._active, new)
        self.assertEqual(self.cls._server._listeners, listeners)
        self.assertTrue(self.cls._started)
        new.disconnect()
        self.assertIsNone(self.cls._active)
        new.update_display()  # no active instance: must not raise

    # ---- the fast timer ----
    def with_timer(self):
        StubTimer.made = []
        install_timer(StubTimer)
        surface = self.cls(object())
        return surface, StubTimer.made[-1]

    def connect(self):
        c = socket.create_connection(self.cls._server._listeners[0].getsockname())
        self.addCleanup(c.close)
        c.settimeout(0.02)
        return c

    def lines(self, c, step, n=1, wait=2.0):
        """What the client gets while step() runs again and again."""
        got, end = b"", time.time() + wait
        while got.count(b"\n") < n and time.time() < end:
            step()
            try:
                got += c.recv(65536)
            except socket.timeout:
                pass
        return [json.loads(x) for x in got.splitlines()]

    def test_timer_answers_between_two_ticks(self):
        _, timer = self.with_timer()
        c = self.connect()
        c.sendall(b'{"id":1,"ns":"transport","cmd":"get"}\n')
        got = self.lines(c, timer.fire)
        self.assertEqual([m["id"] for m in got], [1])
        self.assertTrue(timer.repeat)

    def test_topics_stay_on_the_slow_tick(self):
        surface, timer = self.with_timer()
        c = self.connect()
        c.sendall(b'{"id":1,"cmd":"subscribe","topics":["tempo"]}\n')
        got = self.lines(c, timer.fire, n=2, wait=0.3)
        self.assertEqual([m.get("id") for m in got], [1])
        got = self.lines(c, surface.update_display)
        self.assertEqual([m.get("topic") for m in got], ["tempo"])

    def test_timer_inside_a_command_runs_no_other_command(self):
        surface, timer = self.with_timer()
        ran = []

        def slow(song, msg):
            ran.append("in %s" % msg["id"])
            timer.fire()
            surface.update_display()
            ran.append("out %s" % msg["id"])

        self.cls._hub.registry.command("test", "slow", slow)
        a, b = self.connect(), self.connect()
        a.sendall(b'{"id":1,"ns":"test","cmd":"slow"}\n')
        b.sendall(b'{"id":2,"ns":"test","cmd":"slow"}\n')
        a.sendall(b'{"id":3,"ns":"test","cmd":"slow"}\n')
        end = time.time() + 2
        while len(ran) < 6 and time.time() < end:
            surface.update_display()
        self.assertEqual(len(ran), 6)
        for i in range(0, 6, 2):
            self.assertEqual(ran[i].split()[1], ran[i + 1].split()[1], ran)

    def test_timer_waits_after_slow_work_and_the_tick_does_not(self):
        surface, timer = self.with_timer()
        now = [100.0]
        patch = mock.patch.object(self.cls, "_clock", staticmethod(lambda: now[0]))
        patch.start()
        self.addCleanup(patch.stop)
        ran = []

        def slow(song, msg):
            ran.append(msg["id"])
            now[0] += 0.010

        self.cls._hub.registry.command("test", "slow", slow)
        c = self.connect()
        ask = lambda i: c.sendall(b'{"id":%d,"ns":"test","cmd":"slow"}\n' % i)  # noqa: E731
        ask(1)
        self.lines(c, timer.fire)
        self.assertEqual(ran, [1])
        ask(2)
        self.lines(c, timer.fire, wait=0.2)
        self.assertEqual(ran, [1])          # 10 ms of work: 200 ms of rest
        self.lines(c, surface.update_display)
        self.assertEqual(ran, [1, 2])
        ask(3)
        now[0] += 0.201
        self.lines(c, timer.fire)
        self.assertEqual(ran, [1, 2, 3])

    def test_one_timer_for_the_active_instance(self):
        old, first = self.with_timer()
        new = self.cls(object())
        second = StubTimer.made[-1]
        self.assertEqual((first.running, second.running), (False, True))
        old.disconnect()
        self.assertTrue(second.running)
        new.disconnect()
        self.assertFalse(second.running)

    def test_live_without_a_timer_runs_on_the_tick(self):
        def refuse(**kw):
            raise RuntimeError("no timer")
        install_timer(refuse)
        surface = self.cls(object())
        c = self.connect()
        c.sendall(b'{"id":1,"ns":"transport","cmd":"get"}\n')
        self.assertEqual(len(self.lines(c, surface.update_display)), 1)
        self.assertTrue(any("no timer" in m for m in surface.logs), surface.logs)

    def test_an_error_in_the_timer_stays_inside_and_is_logged_once(self):
        surface, timer = self.with_timer()

        def broken():
            raise RuntimeError("boom")
        self.cls._server.poll = broken
        timer.fire()                        # out of the callback: Live would stop the timer
        timer.fire()
        self.assertEqual(len([m for m in surface.logs if "boom" in m]), 1)


if __name__ == "__main__":
    unittest.main()
