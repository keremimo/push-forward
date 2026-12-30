import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Chain, Device, LomSong, Track  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402
from PushHack.ns import play  # noqa: E402

PORT = "Push 2 Out"


class PlayCase(Base):
    def setUp(self):
        super().setUp()
        self.now = 100.0
        self.addCleanup(setattr, play, "clock", play.clock)
        play.clock = lambda: self.now
        self.bass, self.keys, self.audio = self.song.tracks

    def take(self, track=0):
        return self.ok("play", "take", track=track, input=PORT)

    def input(self, t):
        return (t.input_routing_type.display_name, t.input_routing_channel.display_name)

    def how(self, t):
        """in: pads sound, clips do not. arm: both. auto: as a new track."""
        return {(False, 0): "in", (True, 1): "arm", (False, 1): "auto"}[(t.arm, t.current_monitoring_state)]

    def wait(self, seconds):
        """As Live does it: a tick each 100 ms."""
        for _ in range(int(round(seconds * 10))):
            self.now += 0.1
            self.hub.tick()

    def pick(self, t, kind, channel):
        t.input_routing_type = next(x for x in t.available_input_routing_types if x.display_name == kind)
        t.input_routing_channel = next(x for x in t.available_input_routing_channels if x.display_name == channel)


class TakeTest(PlayCase):
    def test_a_track_plays_what_the_port_sends_and_gets_all_back(self):
        self.pick(self.bass, "All Ins", "Ch. 1")
        d = self.take()
        self.assertEqual(self.input(self.bass), (PORT, "All Channels"))
        self.assertEqual(self.how(self.bass), "in")
        self.assertEqual((d["track"], d["id"]), (0, self.bass._live_ptr))
        self.assertEqual(d["before"], {"type": "All Ins", "channel": "Ch. 1"})
        self.assertEqual(self.ok("play", "give"), {"given": True})
        self.assertEqual(self.input(self.bass), ("All Ins", "Ch. 1"))
        self.assertEqual(self.how(self.bass), "auto")
        self.assertEqual(self.ok("play", "give"), {"given": False})

    def test_again_keeps_the_first_input(self):
        self.take()
        self.wait(2)
        self.assertEqual(self.take()["before"]["type"], "All Ins")
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "All Ins")

    def test_the_next_track_gives_back_the_last(self):
        self.take(0)
        self.take(1)
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), ("All Ins", PORT))
        self.assertEqual((self.how(self.bass), self.how(self.keys)), ("auto", "in"))

    def test_arm_and_monitor_of_the_user_come_back(self):
        self.bass.arm, self.bass.current_monitoring_state = True, 2
        self.take()
        self.assertEqual(self.how(self.bass), "in")
        self.ok("play", "give")
        self.assertEqual((self.bass.arm, self.bass.current_monitoring_state), (True, 2))

    def test_refused_and_nothing_changed(self):
        self.take(1)
        self.fails("play", "take", "wrong_track_kind", track=2, input=PORT)
        self.fails("play", "take", "wrong_track_kind", track="master", input=PORT)
        self.fails("play", "take", "bad_track", track=9, input=PORT)
        self.fails("play", "take", "bad_routing", track=0, input="No Such Port")
        self.fails("play", "take", "bad_arg", track=0)
        self.bass.is_frozen = True
        self.fails("play", "take", "track_frozen", track=0, input=PORT)
        self.assertEqual((self.input(self.bass)[0], self.bass.data), ("All Ins", {}))
        self.assertEqual(self.input(self.keys)[0], PORT)      # still plays the one before


class GiveBackTest(PlayCase):
    def test_nobody_renews(self):
        self.take()
        self.wait(4)
        self.assertEqual(self.input(self.bass)[0], PORT)
        self.wait(2)
        self.assertEqual((self.input(self.bass)[0], self.how(self.bass)), ("All Ins", "auto"))

    def test_what_the_user_picks_stays(self):
        self.take()
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.wait(6)
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")
        self.assertEqual(self.how(self.bass), "auto")
        self.assertFalse(self.bass.data.get(play.MARK))

    def test_what_the_user_picks_stays_also_when_we_take_it_again(self):
        self.take()
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.assertEqual(self.take()["before"]["type"], "Computer Keyboard")
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")

    def test_the_track_is_gone(self):
        self.take()
        del self.song.tracks[0]
        logs = []
        self.hub.registry.log = logs.append
        self.hub._log = logs.append
        self.wait(8)
        self.assertEqual(logs, [])
        self.assertEqual(self.ok("play", "give"), {"given": False})

    def test_another_set_is_open(self):
        self.take()
        self.song = LomSong()
        self.wait(8)
        self.assertEqual([self.input(t)[0] for t in self.song.tracks], ["All Ins", "All Ins", "Ext. In"])

    def test_a_set_that_was_saved_while_we_played(self):
        self.take()
        saved = dict(self.bass.data)
        self.song = LomSong()                                 # opened later: only what Live saves is there
        t = self.song.tracks[1]
        self.pick(t, PORT, "All Channels")
        t.current_monitoring_state = 0
        t.data = saved
        self.wait(6)
        self.assertEqual((self.input(t)[0], self.how(t)), ("All Ins", "auto"))
        self.assertFalse(t.data.get(play.MARK))

    def test_the_old_input_is_not_there_any_more(self):
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.take()
        del self.bass._in._options["Computer Keyboard"]
        self.assertEqual(self.ok("play", "give"), {"given": True})
        self.assertEqual(self.input(self.bass)[0], "All Ins")  # what a new track has


class ClipTest(PlayCase):
    """A clip runs on the own track: it must sound with the pads, and record."""

    def run_clip(self, t, on=True):
        self.song.is_playing = on
        t.playing_slot_index = 0 if on else -2

    def test_arm_while_a_clip_runs(self):
        self.take()
        self.run_clip(self.bass)
        self.wait(0.1)
        self.assertEqual(self.how(self.bass), "arm")
        self.run_clip(self.bass, False)
        self.wait(0.5)
        self.assertEqual(self.how(self.bass), "arm")          # no change for a short gap
        self.wait(1)
        self.assertEqual(self.how(self.bass), "in")

    def test_a_clip_that_waits_for_its_start(self):
        self.take()
        self.song.is_playing, self.bass.fired_slot_index = True, 2
        self.wait(0.1)
        self.assertEqual(self.how(self.bass), "arm")

    def test_a_clip_that_waits_while_live_stands_still(self):
        self.take()
        self.bass.playing_slot_index = 0
        self.wait(0.1)
        self.assertEqual(self.how(self.bass), "in")

    def test_the_arrangement(self):
        self.bass.arrangement_clips = [object()]
        self.song.is_playing = True
        self.take()
        self.wait(0.1)
        self.assertEqual(self.how(self.bass), "arm")
        self.bass.playing_slot_index = -2                     # stopped by hand
        self.wait(2)
        self.assertEqual(self.how(self.bass), "in")

    def test_the_push_3_keeps_its_track(self):
        self.song.view.selected_track = self.keys
        self.take()
        self.wait(0.1)
        self.assertFalse(self.keys.implicit_arm)              # its own script does that
        self.run_clip(self.bass)
        self.wait(0.2)
        self.assertTrue(self.keys.implicit_arm)
        self.keys.implicit_arm = False                        # as Push does when a track is armed
        self.wait(0.1)
        self.assertTrue(self.keys.implicit_arm)
        for t in (self.audio, self.song.master_track, self.bass):
            self.song.view.selected_track = t
            self.wait(0.1)
            self.assertFalse(getattr(t, "implicit_arm", False))

    def test_a_track_that_the_user_armed_counts_more(self):
        third = Track("Third")
        self.song.tracks.append(third)
        third.arm = True
        self.song.view.selected_track = self.keys
        self.take()
        self.run_clip(self.bass)
        self.wait(0.2)
        self.assertFalse(self.keys.implicit_arm)

    def test_given_back_while_a_clip_runs(self):
        self.take()
        self.run_clip(self.bass)
        self.wait(0.1)
        self.ok("play", "give")
        self.assertEqual(self.how(self.bass), "auto")


class AlsoTest(PlayCase):
    def test_who_else_hears_it(self):
        self.assertEqual(self.take()["also"], [])
        self.keys.arm = True
        self.assertEqual(self.take()["also"], [1])
        self.keys.arm = False
        self.keys.implicit_arm = True                         # hears only its own control surface
        self.assertEqual(self.take()["also"], [])
        self.keys.current_monitoring_state = 0
        self.assertEqual(self.take()["also"], [1])
        self.pick(self.keys, "Computer Keyboard", "All Channels")
        self.assertEqual(self.take()["also"], [])


class IdTest(PlayCase):
    def test_a_track_by_its_number_after_it_moved(self):
        n = self.ok("track", "list")["tracks"][0]["id"]
        self.song.tracks.insert(0, Track("New"))
        self.assertEqual(self.ok("track", "get", track="id:%d" % n)["name"], "Bass")
        for wrong in ("id:1", "id:", "id:x"):
            self.fails("track", "get", "bad_track", track=wrong)

    def test_returns_and_the_master_by_number_too(self):
        d = self.ok("track", "list")
        self.assertEqual(self.ok("track", "get", track="id:%d" % d["returns"][0]["id"])["name"], "A Reverb")

    def test_a_device_in_a_rack_by_its_number(self):
        inner = Device("Reverb")
        self.keys.devices = [Device("Rack", chains=[Chain("c", [Device("EQ"), inner])])]
        n = self.ok("device", "list", track=1, path=[0], chain=0)["devices"][1]["id"]
        self.assertEqual(n, inner._live_ptr)
        self.keys.devices.insert(0, Device("Arp"))
        self.ok("device", "set_param", device_id=n, index=1, value=0.9)
        self.assertEqual(inner.parameters[1].value, 0.9)
        self.fails("device", "set_param", "bad_device", device_id=5, index=1, value=0.9)

    def test_a_live_without_numbers(self):
        for t in self.song.tracks:
            del t._live_ptr
        self.assertNotIn("id", self.ok("track", "list")["tracks"][0])
        self.assertIsNone(self.take()["id"])
        self.assertEqual(self.take()["before"]["type"], "All Ins")


if __name__ == "__main__":
    unittest.main()
