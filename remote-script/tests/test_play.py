import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Chain, Device, LomSong, Slot, Track  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402
from PushHack.ns import play, undo  # noqa: E402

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
            if getattr(self.song, "push_soon", False):
                self.song.push_arms()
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

    def test_live_recovered_the_set_without_our_marks(self):
        """After a crash Live does its history again: the inputs are in it, our marks are not."""
        self.pick(self.keys, PORT, "All Channels")
        self.take()
        self.assertEqual([self.input(t)[0] for t in (self.bass, self.keys)], [PORT, "All Ins"])
        self.pick(self.keys, PORT, "All Channels")            # now it is the user
        self.wait(1)
        self.take()
        self.ok("play", "give")
        self.wait(12)
        self.assertEqual(self.input(self.keys)[0], PORT)

    def test_live_recovered_the_set_and_the_track_of_the_push_too(self):
        self.pick(self.bass, PORT, "All Channels")
        self.pick(self.keys, play.FROM_PUSH, "All Channels")
        self.take()
        self.assertEqual([self.input(t)[0] for t in (self.bass, self.keys)], [PORT, "All Ins"])

    def test_live_recovered_the_track_that_the_push_plays(self):
        self.pick(self.keys, PORT, "All Channels")
        self.song.view.selected_track = self.keys
        self.take()
        self.assertEqual(self.input(self.keys)[0], play.FROM_PUSH)
        self.ok("play", "give")
        self.assertEqual(self.input(self.keys)[0], "All Ins")

    def test_the_input_of_the_push_alone_is_the_users(self):
        self.pick(self.keys, play.FROM_PUSH, "All Channels")
        self.take()
        self.wait(6)
        self.assertEqual(self.input(self.keys)[0], play.FROM_PUSH)

    def test_another_recovered_set(self):
        self.take()
        self.song = LomSong()
        self.wait(1)
        self.pick(self.song.tracks[1], PORT, "All Channels")
        self.take()
        self.assertEqual(self.input(self.song.tracks[1])[0], "All Ins")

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
        """All Ins hears both. With our port alone the Push has no sound there, and its pads stay dark."""
        self.select(self.keys)
        self.take(0)
        self.select(self.bass)
        self.wait(0.1)
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), ("All Ins", "All Ins"))
        self.wait(2)
        self.take(0)                                          # does not take it away again
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.select(self.keys)
        self.wait(0.1)
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), (PORT, "FromPush"))
        self.take(1)                                          # the one that we kept apart
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), ("All Ins", "All Ins"))
        self.ok("play", "give")
        self.assertEqual(self.input(self.keys)[0], "All Ins")
        self.assertTrue(self.keys.implicit_arm)               # Push still has it selected

    def test_the_same_track_from_the_start_changes_nothing(self):
        self.select(self.bass)
        steps = len(self.song.history.done)
        self.assertEqual(self.take()["before"], {"type": "All Ins", "channel": "All Channels"})
        self.wait(1)
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass), ("All Ins", "All Channels"))
        self.assertEqual(len(self.song.history.done), steps)

    def test_the_same_track_gets_its_channel_back(self):
        self.pick(self.bass, "All Ins", "Ch. 1")
        self.select(self.bass)
        self.take()
        self.assertEqual(self.input(self.bass), ("All Ins", "All Channels"))
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass), ("All Ins", "Ch. 1"))

    def test_the_same_track_with_the_input_of_the_push(self):
        self.pick(self.bass, play.FROM_PUSH, "All Channels")
        self.select(self.bass)
        self.take()
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.wait(6)                                          # nobody renews
        self.assertEqual(self.input(self.bass)[0], play.FROM_PUSH)

    def test_the_same_track_that_the_push_did_not_play_before(self):
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.select(self.bass)
        self.take()
        self.wait(1)
        self.assertEqual(self.input(self.bass)[0], PORT)

    def test_the_same_track_also_when_not_kept_apart(self):
        self.select(self.bass)
        self.ok("play", "take", track=0, input=PORT, apart=False)
        self.assertEqual(self.input(self.bass)[0], "All Ins")

    def test_a_set_that_was_saved_while_both_played_one_track(self):
        self.pick(self.bass, "All Ins", "Ch. 1")
        self.select(self.bass)
        self.take()
        saved = dict(self.bass.data)
        self.song = LomSong()
        t = self.song.tracks[1]
        t.data = saved
        self.wait(6)
        self.assertEqual(self.input(t), ("All Ins", "Ch. 1"))
        self.assertFalse(t.data.get(play.MARK))

    def test_what_the_user_picks_on_the_same_track_stays(self):
        self.select(self.bass)
        self.take()
        self.pick(self.bass, "Computer Keyboard", "All Channels")
        self.select(self.keys)
        self.wait(0.1)
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")
        self.ok("play", "give")
        self.assertEqual(self.input(self.bass)[0], "Computer Keyboard")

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


class UndoTest(PlayCase):
    """Live has each change of an input in its Undo. After an Undo it is a step of its own, and Redo is over."""

    def setUp(self):
        super().setUp()
        self.addCleanup(setattr, undo, "clock", undo.clock)
        undo.clock = lambda: self.now
        self.on = 0
        self.slots()

    def slots(self):
        for t in self.song.tracks:
            t.clip_slots = [Slot() for _ in range(9)]

    def edits(self, n):
        for _ in range(n):
            self.ok("session", "create_clip", track=2, scene=self.clips(), length=4)
            self.play(1)

    def clips(self):
        return len([s for s in self.audio.clip_slots if s.has_clip])

    def play(self, seconds, track=None):
        """The add-on plays: it says take each second."""
        self.on = self.on if track is None else track
        for _ in range(int(seconds)):
            self.take(self.on)
            self.wait(1)
        self.assertEqual(self.input(self.song.tracks[self.on])[0], PORT)
        self.assertTrue(self.song.tracks[self.on].implicit_arm)

    def on_the_push(self):
        """The Undo of the Push 3: it does not go through us."""
        self.song.undo()
        self.wait(0.1)

    def through_us(self):
        self.ok("transport", "undo")

    def test_a_slow_undo_reaches_the_oldest_edit(self):
        for press in (self.on_the_push, self.through_us):
            self.slots()
            self.song.view.selected_track = self.audio
            for k in range(4):
                self.edits(2)
                self.play(1, k % 2)
            for left in range(7, -1, -1):
                press()
                self.assertEqual(self.clips(), left)
                self.play(6)

    def test_live_closes_a_step_by_itself(self):
        """Seen on a Push: an edit and an input of ours half a second later were two steps, all others were one."""
        for k in range(6):
            self.edits(1)
            self.song.history.parted = k % 2 == 0
            self.play(1, (k + 1) % 2)
        for left in range(5, -1, -1):
            self.on_the_push()
            self.assertEqual(self.clips(), left)
            self.play(6)

    def test_what_comes_right_behind_our_step_is_not_in_it(self):
        self.edits_of_a_person(2)
        self.take(1)
        self.ok("track", "set", track=2, volume=0.3)
        self.on_the_push()                                   # the volume
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (2, PORT))
        self.on_the_push()
        self.assertEqual(self.clips(), 1)

    def test_a_take_between_two_writes_of_one_clip(self):
        self.edits_of_a_person(1)
        n = self.audio.clip_slots[0].clip._live_ptr
        self.ok("clip", "remove_notes", clip_id=n)
        self.take(1)
        self.ok("clip", "set", clip_id=n, loop_end=2.0)
        steps = len(self.song.history.done)
        self.on_the_push()
        self.assertEqual((len(self.song.history.done), self.input(self.keys)[0]), (steps - 1, PORT))

    def test_a_take_inside_a_turn_joins_it(self):
        self.edits(2)
        self.ok("track", "set", track=2, volume=0.3, turn=True)
        self.take(1)
        self.ok("track", "set", track=2, volume=0.4, turn=True)
        self.wait(2)
        self.on_the_push()
        self.assertEqual(self.clips(), 2)

    def test_undo_while_a_knob_turns_somewhere(self):
        self.edits(2)
        self.on_the_push()
        self.play(1, 1)
        self.ok("track", "set", track=0, volume=0.3)       # joins what is there: not our input
        self.wait(1)
        self.on_the_push()
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (1, PORT))
        self.on_the_push()
        self.assertEqual(self.clips(), 0)

    def test_an_undo_that_takes_back_an_edit_goes_no_further(self):
        """Our input was given back meanwhile: it looks like an Undo of it."""
        self.edits(3)
        self.on_the_push()
        self.play(1, 0)
        self.play(1, 1)
        self.edits(1)
        self.on_the_push()
        self.assertEqual(self.clips(), 2)
        self.play(2)
        self.on_the_push()
        self.assertEqual(self.clips(), 1)

    def test_two_undos_between_two_looks_of_ours(self):
        self.edits(5)
        self.on_the_push()
        self.play(1, 1)
        self.edits(1)
        self.song.undo()                                     # the edit
        self.on_the_push()                                   # our input, and so the edit below it
        self.assertEqual(self.clips(), 3)
        self.play(6)
        self.on_the_push()
        self.assertEqual(self.clips(), 2)

    def test_two_undos_through_two_steps_of_ours(self):
        """Both are taken back at once: two presses, two edits, and no third."""
        self.edits(2)
        self.ok("play", "give")                              # joins the second edit
        self.edits_of_a_person(2)
        self.song.undo()
        self.wait(0.1)
        self.take(1)
        self.wait(1)
        self.song.undo()                                     # the input of keys
        self.on_the_push()                                   # and the third edit is what it stands for
        self.assertEqual(self.clips(), 1)

    def test_two_undos_of_a_step_of_ours_and_an_edit_with_an_input(self):
        self.edits_of_a_person(2)
        self.take(0)                                         # joins the second edit
        self.wait(1)
        self.edits_of_a_person(1)
        self.on_the_push()
        self.take(1)
        self.wait(1)
        self.song.undo()
        self.on_the_push()
        self.assertEqual(self.clips(), 0)

    def edits_of_a_person(self, n):
        for _ in range(n):
            self.ok("session", "create_clip", track=2, scene=self.clips(), length=4)

    def test_somebody_picks_another_input_for_the_track(self):
        """That is no Undo. And the Undo of an edit after it is not the one of our input."""
        self.edits_of_a_person(3)
        self.on_the_push()
        self.take(1)
        self.wait(0.5)
        self.pick(self.keys, "All Ins", "All Channels")
        self.wait(0.1)
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (2, "All Ins"))
        self.edits_of_a_person(1)
        self.on_the_push()
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (2, "All Ins"))

    def test_an_input_that_comes_back_by_hand(self):
        """What we remember is of no use then: better one press too many than one edit."""
        self.edits_of_a_person(2)
        self.take(1)
        self.pick(self.keys, "All Ins", "All Channels")
        self.wait(0.1)
        self.song.history.parted = True
        self.pick(self.keys, PORT, "All Channels")
        self.wait(0.1)
        self.on_the_push()                                   # that pick
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (2, "All Ins"))

    def test_two_steps_of_ours_one_behind_the_other(self):
        self.edits_of_a_person(4)
        self.on_the_push()
        self.take(0)
        self.wait(1)
        self.edits_of_a_person(1)
        self.on_the_push()
        self.song.view.selected_track = self.keys
        self.wait(1)
        self.song.undo()
        self.on_the_push()
        self.assertEqual(self.clips(), 1)

    def test_the_push_selects_right_behind_our_step(self):
        self.edits_of_a_person(3)
        self.on_the_push()
        self.take(0)
        self.song.view.selected_track = self.keys
        self.wait(0.1)
        self.assertEqual((self.input(self.bass)[0], self.input(self.keys)[0]), (PORT, "FromPush"))
        self.wait(1)
        self.on_the_push()
        self.assertEqual(self.clips(), 1)

    def test_undo_gets_past_the_input_of_a_shared_track(self):
        self.play(1)
        self.edits(3)
        self.on_the_push()
        self.play(1)
        self.song.view.selected_track = self.bass            # a person
        self.wait(1)
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.on_the_push()
        self.assertEqual(self.clips(), 1)                    # one press, one edit
        for _ in range(3):
            self.take(0)
            self.wait(1)
        self.assertEqual(self.input(self.bass)[0], "All Ins")
        self.on_the_push()
        self.assertEqual(self.clips(), 0)

    def test_not_while_an_edit_of_the_arrangement_runs(self):
        self.edits(2)
        self.on_the_push()
        self.play(1, 1)
        self.hub.registry.busy = lambda: True
        self.on_the_push()
        self.assertEqual(self.clips(), 1)

    def select_with(self, t, press):
        """An Undo or a Redo that moves the selection, as Live does it for a device."""
        press()
        self.song.view.selected_track = t
        self.wait(0.1)

    def test_a_selection_by_undo_leaves_redo(self):
        self.play(1)
        self.edits(3)
        self.select_with(self.keys, self.song.undo)
        self.play(3)
        self.assertEqual((self.song.can_redo, self.input(self.keys)[0]), (True, "All Ins"))
        self.keys.devices.append(Device("back"))
        self.select_with(self.audio, self.song.undo)
        self.keys.devices.pop()
        self.select_with(self.keys, self.song.undo)
        self.play(3)
        self.assertTrue(self.song.can_redo)
        self.select_with(self.keys, self.song.redo)
        self.play(3)
        self.assertTrue(self.song.can_redo)
        self.song.redo()
        self.wait(0.1)
        self.edits(1)                                        # Redo is over: the Push does not hear us any more
        self.assertEqual(self.input(self.keys)[0], "FromPush")

    def test_live_moves_the_selection_a_moment_after_the_undo(self):
        self.play(1)
        self.edits(3)
        for undo_it in (self.song.undo, lambda: self.ok("transport", "undo")):
            self.keys.devices.append(Device("back"))
            undo_it()
            self.wait(0.1)
            self.take(0)
            self.song.view.selected_track = self.keys
            self.play(2)
            self.assertEqual((self.song.can_redo, self.input(self.keys)[0]), (True, "All Ins"))
            self.song.view.selected_track = self.audio
            self.wait(1)

    def test_a_selection_by_our_own_undo_leaves_redo(self):
        self.edits(3)
        self.ok("transport", "undo")
        self.wait(1)
        real = self.song.undo
        self.song.undo = lambda: (real(), setattr(self.song.view, "selected_track", self.keys))
        self.ok("transport", "undo")
        self.play(2)
        self.assertEqual((self.song.can_redo, self.input(self.keys)[0]), (True, "All Ins"))

    def test_a_loan_stays_when_undo_moves_the_selection_away(self):
        self.song.view.selected_track = self.keys
        self.play(1)
        self.edits(2)
        self.assertEqual(self.input(self.keys)[0], "FromPush")
        self.select_with(self.audio, self.song.undo)
        self.play(2)
        self.assertEqual((self.song.can_redo, self.input(self.keys)[0]), (True, "FromPush"))
        self.edits(1)
        self.assertEqual(self.input(self.keys)[0], "All Ins")

    def test_a_selection_by_a_person_is_kept_apart_at_once(self):
        """Two sounds for one note are worse than no Redo."""
        self.edits(3)
        self.on_the_push()
        self.play(1)
        self.song.view.selected_track = self.keys
        self.wait(0.1)
        self.assertEqual(self.input(self.keys)[0], "FromPush")

    def test_undo_takes_the_loan_of_the_push_too(self):
        self.play(1)
        self.edits(2)
        self.song.view.selected_track = self.keys
        self.wait(0.1)
        self.on_the_push()
        self.assertEqual((self.clips(), self.input(self.keys)[0]), (1, "All Ins"))
        self.play(2)
        self.assertTrue(self.song.can_redo)
        self.edits(1)
        self.assertEqual(self.input(self.keys)[0], "FromPush")

    def test_a_track_that_nobody_plays_is_put_back_once(self):
        self.on = 1
        self.edits(4)
        self.ok("play", "give")                              # joins the last edit
        self.on_the_push()
        self.assertEqual((self.input(self.keys)[0], self.clips()), (PORT, 3))
        self.wait(6)
        self.assertEqual((self.input(self.keys)[0], self.song.can_redo), ("All Ins", False))
        self.on_the_push()                                   # the put back, and the edit below it
        self.assertEqual((self.input(self.keys)[0], self.clips()), (PORT, 2))
        self.wait(12)
        self.assertEqual((self.input(self.keys)[0], self.song.can_redo), (PORT, True))
        self.song.view.selected_track = self.keys            # used
        self.wait(6)
        self.assertEqual(self.input(self.keys)[0], "All Ins")

    def test_a_track_that_is_played_again_is_not_put_back(self):
        self.edits(1)
        self.edits(1)
        self.ok("play", "give")                              # joins the edit
        self.on_the_push()
        self.assertEqual(self.input(self.bass)[0], PORT)
        self.play(1, 0)
        self.play(12)

    def test_one_track_that_live_refuses_does_not_stop_the_others(self):
        def refuse(kind):
            raise RuntimeError("frozen")
        for t in (self.bass, self.keys):
            t.data = {play.MARK: {"type": "All Ins", "channel": "All Channels", "port": PORT}}
            self.pick(t, PORT, "All Channels")
        self.bass._in.set_type = refuse
        self.wait(6)
        self.assertEqual(self.input(self.keys)[0], "All Ins")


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



class RecoveredTest(PlayCase):
    """Live has done its history again after a crash: our inputs are in it, our marks are not."""

    def kinds(self):
        return [self.input(t)[0] for t in (self.bass, self.keys)]

    def go_on(self, seconds, track=0):
        for _ in range(int(seconds * 2)):
            self.wait(0.5)
            self.take(track)

    def test_the_first_track_is_the_one_that_the_push_had(self):
        self.pick(self.bass, PORT, "All Channels")
        self.pick(self.keys, "FromPush", "All Channels")
        self.take(1)
        self.go_on(1, 1)
        self.assertEqual(self.kinds(), ["All Ins", PORT])
        self.ok("play", "give")
        self.wait(6)
        self.assertEqual(self.kinds(), ["All Ins", "All Ins"])

    def test_undo_behind_it_does_not_bring_our_input_back_for_good(self):
        self.pick(self.keys, PORT, "All Channels")
        self.song.begin_undo_step()
        self.song.end_undo_step()
        self.song.create_scene(-1)                   # the user's last edit before the crash
        self.song.begin_undo_step()
        self.song.end_undo_step()
        self.take(0)
        self.go_on(1.5)
        self.assertEqual(self.kinds(), [PORT, "All Ins"])
        self.ok("transport", "undo")
        self.wait(0.3)
        self.song.create_scene(-1)                   # the user goes on: Redo is over
        self.go_on(7)
        self.assertEqual(self.kinds(), [PORT, "All Ins"])


if __name__ == "__main__":
    unittest.main()
