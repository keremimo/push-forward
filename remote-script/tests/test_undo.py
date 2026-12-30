import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Clip, Device, LomSong, Slot, did, steps, with_live  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402
from PushHack.ns import undo  # noqa: E402


class UndoCase(Base):
    def setUp(self):
        super().setUp()
        self.now = 100.0
        self.addCleanup(setattr, undo, "clock", undo.clock)
        undo.clock = lambda: self.now
        self.live = with_live(self)
        self.synth = Device("Synth")
        self.song.tracks[0].devices = [self.synth]
        self.song.tracks[0].clip_slots[0] = Slot(Clip("A"))
        did("before")             # somebody's change, made just before ours

    def wait(self, seconds):
        for _ in range(int(round(seconds * 10))):
            self.now += 0.1
            self.hub.tick()

    def knob(self, value, index=1, **more):
        self.ok("device", "set_param", track=0, device=0, index=index, value=value, **dict({"turn": True}, **more))


class TurnTest(UndoCase):
    def test_all_of_a_turn_is_one_step_of_its_own(self):
        for i in range(5):
            self.knob(0.1 * i)
            self.wait(0.3)
        self.wait(1.5)
        did("after")
        self.assertEqual([len(x) for x in steps()], [1, 5, 1])

    def test_a_second_turn_is_a_second_step(self):
        self.knob(0.1)
        self.wait(1.2)
        self.knob(0.2)
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])

    def test_two_knobs_at_once_are_one_step(self):
        for i in range(4):
            self.knob(0.1 * i)
            self.now += 0.03
            self.knob(1 + i % 2, index=2)
            self.now += 0.03
        self.assertEqual([len(x) for x in steps()], [1, 8])

    def test_another_knob_a_moment_later_is_another_step(self):
        self.knob(0.1)
        self.wait(0.4)
        self.knob(2, index=2)
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])

    def test_volume_pan_and_send_turn_too(self):
        for v in (0.1, 0.2):
            self.ok("track", "set", track=0, volume=v, turn=True)
        self.wait(0.4)
        for v in (0.1, 0.2):
            self.ok("track", "set", track=1, volume=v, turn=True)
        self.wait(0.4)
        self.ok("track", "set", track=1, send={"index": 0, "value": 0.3}, turn=True)
        self.wait(0.4)
        self.ok("track", "set", track=1, send={"index": 1, "value": 0.3}, turn=True)
        self.assertEqual([len(x) for x in steps()], [1, 2, 2, 1, 1])

    def test_an_edit_ends_the_turn(self):
        self.knob(0.1)
        self.ok("session", "delete_clip", track=0, scene=0)
        self.knob(0.2)
        self.assertEqual([len(x) for x in steps()], [1, 1, 1, 1])

    def test_undo_end(self):
        self.knob(0.1)
        self.wait(0.1)
        self.ok("undo", "end")
        self.wait(0.1)
        did("after")
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])
        self.ok("undo", "end")    # none is open: nothing happens
        self.wait(0.2)
        did("after")
        self.assertEqual([len(x) for x in steps()], [1, 1, 2])

    def test_reads_and_the_lease_do_not_end_it(self):
        self.knob(0.1)
        self.ok("track", "list")
        self.ok("play", "take", track=0, input="Push 2 Out")
        self.ok("session", "fire_clip", track=0, scene=0)
        self.knob(0.2)
        self.assertEqual([len(x) for x in steps()], [1, 2])

    def test_a_client_that_goes_leaves_nothing_open(self):
        self.knob(0.1)
        self.hub.drop_client("c")
        self.wait(1.5)
        did("after")
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])

    def test_another_set_is_not_touched(self):
        self.knob(0.1)
        self.song = LomSong()     # LOG is empty again
        did("x")
        self.wait(1.5)
        did("y")
        self.assertEqual([len(x) for x in steps()], [2])

    def test_without_turn_all_stays_as_it_was(self):
        for v in (0.1, 0.2):
            self.ok("device", "set_param", track=0, device=0, index=1, value=v)
            self.ok("track", "set", track=0, volume=v)
        self.assertEqual([len(x) for x in steps()], [5])

    def test_after_undo_the_next_value_is_a_new_step(self):
        self.knob(0.1)
        self.song.can_undo = True
        self.ok("transport", "undo")
        self.knob(0.2)
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])


class EditTest(UndoCase):
    def test_each_edit_is_a_step(self):
        # joined with what was before it, Undo of a deleted new recording ends Live
        self.ok("session", "delete_clip", track=0, scene=0)
        self.ok("session", "create_clip", track=0, scene=0)
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 62, "start": 0}])
        self.ok("session", "duplicate_scene", scene=0)
        self.ok("device", "delete", track=0, device=0)
        self.assertEqual([len(x) for x in steps()], [1] * 7)

    def test_a_dragged_clip_setting_is_one_step(self):
        for v in (3.0, 2.5, 2.0):
            self.ok("clip", "set", track=0, scene=0, loop_end=v)
            self.wait(0.2)
        self.wait(1.2)
        self.ok("clip", "set", track=0, scene=0, loop_end=1.0)
        self.assertEqual([len(x) for x in steps()], [1, 3, 1])

    def test_no_new_step_inside_an_edit_of_the_arrangement(self):
        self.hub.registry.busy = lambda: True
        self.knob(0.1)
        self.assertEqual([len(x) for x in steps()], [2])


if __name__ == "__main__":
    unittest.main()
