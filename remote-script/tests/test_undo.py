import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import LOG, Clip, Device, LomSong, Slot, did, steps, with_live  # noqa: E402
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

    def test_values_without_turn_leave_a_turn_open(self):
        """Another add-on moves something of its own at the same time."""
        for i in range(5):
            self.knob(0.1 * i)
            self.client = "other"
            self.ok("device", "set_param", track=0, device=0, index=2, value=i % 3)
            self.ok("track", "set", track=1, volume=0.1 * i, pan=0.0)
            self.ok("track", "set", track=1, send={"index": 0, "value": 0.2})
            self.client = "c"
            self.now += 0.1
        self.assertEqual([len(x) for x in steps()], [1, 25])

    def test_a_change_with_no_list_of_its_own_ends_a_turn(self):
        self.knob(0.1)
        self.ok("track", "set", track=1, name="New", volume=0.2)
        self.now += 0.1
        self.knob(0.2)
        self.assertEqual([len(x) for x in steps()], [1, 1, 1, 1])

    def test_the_end_is_not_parted_in_the_tick_of_the_last_value(self):
        self.knob(0.1)
        self.ok("undo", "end")
        parted = LOG.count("|")
        self.now += 0.005
        self.hub.tick()
        self.assertEqual(LOG.count("|"), parted)       # Live would make a step of the last value alone
        self.now += 0.1
        self.hub.tick()
        self.assertEqual(LOG.count("|"), parted + 1)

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
        self.wait(0.3)
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.wait(0.3)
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

    def rewrite(self, **k):
        where = dict({"track": 0, "scene": 0}, **k)
        self.ok("clip", "remove_notes", **where)
        self.now += 0.05
        self.ok("clip", "add_notes", notes=[{"pitch": 60, "start": 0}], **where)

    def test_an_add_on_that_writes_a_pattern_again(self):
        """The add-ons of 0.6.4 do it in two commands. After one Undo the clip is not empty."""
        clip = self.song.tracks[0].clip_slots[0].clip
        self.rewrite()
        self.now += 0.05
        self.ok("clip", "set", clip_id=clip._live_ptr, loop_end=2.0)
        self.now += 0.05
        self.ok("clip", "edit_notes", clip_id=clip._live_ptr, add=[{"pitch": 62, "start": 1}])
        self.assertEqual([len(x) for x in steps()], [1, 4])
        self.now += 0.3
        self.rewrite()
        self.assertEqual([len(x) for x in steps()], [1, 4, 2])

    def test_undo_end_parts_two_edits_of_a_moment(self):
        self.ok("clip", "remove_notes", track=0, scene=0)
        self.ok("undo", "end")
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.assertEqual([len(x) for x in steps()], [1, 1, 1])

    def test_a_new_clip_and_its_notes(self):
        self.ok("session", "delete_clip", track=0, scene=0)
        self.ok("session", "create_clip", track=0, scene=0)
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.ok("session", "delete_clip", track=0, scene=0)
        self.assertEqual([len(x) for x in steps()], [1, 1, 2, 1])

    def test_only_one_client_and_one_clip_join(self):
        self.song.tracks[1].clip_slots[0] = Slot(Clip("B"))
        self.rewrite()
        self.rewrite(track=1)
        self.client = "other"
        self.rewrite(track=1)
        self.assertEqual([len(x) for x in steps()], [1, 2, 2, 2])

    def test_what_comes_between_parts_them(self):
        self.ok("clip", "remove_notes", track=0, scene=0)
        self.ok("clip", "transpose", track=0, scene=0, by=1)
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.ok("transport", "undo")
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.assertEqual([len(x) for x in steps()], [1, 1, 1, 1])

    def test_nothing_joins_a_recording(self):
        """Joined, and the clip is deleted: the Undo ends Live."""
        clip = self.song.tracks[0].clip_slots[0].clip
        self.ok("clip", "remove_notes", track=0, scene=0)
        clip.is_recording = True
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        clip.is_recording = False
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.song.session_record = True
        self.ok("clip", "add_notes", track=0, scene=0, notes=[{"pitch": 60, "start": 0}])
        self.assertEqual([len(x) for x in steps()], [1, 1, 1, 1, 1])

    def test_the_end_of_a_recording_is_no_step(self):
        """Its start is one. The end belongs to it: else one more press of Undo that does nothing."""
        self.song.tracks[0].arm = True
        self.ok("session", "record", track=0, scene=1)
        for overdubs in (False, True):
            clip = self.song.tracks[0].clip_slots[0].clip
            clip.is_recording, clip.is_overdubbing = True, overdubs
            did("notes")
            self.ok("session", "record", track=0, scene=0)
            did("the rest")
            self.assertEqual([x for x in steps() if "notes" in x][-1][-2:], ["notes", "the rest"])

    def test_but_a_turn_ends_there(self):
        clip = self.song.tracks[0].clip_slots[0].clip
        clip.is_recording = True
        self.knob(0.5)
        self.ok("session", "record", track=0, scene=0)
        did("the rest")
        self.assertEqual(steps()[-1], ["the rest"])

    def test_new_tracks_and_routing_are_steps_too(self):
        self.ok("track", "ensure", kind="midi", name="Z")
        self.ok("track", "set_routing", track=0, input_type="No Input")
        did("x")
        self.ok("listen", "on", port="Main")
        self.assertEqual((steps()[:3], LOG.count("|")), ([["before"], ["create_track"], ["x"]], 3))

    def test_no_new_step_inside_an_edit_of_the_arrangement(self):
        self.hub.registry.busy = lambda: True
        self.knob(0.1)
        self.assertEqual([len(x) for x in steps()], [2])


if __name__ == "__main__":
    unittest.main()
