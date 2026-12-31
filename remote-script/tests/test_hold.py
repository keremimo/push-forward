"""The track of play.take records, and somebody uses the Push meanwhile. Here Push's own script runs too."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Clip, LomSong, Track  # noqa: E402
from test_play import PORT, PlayCase  # noqa: E402
from PushHack.ns import hold  # noqa: E402


class HoldCase(PlayCase):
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

    def hears(self):
        return [t.name for t in self.song.tracks if t.arm or t.implicit_arm]

    def push_records(self):
        slot = self.keys.clip_slots[1]
        slot.clip = Clip("theirs")
        slot.clip.is_recording = slot.clip.is_playing = True
        self.keys.playing_slot_index = 1
        return slot.clip


class HoldTest(HoldCase):
    def test_a_track_of_the_push_that_cannot_be_armed(self):
        class Frozen(Track):
            arm = property(lambda self: False, lambda self, v: self.refuse(v))

            def refuse(self, v):
                if v:
                    raise RuntimeError("cannot be armed")

        for says_so in (True, False):
            t = Frozen("Frozen")
            t.can_be_armed = not says_so
            self.song.tracks.append(t)
            self.select(t)
            self.play(0.1)
            self.ok("session", "record", track=0, scene=0)
            self.assertTrue(self.bass.arm)
            self.play(1)

    def test_the_user_arms_the_track_of_the_push_again(self):
        clip = self.records()
        self.play(0.3)
        self.assertTrue(self.keys.arm)
        self.keys.arm = False
        self.play(0.3)
        self.keys.arm = True
        self.play(0.3)
        self.ends(clip)
        self.play(1)
        self.assertTrue(self.keys.arm)

    def test_a_recording_on_the_push_goes_on_when_ours_begins_and_ends(self):
        theirs = self.push_records()
        self.ok("session", "record", track=0, scene=0)
        self.play(0.3)
        ours = self.records()
        self.play(1)
        self.assertTrue(theirs.is_recording and ours.is_recording)
        self.ends(ours)
        self.play(1)
        self.assertEqual((theirs.is_recording, self.bass.arm, self.keys.arm, self.marked()), (True, False, False, []))
        self.assertEqual(self.hears(), ["Bass", "Keys"])

    def test_the_same_when_somebody_else_began_ours(self):
        theirs, ours = self.push_records(), self.records()
        self.play(1)
        self.assertTrue(theirs.is_recording and ours.is_recording)

    def test_note_on_the_push_does_not_end_it(self):
        clip = self.records()
        self.play(0.3)
        self.song.push_note()
        self.play(0.3)
        self.assertTrue(clip.is_recording and self.bass.arm)
        self.select(self.other)
        self.play(0.1)
        self.song.push_note()
        self.play(0.3)
        self.assertTrue(clip.is_recording and self.bass.arm)
        self.assertEqual(self.hears(), ["Bass", "Other"])

    def test_a_track_button_of_the_push_ends_it_and_nothing_is_left(self):
        clip = self.records()                        # Live's rule for the mode of notes. We cannot help it
        self.play(0.3)
        self.song.push_track(self.other)
        self.play(1)
        self.assertEqual((clip.is_recording, [t.arm for t in self.song.tracks], self.marked()), (False, [False] * 4, []))
        self.assertEqual(self.hears(), ["Bass", "Other"])

    def test_the_user_takes_the_arm_off_on_the_pushs_track(self):
        clip = self.records()
        self.play(0.3)
        self.ok("track", "set", track=1, arm=False)
        self.play(1)
        self.assertEqual((self.keys.arm, clip.is_recording), (False, True))

    def test_the_user_arms_the_pushs_track(self):
        clip = self.records()
        self.play(0.3)
        self.ok("track", "set", track=1, arm=True)
        self.ends(clip)
        self.play(1)
        self.assertEqual((self.keys.arm, self.bass.arm, self.marked()), (True, False, []))

    def test_an_arm_of_a_saved_set_is_taken_over(self):
        self.bass.set_data(hold.MARK, True)          # saved while it recorded, and just opened
        self.bass.arm = True
        self.ok("session", "record", track=0, scene=0)
        clip = self.records()
        self.play(8)                                 # the sweep comes
        self.assertTrue(clip.is_recording and self.bass.arm and self.keys.arm)
        self.ends(clip)
        self.play(1)
        self.assertEqual(([t.arm for t in self.song.tracks], self.marked()), ([False] * 4, []))

    def test_the_pushs_track_is_deleted(self):
        clip = self.records()
        self.play(0.3)
        self.song.tracks.remove(self.keys)
        self.keys._live_ptr = 0
        self.select(self.other)
        self.play(0.5)
        self.assertTrue(clip.is_recording and self.other.arm)

    def test_it_goes_on_when_the_push_selects_other_tracks(self):
        self.fired()
        self.play(0.1)
        self.assertTrue(self.bass.arm)
        clip = self.records()
        for t in (self.other, self.keys, self.audio, self.bass, self.other):
            self.select(t)
            self.assertTrue(clip.is_recording, t.name)
            self.play(0.2)
            self.assertEqual(self.hears(), ["Bass"] + ([t.name] if t in (self.keys, self.other) else []))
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
        self.assertEqual((self.bass.arm, self.marked()), (True, ["Keys"]))       # the Push goes on
        self.ok("track", "set", track=0, arm=False)
        self.play(0.2)
        self.assertEqual(([t.arm for t in self.song.tracks], self.marked()), ([False] * 4, []))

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
        self.assertEqual(self.hears(), ["Bass", "Other"])

    def test_the_user_has_another_track_armed(self):
        self.other.arm = True
        self.play(0.2)
        clip = self.records()
        self.play(0.3)
        self.assertEqual((self.keys.implicit_arm, self.bass.arm), (False, True))
        self.other.arm = False
        self.play(0.2)
        self.assertEqual(self.hears(), ["Bass", "Keys"])
        self.other.arm = True
        self.play(0.2)
        self.assertEqual((self.hears(), self.keys.arm, clip.is_recording), (["Bass", "Other"], False, True))

    def test_the_last_track_of_the_push_is_let_go(self):
        self.records()
        self.play(0.3)
        self.song.push = False
        self.select(self.other)
        self.play(0.1)
        self.assertEqual((self.keys.arm, self.other.arm), (False, True))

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

    def test_overdub_leaves_a_recording_on_the_push_alone(self):
        theirs = self.push_records()
        clip = self.bass.clip_slots[0].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 0
        self.ok("session", "record", track=0, scene=0)
        self.play(1)
        self.assertTrue(theirs.is_recording and clip.is_overdubbing)
        self.assertEqual(self.hears(), ["Bass", "Keys"])

    def test_overdub_while_we_hold_a_track_of_the_push(self):
        self.records()
        self.play(0.3)                               # keys has an arm of ours
        clip = self.bass.clip_slots[1].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 1
        self.ok("session", "record", track=0, scene=1)
        self.assertEqual([s.has_clip for s in self.keys.clip_slots], [False] * 3)
        self.play(0.3)
        self.assertTrue(self.keys.arm)

    def test_overdub_that_somebody_else_started(self):
        clip = self.bass.clip_slots[0].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 0
        self.song.session_record = True
        self.play(0.5)
        self.assertEqual((clip.is_overdubbing, self.bass.arm), (True, False))


class ArmedByAnAddOnTest(HoldCase):
    """Push says "Press [Note] to arm the track", and its pads are silent, while another track than its own is armed."""

    def arm(self, track, on=True):
        self.ok("track", "set", track=track, arm=on)

    def notice(self):
        return self.song._must_restore()

    def said(self):
        """What the add-ons hear."""
        return [t["arm"] for t in self.ok("track", "list")["tracks"]]

    def test_the_push_goes_on_when_an_add_on_arms_another_track(self):
        self.arm(2)
        self.assertFalse(self.notice())                       # at once, not in the next tick
        self.play(0.3)
        self.assertEqual((self.notice(), self.other.arm), (False, True))
        self.assertIn("Keys", self.hears())
        self.arm(2, False)
        self.play(0.3)
        self.assertEqual(([t.arm for t in self.song.tracks], self.marked()), ([False] * 4, []))
        self.assertIn("Keys", self.hears())

    def test_without_play_too(self):
        self.ok("play", "give")
        self.arm(2)
        self.wait(1)
        self.assertEqual((self.notice(), self.keys.arm), (False, True))
        self.arm(2, False)
        self.wait(1)
        self.assertEqual((self.keys.arm, self.keys.implicit_arm), (False, True))

    def test_the_push_selects_another_track(self):
        self.arm(2)
        self.play(0.2)
        self.select(self.bass)
        self.play(0.2)
        self.assertEqual((self.notice(), self.keys.arm, self.other.arm), (False, False, True))
        self.select(self.other)                               # the armed one itself
        self.play(0.2)
        self.assertEqual((self.notice(), [t.arm for t in self.song.tracks]), (False, [False, False, True, False]))
        self.assertEqual(self.marked(), [])

    def test_an_audio_track(self):
        self.audio.can_be_armed = True
        self.arm(3)
        self.play(0.2)
        self.assertEqual((self.notice(), self.audio.arm, self.keys.arm), (False, True, True))

    def test_the_add_on_hears_only_of_its_own_arm(self):
        self.arm(2)
        self.play(0.2)
        self.assertEqual(self.said(), [False, False, True, False])
        self.assertTrue(self.keys.arm)
        self.assertFalse(self.ok("track", "get", track=1)["arm"])
        self.arm(1)                                           # now it is meant: it stays
        self.play(0.2)
        self.assertEqual(self.said(), [False, True, True, False])
        self.arm(2, False)
        self.play(0.3)
        self.assertEqual((self.said(), self.keys.arm, self.marked()), ([False, True, False, False], True, []))

    def test_what_the_user_arms_in_live_is_as_before(self):
        self.other.arm = True
        self.play(0.3)
        self.assertEqual((self.notice(), self.keys.arm), (True, False))
        self.arm(0)
        self.play(0.3)
        self.assertEqual(self.keys.arm, False)

    def test_the_push_takes_all_arms_off(self):
        self.arm(2)
        self.play(0.2)
        for t in self.song.tracks:
            t.arm = False
        self.play(0.3)
        self.assertEqual(([t.arm for t in self.song.tracks], self.marked()), ([False] * 4, []))
        self.other.arm = True                                 # later, by hand: not ours any more
        self.play(0.3)
        self.assertFalse(self.keys.arm)

    def test_the_armed_track_is_deleted(self):
        self.arm(2)
        self.play(0.2)
        self.song.tracks.remove(self.other)
        self.other._live_ptr = 0
        self.play(0.3)
        self.assertEqual((self.keys.arm, self.marked()), (False, []))

    def test_a_recording_on_our_track_begins_and_ends_meanwhile(self):
        self.arm(2)
        self.play(0.2)
        clip = self.records()
        self.play(0.5)
        self.assertEqual((self.notice(), self.bass.arm, self.keys.arm), (False, True, True))
        self.ends(clip)
        self.play(1)
        self.assertEqual((self.notice(), self.bass.arm, self.keys.arm, self.other.arm), (False, False, True, True))

    def test_an_arm_while_both_record_ends_neither(self):
        ours = self.records()
        self.play(0.3)
        theirs = self.push_records()
        for on in (True, False):
            self.arm(2, on)
            self.play(0.5)
            self.assertEqual((ours.is_recording, theirs.is_recording, self.notice()), (True, True, False), on)

    def test_the_topics_do_not_tell_of_it(self):
        self.arm(2)
        self.play(0.2)
        self.assertTrue(self.keys.arm)
        told, send = [self.ok("session", "get")], self.hub._send

        def hear(client, text):
            m = json.loads(text)
            if m.get("topic") == "own.window":
                told.append(m["data"])
            else:
                send(client, text)

        self.hub._send = hear
        self.ok("own", "set", window={"track": 0, "scene": 0, "tracks": 4, "scenes": 2})
        self.hub.on_line("c", json.dumps({"cmd": "subscribe", "topics": ["own.window"]}).encode())
        self.play(0.5)
        self.assertGreater(len(told), 1)
        for d in told:
            self.assertEqual([t["arm"] for t in d["tracks"]], [False, False, True, False])


class EndTest(HoldCase):
    """Live has its overdub on while a new clip records. To start the clip ends the recording, and overdub goes on."""

    def end(self, clip, **more):
        del self.bass.clip_slots[0].calls[:]
        return self.ok("session", "record", clip_id=clip._live_ptr, **more)["does"]

    def fires(self):
        return self.bass.clip_slots[0].calls

    def test_the_end_turns_overdub_off(self):
        for more in ({}, {"only_end": True}):
            clip = self.records()
            self.play(0.3)
            self.assertEqual(self.end(clip, **more), "end")
            self.assertEqual((clip.is_recording, clip.is_overdubbing, clip.is_playing, self.song.session_record, self.fires()),
                             (False, False, True, False, []))
            self.play(1)
            self.assertFalse(self.bass.arm)          # that was ours
            self.bass.clip_slots[0].clip = None

    def test_the_arm_of_the_user_stays(self):
        self.ok("track", "set", track=0, arm=True)
        clip = self.records()
        self.play(0.3)
        self.end(clip)
        self.play(1)
        self.assertTrue(self.bass.arm)

    def test_a_recording_on_another_track_goes_on(self):
        ours, theirs = self.records(), self.push_records()
        self.play(0.3)
        self.assertEqual(self.end(ours), "end")
        self.assertEqual((theirs.is_recording, self.song.session_record, len(self.fires())), (True, True, 1))

    def test_live_records_without_overdub(self):
        clip = self.records()
        self.song._recording = False
        self.assertEqual((self.end(clip), len(self.fires())), ("end", 1))

    def test_only_end_begins_nothing(self):
        clip = self.records()
        self.ends(clip)                              # a moment before
        self.assertEqual(self.end(clip, only_end=True), "end")
        self.play(1)
        self.assertEqual((clip.is_overdubbing, self.song.session_record, self.fires()), (False, False, []))

    def test_only_end_of_an_overdub(self):
        clip = self.bass.clip_slots[0].clip = Clip("old")
        clip.is_playing, self.bass.playing_slot_index = True, 0
        self.ok("session", "record", track=0, scene=0)
        self.assertTrue(clip.is_overdubbing)
        self.assertEqual((self.end(clip, only_end=True), clip.is_overdubbing), ("stop", False))


if __name__ == "__main__":
    unittest.main()
