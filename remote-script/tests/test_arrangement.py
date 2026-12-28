import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from arrlive import ArrSong as LiveSong, ArrTrack as LiveTrack  # noqa: E402
from fakes import FakeSong, FakeTrack  # noqa: E402
from PushHack.hub import Hub  # noqa: E402
from PushHack.ns import arrange_edit, arrangement as arr  # noqa: E402


class Clip(object):
    def __init__(self, s, e, name="c", color=5):
        self.start_time, self.end_time, self.name, self.color = s, e, name, color


class Cue(object):
    def __init__(self, t, name):
        self.time, self.name = t, name


class ArrSong(FakeSong):
    def __init__(self):
        FakeSong.__init__(self)
        grp = FakeTrack("Group")
        grp.is_foldable = True
        t = FakeTrack("Bass")
        t.group_track = grp
        t.arrangement_clips = [Clip(0, 4.5, "A", 3)]
        self.tracks = [grp, t, FakeTrack("Aud", midi=False)]
        self.cue_points = [Cue(8, "Drop")]
        self.back_to_arranger = 1


class SnapshotTest(unittest.TestCase):
    def test_snapshot_shape(self):
        s = arr.build_snapshot(ArrSong())
        self.assertEqual([t["kind"] for t in s["tracks"]], ["group", "midi", "audio"])
        self.assertEqual(s["tracks"][1]["group"], 0)
        self.assertEqual(s["tracks"][1]["clips"], [[0.0, 4.5, "A", 3]])
        self.assertEqual(s["tracks"][0]["clips"], [])
        self.assertEqual(s["locators"], [{"time": 8.0, "name": "Drop"}])
        self.assertEqual(s["sig"], [4, 4])
        self.assertNotIn("t", s)

    def test_position_has_loop_and_punch(self):
        p = arr.build_position(ArrSong())
        self.assertTrue(p["bta"])
        self.assertEqual(p["loop_length"], 4.0)
        self.assertFalse(p["record"])
        self.assertEqual(set(p), {"time", "playing", "bta", "loop_on", "loop_start",
                                  "loop_length", "punch_in", "punch_out", "record"})

    def test_muted_and_frozen_stand_beside_the_old_keys(self):
        song = ArrSong()
        song.tracks[1].arrangement_clips = [Clip(0, 4), Clip(4, 8)]
        song.tracks[1].arrangement_clips[1].muted = True
        song.tracks[1].is_frozen = True
        t = arr.build_snapshot(song)["tracks"][1]
        self.assertEqual(t["clips"], [[0.0, 4.0, "c", 5], [4.0, 8.0, "c", 5]])
        self.assertEqual((t["muted"], t["frozen"]), ([1], True))
        self.assertEqual(arr.build_snapshot(song)["tracks"][0]["muted"], [])

    def test_a_broken_track_does_not_break_the_snapshot(self):
        song = ArrSong()
        song.tracks[1].arrangement_clips = None
        self.assertEqual(arr.build_snapshot(song)["tracks"][1]["clips"], [])


class FeedTest(unittest.TestCase):
    def test_rebuilds_about_once_a_second(self):
        calls = []
        feed = arr.Feed(clock=lambda: 0.0)
        song = ArrSong()
        orig = arr.build_snapshot
        arr.build_snapshot = lambda s: calls.append(1) or orig(s)
        try:
            for _ in range(arr.SNAPSHOT_EVERY_TICKS * 2 - 1):
                feed.snapshot(song)
        finally:
            arr.build_snapshot = orig
        self.assertEqual(len(calls), 2)

    def test_slow_build_waits_longer(self):
        times = iter([0.0, 0.5, 100.0, 100.0])
        feed = arr.Feed(clock=lambda: next(times))
        feed.snapshot(ArrSong())       # took 0.5 s -> wait 100 ticks
        self.assertEqual(feed._next - feed._tick, 100)


class EditTest(unittest.TestCase):
    """arrangement.edit through the hub, as a client sees it."""

    def setUp(self):
        self.song = LiveSong([LiveTrack("A").put(0, 8, "x")])
        self.sent = []
        self.now = 0.0
        self.hub = Hub(lambda: self.song, lambda c, t: self.sent.append(json.loads(t)), clock=lambda: self.now)

    def ask(self, **msg):
        self.sent = []
        self.hub.on_line("c", json.dumps(msg).encode())
        return self.sent[0]

    def events(self, topic):
        return [m["data"] for m in self.sent if m.get("topic") == topic]

    def test_edit_answers_and_tells(self):
        self.ask(id=1, cmd="subscribe", topics=["edit", "arrangement"])
        self.hub.tick()
        self.assertEqual(self.events("edit")[0]["state"], "none")
        out = self.ask(id=2, ns="arrangement", cmd="edit", op="move", clips=[[0, 0, 8]], by=4)
        self.assertEqual((out["ok"], out["data"]["clips"]), (True, [[0, 4.0, 12.0]]))
        self.hub.tick()
        self.assertEqual(self.events("edit")[0]["n"], 1)
        out = self.ask(id=3, ns="arrangement", cmd="edit", op="move", clips=[[0, 0, 8]], by=4)
        self.assertEqual((out["ok"], out["error"]), (False, "clip_changed"))

    def test_the_snapshot_is_new_after_an_edit(self):
        real, slow = arr.build_snapshot, []

        def build(song):          # a big Set: half a second for each
            self.now += 0.5
            slow.append(1)
            return real(song)
        arr.build_snapshot = build
        try:
            self.ask(id=1, cmd="subscribe", topics=["arrangement"])
            self.hub.tick()
            self.hub.tick()
            self.assertEqual(len(slow), 1)
            self.ask(id=2, ns="arrangement", cmd="edit", op="move", clips=[[0, 0, 8]], by=4)
            self.hub.tick()
            self.assertEqual(self.events("arrangement")[0]["tracks"][0]["clips"], [[4.0, 12.0, "x", 0]])
            for _ in range(20):
                self.hub.tick()
            self.assertEqual(len(slow), 2)
        finally:
            arr.build_snapshot = real

    def test_another_order_of_the_tracks_is_told_and_refused(self):
        self.song = LiveSong([LiveTrack("A").put(0, 8, "a"), LiveTrack("B").put(0, 8, "b")])
        self.ask(id=1, cmd="subscribe", topics=["arrangement"])
        self.hub.tick()
        order = self.events("arrangement")[0]["order"]
        self.assertEqual(self.ask(id=2, ns="arrangement", cmd="snapshot")["data"]["order"], order)
        edit = dict(ns="arrangement", cmd="edit", op="mute", clips=[[1, 0, 8]], on=True)
        self.assertTrue(self.ask(id=3, order=order, **edit)["ok"])
        self.song.tracks.reverse()
        self.assertEqual(self.ask(id=4, order=order, **edit)["error"], "clip_changed")
        self.assertFalse(self.song.tracks[1].arrangement_clips[0].muted)
        new = self.ask(id=5, ns="arrangement", cmd="snapshot")["data"]["order"]
        self.assertNotEqual(new, order)
        self.assertTrue(self.ask(id=6, order=new, **edit)["ok"])
        self.assertTrue(self.ask(id=7, **edit)["ok"])            # a client that does not say

    def test_nobody_sees_or_undoes_half_an_edit(self):
        self.song = LiveSong([LiveTrack("A")])
        for i in range(40):
            self.song.tracks[0].put(4 * i, 4 * i + 4)
        clips = [[0, 4 * i, 4 * i + 4] for i in range(40)]
        self.ask(id=1, cmd="subscribe", topics=["arrangement"])
        self.hub.tick()
        self.addCleanup(setattr, arrange_edit, "SLICE", arrange_edit.SLICE)
        arrange_edit.SLICE = 0        # one change in each tick
        self.ask(id=2, ns="arrangement", cmd="edit", op="move", clips=clips, by=200)
        codes, seen = [], []
        for _ in range(200):
            codes.append(self.ask(id=3, ns="transport", cmd="undo").get("error"))
            codes.append(self.ask(id=3, ns="transport", cmd="redo").get("error"))
            self.song.next_tick()
            self.hub.tick()
            seen += self.events("arrangement")
            if seen:
                break
        self.assertEqual(set(codes), {"busy"})
        self.assertEqual([c[:2] for c in seen[0]["tracks"][0]["clips"]], [[4.0 * i + 200, 4.0 * i + 204] for i in range(40)])
        self.assertTrue(self.ask(id=4, ns="transport", cmd="undo")["ok"])
        self.assertEqual(self.song.tracks[0].arrangement_clips[0].start_time, 0)

    def test_the_song_comes_at_once_after_undo_and_redo(self):
        self.song = LiveSong([LiveTrack("A").put(0, 8, "a")])
        self.ask(id=1, cmd="subscribe", topics=["arrangement"])
        self.ask(id=2, ns="arrangement", cmd="edit", op="move", clips=[[0, 0, 8]], by=4)
        self.song.next_tick()
        self.hub.tick()
        self.events("arrangement")
        for cmd, start in (("undo", 0), ("redo", 4)):
            self.assertTrue(self.ask(id=3, ns="transport", cmd=cmd)["ok"])
            self.hub.tick()
            self.assertEqual([e["tracks"][0]["clips"][0][0] for e in self.events("arrangement")], [start], cmd)

    def test_a_locator_needs_the_next_tick(self):
        out = self.ask(id=1, ns="arrangement", cmd="edit", op="locator", at=8, name="Drop")
        self.assertEqual(out["data"]["state"], "running")
        for _ in range(6):
            self.song.next_tick()
            self.hub.tick()
        self.assertEqual([(c.time, c.name) for c in self.song.cue_points], [(8.0, "Drop")])


class ArrangementCommandsTest(unittest.TestCase):
    def setUp(self):
        self.song = ArrSong()
        self.sent = []
        self.hub = Hub(lambda: self.song, lambda c, t: self.sent.append(json.loads(t)))

    def call(self, cmd, **kw):
        self.sent = []
        msg = {"id": 1, "ns": "arrangement", "cmd": cmd}
        msg.update(kw)
        self.hub.on_line("c", json.dumps(msg).encode())
        return self.sent[0]

    def test_snapshot_and_position_commands(self):
        d = self.call("snapshot")["data"]
        self.assertEqual(d["locators"][0]["name"], "Drop")
        self.assertIn("time", self.call("position")["data"])

    def test_toggles_and_bta(self):
        for cmd in ("loop_toggle", "punch_in_toggle", "punch_out_toggle", "bta"):
            self.assertTrue(self.call(cmd)["ok"])
        self.assertTrue(self.song.loop and self.song.punch_in and self.song.punch_out)
        self.assertEqual(self.song.back_to_arranger, 0)
        self.call("loop_toggle")
        self.assertFalse(self.song.loop)

    def test_select_clip_selects_track_and_detail_clip(self):
        class View(object):
            selected_track = None
            detail_clip = None
        self.song.view = View()
        self.assertTrue(self.call("select_clip", track=1, start=0.0)["ok"])
        self.assertIs(self.song.view.selected_track, self.song.tracks[1])
        self.assertIs(self.song.view.detail_clip, self.song.tracks[1].arrangement_clips[0])

    def test_select_clip_errors(self):
        class View(object):
            selected_track = None
            detail_clip = None
        self.song.view = View()
        self.assertFalse(self.call("select_clip", track=1, start=3.0)["ok"])    # no clip there
        self.assertFalse(self.call("select_clip", track=99, start=0.0)["ok"])   # bad track
        self.assertFalse(self.call("select_clip", track=1)["ok"])               # no start
        self.assertIsNone(self.song.view.detail_clip)

    def test_topics_stream_snapshot_and_position_when_subscribed(self):
        self.hub.on_line("c", b'{"cmd":"subscribe","topics":["arrangement","position"]}')
        self.sent = []
        self.hub.tick()
        topics = sorted(m["topic"] for m in self.sent if m.get("t") == "event")
        self.assertEqual(topics, ["arrangement", "position"])
        self.sent = []
        self.hub.tick()
        self.assertEqual([m for m in self.sent if m.get("t") == "event"], [])
        self.song.current_song_time = 7.0
        self.hub.tick()
        ev = [m for m in self.sent if m.get("t") == "event"]
        self.assertEqual([m["topic"] for m in ev], ["position"])
        self.assertEqual(ev[0]["data"]["time"], 7.0)


if __name__ == "__main__":
    unittest.main()
