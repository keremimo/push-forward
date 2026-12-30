"""The track of play.take records, and somebody uses the Push meanwhile. Here Push's own script runs too."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Clip, LomSong, Track  # noqa: E402
from test_play import PORT, PlayCase  # noqa: E402
from PushHack.ns import hold  # noqa: E402


class HoldTest(PlayCase):
    def setUp(self):
        super().setUp()
        self.other = Track("Other")
        self.song.tracks.insert(2, self.other)
        self.song.push = True
        self.song.view.selected_track = self.keys
        self.take(0)
        self.wait(0.1)

    def play(self, seconds):
        for _ in range(int(round(seconds * 10))):
            self.take(0)
            self.wait(0.1)

    def fired(self, i=0):
        """An empty slot waits for the next bar, or for the count-in."""
        self.bass.clip_slots[i].is_triggered = True
        self.bass.fired_slot_index = i

    def records(self, i=0):
        slot = self.bass.clip_slots[i]
        self.bass.fired_slot_index, slot.is_triggered, slot.clip = -1, False, Clip("take")
        self.bass.playing_slot_index = i
        slot.clip.is_recording = slot.clip.is_playing = self.song._recording = True
        return slot.clip

    def ends(self, clip):
        clip.is_recording = clip.is_overdubbing = self.song._recording = False

    def select(self, t):
        self.song.view.selected_track = t

    def marked(self):
        return [t.name for t in self.song.tracks if t.get_data(hold.MARK, None)]

    def test_it_goes_on_when_the_push_selects_other_tracks(self):
        self.fired()
        self.play(0.1)
        self.assertTrue(self.bass.arm)
        clip = self.records()
        for t in (self.other, self.keys, self.audio, self.bass, self.other):
            self.select(t)
            self.assertTrue(clip.is_recording, t.name)
            self.play(0.2)
            self.assertEqual([x.name for x in self.song.tracks if x.implicit_arm],
                             ["Bass"] + ([t.name] if t in (self.keys, self.other) else []))
        self.ends(clip)
        self.play(1)
        self.assertEqual((self.bass.arm, self.bass.implicit_arm, self.other.implicit_arm, self.marked()),
                         (False, True, True, []))

    def test_no_moment_without_a_sound_when_the_arm_goes_off(self):
        clip = self.records()
        self.play(0.2)
        self.ends(clip)
        for _ in range(10):
            self.play(0.1)
            self.assertTrue(self.bass.implicit_arm and self.keys.implicit_arm)
        self.assertFalse(self.bass.arm)

    def test_armed_before_live_starts_it(self):
        self.ok("session", "record", track=0, scene=0)
        self.assertTrue(self.bass.arm and self.keys.implicit_arm)
        self.fired()
        self.select(self.other)
        self.assertTrue(self.bass.clip_slots[0].is_triggered)
        self.play(5)                                 # the count-in
        self.assertTrue(self.bass.arm)

    def test_live_says_nothing_for_a_moment(self):
        self.fired()
        self.play(0.1)
        self.bass.fired_slot_index = -1
        self.bass.clip_slots[0].is_triggered = False
        for _ in range(3):
            self.play(0.1)
            self.assertTrue(self.bass.arm)

    def test_only_the_slot_says_that_it_waits(self):
        self.ok("session", "record", track=0, scene=0)
        self.bass.clip_slots[0].is_triggered = True
        self.play(3)
        self.assertTrue(self.bass.arm)

    def test_overdub_right_behind_the_recording(self):
        self.ok("session", "record", track=0, scene=0)
        clip = self.records()
        self.play(0.3)
        self.ends(clip)
        self.ok("session", "record", track=0, scene=0)
        self.play(2)
        self.assertTrue(clip.is_overdubbing and self.bass.arm)
        self.ok("session", "record", track=0, scene=0)
        self.play(1)
        self.assertFalse(self.bass.arm)

    def test_live_did_not_start_it(self):
        self.ok("session", "record", track=0, scene=0)
        self.play(1)
        self.assertFalse(self.bass.arm)

    def test_a_clip_that_starts_needs_no_arm(self):
        self.bass.clip_slots[0].clip = Clip("old")
        self.fired()
        self.play(0.3)
        self.assertFalse(self.bass.arm)

    def test_only_the_track_that_is_played(self):
        self.ok("session", "record", track=1, scene=0)
        self.keys.fired_slot_index = 0
        self.play(0.3)
        self.assertFalse(self.keys.arm)

    def test_the_arm_of_the_user_stays(self):
        self.bass.arm = True
        clip = self.records()
        self.play(0.3)
        self.assertEqual((self.keys.implicit_arm, self.marked()), (False, []))       # Push's own rule
        self.ends(clip)
        self.play(1)
        self.assertTrue(self.bass.arm)

    def test_the_user_takes_the_arm_off(self):
        for by in (lambda: setattr(self.bass, "arm", False), lambda: self.ok("track", "set", track=0, arm=False)):
            clip = self.records()
            self.play(0.3)
            self.assertTrue(self.bass.arm)
            by()
            clip.is_recording = True                 # as if Live went on
            self.play(1)
            self.assertFalse(self.bass.arm)
            self.ends(clip)
            self.play(1)
            self.bass.clip_slots[0].clip = None
        self.ok("session", "record", track=0, scene=1)
        self.assertTrue(self.bass.arm)               # the next recording

    def test_the_user_arms_it_from_an_add_on(self):
        clip = self.records()
        self.play(0.3)
        self.ok("track", "set", track=0, arm=True)
        self.ends(clip)
        self.play(1)
        self.assertEqual((self.bass.arm, self.marked()), (True, []))

    def test_the_user_takes_it_off_and_arms_again(self):
        clip = self.records()
        self.play(0.3)
        self.bass.arm = False
        self.play(0.1)
        self.bass.arm = True
        self.ends(clip)
        self.play(1)
        self.assertTrue(self.bass.arm)

    def test_the_push_goes_from_our_track_to_another(self):
        self.select(self.bass)
        self.records()
        self.play(0.3)
        self.song.push = False
        self.select(self.other)
        self.play(0.1)
        self.assertTrue(self.bass.implicit_arm and self.other.implicit_arm)

    def test_the_user_has_another_track_armed(self):
        self.other.arm = True
        clip = self.records()
        self.play(0.3)
        self.assertEqual((self.keys.implicit_arm, self.bass.arm), (False, True))
        self.other.arm = False
        self.play(0.1)
        self.assertTrue(self.keys.implicit_arm)
        self.other.arm = True                        # Push's script does not run each time
        self.keys._implicit_arm = True
        self.play(0.1)
        self.assertEqual((self.keys.implicit_arm, self.other.arm, clip.is_recording), (False, True, True))

    def test_the_last_track_of_the_push_is_let_go(self):
        self.records()
        self.play(0.3)
        self.song.push = False
        self.select(self.other)
        self.play(0.1)
        self.assertEqual((self.keys.implicit_arm, self.other.implicit_arm), (False, True))

    def test_the_add_on_is_killed(self):
        clip = self.records()
        self.play(0.3)
        self.wait(8)
        self.select(self.other)
        self.assertEqual((clip.is_recording, self.bass.arm, self.input(self.bass)[0]), (True, True, "All Ins"))
        self.wait(1)
        self.assertTrue(clip.is_recording and self.other.implicit_arm)
        self.ends(clip)
        self.wait(1)
        self.assertEqual((self.bass.arm, self.bass.implicit_arm, self.other.implicit_arm), (False, False, True))

    def test_give_and_another_track_in_the_middle(self):
        for go in (lambda: self.ok("play", "give"), lambda: self.take(2)):
            self.take(0)
            clip = self.records()                    # no tick between
            go()
            self.assertTrue(clip.is_recording and self.bass.arm and self.keys.implicit_arm)
            self.wait(1)
            self.assertTrue(clip.is_recording)
            self.ends(clip)
            self.wait(1)
            self.assertFalse(self.bass.arm)

    def test_after_give_a_new_recording_is_not_ours(self):
        self.ok("play", "give")
        self.fired()
        self.wait(0.3)
        self.assertFalse(self.bass.arm)

    def test_the_track_is_deleted(self):
        self.records()
        self.play(0.3)
        self.bass._live_ptr = 0
        self.bass.clip_slots = None                  # Live gives an error for all of it
        self.song.tracks.remove(self.bass)
        logs = []
        self.hub._log = logs.append
        self.wait(1)
        self.assertEqual(logs, [])
        self.assertEqual((self.keys.implicit_arm, self.marked()), (True, []))

    def test_another_set(self):
        clip = self.records()
        self.play(0.3)
        old, self.song = self.song, LomSong()
        a, b, _ = self.song.tracks
        self.song.push = True
        a.arm = b.arm = True                         # saved while a recorded. b is the user's
        a.set_data(hold.MARK, True)
        clip.is_recording = False
        self.wait(6)
        self.assertEqual((a.arm, b.arm, self.marked(), old.tracks[0].arm), (False, True, [], True))

    def test_overdub(self):
        clip = self.bass.clip_slots[0].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 0
        self.ok("session", "record", track=0, scene=0)
        self.assertTrue(clip.is_overdubbing and self.bass.arm and self.keys.implicit_arm)
        self.select(self.other)
        self.play(1)
        self.assertTrue(clip.is_overdubbing and self.bass.arm)
        self.assertEqual([t.name for t in self.song.tracks if t is not self.bass and any(s.has_clip for s in t.clip_slots)], [])
        self.ok("session", "record", track=0, scene=0)
        self.play(1)
        self.assertEqual((clip.is_overdubbing, self.bass.arm), (False, False))

    def test_overdub_that_somebody_else_started(self):
        clip = self.bass.clip_slots[0].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 0
        self.song.session_record = True
        self.play(0.5)
        self.assertEqual((clip.is_overdubbing, self.bass.arm), (True, False))


if __name__ == "__main__":
    unittest.main()
