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
        self.song.view.selected_track = self.audio    # on the Push

    def take(self, track=0):
        return self.ok("play", "take", track=track, input=PORT)

    def input(self, t):
        return (t.input_routing_type.display_name, t.input_routing_channel.display_name)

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
        self.assertTrue(self.bass.implicit_arm)
        self.assertFalse(self.bass.arm)                          # the user's
        self.assertEqual(self.bass.current_monitoring_state, 1)  # In: its clips would be silent
        self.assertEqual((d["track"], d["id"]), (0, self.bass._live_ptr))
        self.assertEqual(d["before"], {"type": "All Ins", "channel": "Ch. 1"})
        self.assertEqual(self.ok("play", "give"), {"given": True})
        self.assertEqual(self.input(self.bass), ("All Ins", "Ch. 1"))
        self.assertFalse(self.bass.implicit_arm)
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
        self.assertEqual((self.bass.implicit_arm, self.keys.implicit_arm), (False, True))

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
        self.assertEqual((self.input(self.bass)[0], self.bass.implicit_arm), ("All Ins", False))

    def test_what_the_user_picks_stays(self):
        self.take()
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.wait(6)
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")
        self.assertFalse(self.bass.implicit_arm)
        self.assertFalse(self.bass.data.get(play.MARK))

    def test_what_the_user_picks_stays_also_when_we_take_it_again(self):
        self.take()
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.assertEqual(self.take()["before"]["type"], "Computer Keyboard")
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")

    def test_undo_brings_our_input_back(self):
        """Live has the change of the input in its Undo, but not our mark."""
        self.pick(self.bass, "All Ins", "Ch. 1")
        self.take()
        self.ok("play", "give")
        self.pick(self.bass, PORT, "All Channels")
        self.song.can_redo = True
        self.wait(1)
        self.assertEqual(self.input(self.bass)[0], PORT)      # a change now would end Redo
        self.wait(10)
        self.assertEqual(self.input(self.bass), ("All Ins", "Ch. 1"))

    def test_undo_and_then_we_take_it_again(self):
        self.pick(self.bass, "All Ins", "Ch. 1")
        self.take()
        self.ok("play", "give")
        self.pick(self.bass, PORT, "All Channels")
        self.song.can_redo = True
        self.assertEqual(self.take()["before"], {"type": "All Ins", "channel": "Ch. 1"})
        self.wait(1)
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass), ("All Ins", "Ch. 1"))

    def test_our_input_and_nobody_knows_what_was_before(self):
        self.pick(self.bass, PORT, "All Channels")
        self.take()
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "All Ins")

    def test_the_user_picks_the_same_input_later(self):
        self.song.view.selected_track = self.keys
        self.take()
        self.ok("play", "give")
        self.pick(self.keys, play.FROM_PUSH, "All Channels")
        self.wait(12)
        self.assertEqual(self.input(self.keys)[0], play.FROM_PUSH)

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
        t.data = saved
        self.wait(6)
        self.assertEqual(self.input(t)[0], "All Ins")
        self.assertFalse(t.data.get(play.MARK))

    def test_our_port_is_gone(self):
        """The add-on was killed: Live has no name for the input then."""
        self.take()
        self.bass._in._type.display_name = ""
        del self.bass._in._options[PORT]
        self.wait(6)
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.assertFalse(self.bass.data.get(play.MARK))

    def test_the_old_input_is_not_there_any_more(self):
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.take()
        del self.bass._in._options["Computer Keyboard"]
        self.assertEqual(self.ok("play", "give"), {"given": True})
        self.assertEqual(self.input(self.bass)[0], "All Ins")  # what a new track has


class PushThreeTest(PlayCase):
    """The Push has a track of its own at the same time, the selected one."""

    def select(self, t):
        """As Ableton's script does it: also takes ours away."""
        self.song.view.selected_track = t
        for x in self.song.tracks:
            x.implicit_arm = x is t and x.has_midi_input

    def test_ours_comes_back_when_push_took_it(self):
        self.take()
        self.select(self.keys)
        self.wait(0.1)
        self.assertTrue(self.bass.implicit_arm and self.keys.implicit_arm)

    def test_its_track_does_not_hear_our_notes(self):
        self.select(self.keys)
        self.take()
        self.assertEqual(self.input(self.keys), ("FromPush", "All Channels"))
        self.assertEqual(self.ok("play", "take", track=0, input=PORT)["also"], [])
        self.ok("play", "give")
        self.assertEqual(self.input(self.keys), ("All Ins", "All Channels"))
        self.assertTrue(self.keys.implicit_arm)               # is Push's, not ours
        self.assertFalse(self.keys.data.get(play.MARK))

    def test_the_next_track_it_selects(self):
        third = Track("Third")
        self.song.tracks.append(third)
        self.pick(third, "All Ins", "Ch. 1")
        self.select(self.keys)
        self.take()
        self.select(third)
        self.wait(0.1)
        self.assertEqual((self.input(self.keys)[0], self.input(third)[0]), ("All Ins", "FromPush"))
        self.select(self.audio)
        self.wait(0.1)
        self.assertEqual(self.input(third), ("All Ins", "Ch. 1"))
        self.assertEqual(self.input(self.audio)[0], "Ext. In")

    def test_both_on_the_same_track(self):
        self.select(self.keys)
        self.take(0)
        self.select(self.bass)
        self.wait(0.1)
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), (PORT, "All Ins"))
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.assertTrue(self.bass.implicit_arm)               # Push still has it selected
        self.select(self.keys)
        self.take(0)
        self.take(1)                                          # the one that we kept apart
        self.assertEqual(self.input(self.keys)[0], PORT)
        self.ok("play", "give")
        self.assertEqual(self.input(self.keys)[0], "All Ins")

    def test_another_input_than_all_ins_stays(self):
        self.pick(self.keys, "Computer Keyboard", "All Channels")
        self.select(self.keys)
        self.take()
        self.wait(1)
        self.assertEqual(self.input(self.keys)[0], "Computer Keyboard")
        self.assertEqual(self.keys.data, {})

    def test_what_the_user_picks_there_stays(self):
        self.select(self.keys)
        self.take()
        self.pick(self.keys, "All Ins", "Ch. 1")
        for _ in range(8):
            self.wait(1)
            self.take()
        self.assertEqual(self.input(self.keys), ("All Ins", "Ch. 1"))
        self.ok("play", "give")
        self.assertEqual(self.input(self.keys), ("All Ins", "Ch. 1"))

    def test_not_kept_apart_when_told(self):
        self.select(self.keys)
        d = self.ok("play", "take", track=0, input=PORT, apart=False)
        self.assertEqual(self.input(self.keys)[0], "All Ins")
        self.assertEqual(d["also"], [1])

    def test_a_live_without_that_port(self):
        del self.keys._in._options["FromPush"]
        self.select(self.keys)
        self.assertEqual(self.take()["also"], [1])
        self.wait(1)
        self.assertEqual(self.input(self.keys)[0], "All Ins")

    def test_nobody_renews_and_the_kept_track_comes_back_too(self):
        self.select(self.keys)
        self.take()
        self.wait(6)
        self.assertEqual(self.input(self.keys)[0], "All Ins")
        self.assertEqual(self.keys.data.get(play.MARK), None)


class AlsoTest(PlayCase):
    def test_who_else_hears_it(self):
        self.assertEqual(self.take()["also"], [])
        for how in ("arm", "implicit_arm"):
            setattr(self.keys, how, True)
            self.assertEqual(self.take()["also"], [1], how)
            setattr(self.keys, how, False)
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
