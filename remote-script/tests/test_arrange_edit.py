import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from arrlive import ArrClip, ArrSong, ArrTrack, Cue, Slot, spans  # noqa: E402
from PushHack.errors import CommandError  # noqa: E402
from PushHack.ns import arrange_edit as edit  # noqa: E402


def song_of(*clips, **kw):
    """A Set with one track and clips at (start, end)."""
    s = ArrSong([ArrTrack("A", **kw)])
    for a, b in clips:
        s.tracks[0].put(a, b)
    return s


def two_kinds():
    """MIDI, MIDI, audio, group."""
    return ArrSong([ArrTrack("M1"), ArrTrack("M2"), ArrTrack("A", midi=False), ArrTrack("G", group=True)])


def run(song, op, **msg):
    """One edit from start to end, as the runner does it. song.waits: how often it wanted the next tick."""
    song.far = far = edit.Far(song)
    song.waits = 0
    step = getattr(edit, op)(song, msg, far)
    try:
        while True:
            if next(step) is edit.NEXT_TICK:
                song.waits += 1
                song.next_tick()
    except StopIteration as end:
        return end.value
    finally:
        far.clean()


def named(track):
    return [(c.name, c.start_time, c.end_time) for c in track.arrangement_clips]


class EditCase(unittest.TestCase):
    def refused(self, code, song, op, **msg):
        """The edit says why, and Live was not touched."""
        before = song.calls
        with self.assertRaises(CommandError) as e:
            run(song, op, **msg)
        self.assertEqual(e.exception.code, code)
        self.assertEqual(song.calls, before)


class MadeUpLiveTest(unittest.TestCase):
    """The made-up Live does what was measured on a Push on 2026-12-28 (Live 12.4.17)."""

    def test_a_copy_over_the_middle_leaves_two_pieces(self):
        t = song_of((0, 8), (20, 22)).tracks[0]
        t.duplicate_clip_to_arrangement(t.arrangement_clips[1], 2.0)
        self.assertEqual(spans(t), [(0, 2), (2, 4), (4, 8), (20, 22)])
        self.assertEqual(t.arrangement_clips[2].start_marker, 4.0)

    def test_the_right_piece_of_a_loop_starts_inside_the_loop(self):
        t = song_of((0, 10), (20, 23)).tracks[0]
        t.arrangement_clips[0].loop_end = 4.0
        t.duplicate_clip_to_arrangement(t.arrangement_clips[1], 4.0)
        self.assertEqual(spans(t), [(0, 4), (4, 7), (7, 10), (20, 23)])
        self.assertEqual(t.arrangement_clips[2].start_marker, 3.0)

    def test_start_time_cannot_be_set(self):
        with self.assertRaises(AttributeError):
            song_of((0, 8)).tracks[0].arrangement_clips[0].start_time = 3.0

    def test_loop_end_sets_the_length_only_without_loop(self):
        c = song_of((0, 8)).tracks[0].arrangement_clips[0]
        c.looping = False
        c.loop_end = 12.0
        self.assertEqual(c.end_time, 12.0)
        c.looping = True
        c.loop_end = 4.0
        self.assertEqual((c.end_time, c.end_marker), (12.0, 12.0))

    def test_longer_stops_at_the_next_clip(self):
        t = song_of((0, 6), (12, 16)).tracks[0]
        c = t.arrangement_clips[0]
        c.looping = False
        c.loop_end = 14.0
        self.assertEqual(spans(t), [(0, 12), (12, 16)])

    def test_without_warp_the_loop_is_in_seconds(self):
        c = song_of((0, 8), midi=False).tracks[0].arrangement_clips[0]
        c.warping = False
        c.looping = False
        self.assertEqual(c.loop_end, 4.0)      # 120 BPM: two beats a second
        c.loop_end = 3.0
        self.assertEqual(c.end_time, 6.0)

    def test_undo_takes_back_one_step(self):
        s = song_of((0, 8))
        t = s.tracks[0]
        s.begin_undo_step()
        t.duplicate_clip_to_arrangement(t.arrangement_clips[0], 16.0)
        t.delete_clip(t.arrangement_clips[0])
        t.create_midi_clip(40.0, 4.0)
        s.end_undo_step()
        self.assertEqual(spans(t), [(16, 24), (40, 44)])
        s.undo()
        self.assertEqual(spans(t), [(0, 8)])

    def test_an_undo_step_ends_with_the_tick(self):
        s = song_of()
        t = s.tracks[0]
        s.begin_undo_step()
        for start in (0.0, 4.0, 8.0):
            t.create_midi_clip(start, 1.0)
            s.next_tick()
        s.end_undo_step()
        s.undo()
        self.assertEqual(spans(t), [(0, 1)])

    def test_an_empty_step_parts_the_changes_before_and_behind_it(self):
        s = song_of()
        t = s.tracks[0]
        t.create_midi_clip(0.0, 1.0)
        s.next_tick()
        s.begin_undo_step()
        s.next_tick()
        t.create_midi_clip(4.0, 1.0)
        s.next_tick()
        t.create_midi_clip(8.0, 1.0)
        s.undo()
        self.assertEqual(spans(t), [(0, 1)])

    def test_a_step_parts_all_of_its_tick(self):
        s = song_of()
        t = s.tracks[0]
        for start in (0.0, 4.0, 8.0):
            s.next_tick()
            t.create_midi_clip(start, 1.0)
        s.begin_undo_step()
        s.end_undo_step()
        s.undo()
        self.assertEqual(spans(t), [(0, 1), (4, 5)])

    def test_a_new_clip_takes_the_position_with_it(self):
        s = song_of()
        s.stand(3.0)
        s.tracks[0].create_midi_clip(16.0, 4.0)
        self.assertEqual((s.current_song_time, s.start_time), (3.0, 3.0))
        s.current_song_time = 3.0        # does nothing
        for _ in range(3):
            s.next_tick()
        self.assertEqual((s.current_song_time, s.start_time), (16.0, 3.0))

    def test_automation_stays_behind_a_deleted_clip(self):
        s = song_of((0, 4), (100, 104))
        t = s.tracks[0]
        t.arrangement_clips[1].has_envelopes = True
        t.delete_clip(t.arrangement_clips[1])
        self.assertEqual(s.last_event_time, 104.0)
        s.undo()
        t.arrangement_clips[1].clear_all_envelopes()
        t.delete_clip(t.arrangement_clips[1])
        self.assertEqual(s.last_event_time, 4.0)

    def test_the_kinds_do_not_mix(self):
        s = ArrSong([ArrTrack("M"), ArrTrack("A", midi=False)])
        s.tracks[0].put(0, 4)
        with self.assertRaises(RuntimeError):
            s.tracks[1].duplicate_clip_to_arrangement(s.tracks[0].arrangement_clips[0], 0.0)

    def test_a_locator_goes_on_and_off_at_the_position(self):
        s = song_of()
        s.stand(16.0)
        s.set_or_delete_cue()
        self.assertEqual([c.time for c in s.cue_points], [16.0])
        s.set_or_delete_cue()
        self.assertEqual(s.cue_points, [])


class MoveTest(EditCase):
    def test_move_over_itself(self):
        s = song_of((0, 8))
        self.assertEqual(run(s, "move", clips=[[0, 0, 8]], by=4, tracks=0), [[0, 4.0, 12.0]])
        self.assertEqual(spans(s.tracks[0]), [(4, 12)])

    def test_two_that_land_on_each_other(self):
        s = song_of()
        s.tracks[0].put(0, 4, "A").put(4, 8, "B")
        run(s, "move", clips=[[0, 0, 4], [0, 4, 8]], by=4)
        self.assertEqual(named(s.tracks[0]), [("A", 4, 8), ("B", 8, 12)])

    def test_move_back_over_each_other(self):
        s = song_of()
        s.tracks[0].put(4, 8, "A").put(8, 12, "B")
        run(s, "move", clips=[[0, 4, 8], [0, 8, 12]], by=-4)
        self.assertEqual(named(s.tracks[0]), [("A", 0, 4), ("B", 4, 8)])

    def test_move_to_another_track(self):
        s = two_kinds()
        s.tracks[0].put(0, 4, "A")
        self.assertEqual(run(s, "move", clips=[[0, 0, 4]], by=8, tracks=1), [[1, 8.0, 12.0]])
        self.assertEqual((named(s.tracks[0]), named(s.tracks[1])), ([], [("A", 8, 12)]))

    def test_copy_keeps_the_first(self):
        s = song_of((0, 4))
        self.assertEqual(run(s, "copy", clips=[[0, 0, 4]], by=4), [[0, 4.0, 8.0]])
        self.assertEqual(spans(s.tracks[0]), [(0, 4), (4, 8)])

    def test_a_copy_replaces_what_is_there(self):
        s = song_of((0, 4), (6, 14))
        run(s, "copy", clips=[[0, 0, 4]], by=8)
        self.assertEqual(spans(s.tracks[0]), [(0, 4), (6, 8), (8, 12), (12, 14)])

    def test_move_to_another_track_keeps_both_kinds_apart(self):
        s = two_kinds()
        s.tracks[1].put(0, 4)
        self.refused("wrong_track_kind", s, "move", clips=[[1, 0, 4]], by=0, tracks=1)

    def test_a_group_as_target(self):
        s = two_kinds()
        s.tracks[2].put(0, 4)
        self.refused("bad_target", s, "move", clips=[[2, 0, 4]], by=0, tracks=1)
        self.refused("bad_target", s, "move", clips=[[2, 0, 4]], by=0, tracks=2)
        self.refused("bad_target", s, "move", clips=[[2, 0, 4]], by=0, tracks=-3)

    def test_not_before_the_song(self):
        self.refused("bad_arg", song_of((4, 8)), "move", clips=[[0, 4, 8]], by=-5)


class DeleteSplitTest(EditCase):
    def test_delete(self):
        s = song_of((0, 4), (4, 8), (8, 12))
        self.assertEqual(run(s, "delete", clips=[[0, 0, 4], [0, 8, 12]]), [])
        self.assertEqual(spans(s.tracks[0]), [(4, 8)])

    def test_the_same_clip_named_twice(self):
        s = song_of((0, 4))
        run(s, "delete", clips=[[0, 0, 4], [0, 0, 4]])
        self.assertEqual(spans(s.tracks[0]), [])

    def test_split_gives_the_right_piece(self):
        s = song_of((0, 8), (8, 12))
        self.assertEqual(run(s, "split", clips=[[0, 0, 8]], at=5), [[0, 5.0, 8.0]])
        self.assertEqual(spans(s.tracks[0]), [(0, 5), (5, 8), (8, 12)])
        self.assertEqual(s.tracks[0].arrangement_clips[1].start_marker, 5.0)

    def test_split_in_the_second_round_of_a_loop(self):
        s = song_of((0, 10))
        s.tracks[0].arrangement_clips[0].loop_end = 4.0
        run(s, "split", clips=[[0, 0, 10]], at=7)
        self.assertEqual(spans(s.tracks[0]), [(0, 7), (7, 10)])
        self.assertEqual(s.tracks[0].arrangement_clips[1].start_marker, 3.0)

    def test_split_outside_does_nothing(self):
        for at in (0, 8, 9):
            self.refused("bad_arg", song_of((0, 8)), "split", clips=[[0, 0, 8]], at=at)


class LengthTest(EditCase):
    def test_length_of_a_loop_keeps_the_loop(self):
        s = song_of((0, 4))
        self.assertEqual(run(s, "length", clips=[[0, 0, 4]], by=6), [[0, 0.0, 10.0]])
        c = s.tracks[0].arrangement_clips[0]
        self.assertEqual((c.looping, c.loop_start, c.loop_end, c.start_marker), (True, 0.0, 4.0, 0.0))

    def test_length_of_a_later_piece_of_a_loop(self):
        s = song_of((0, 10))
        s.tracks[0].arrangement_clips[0].loop_end = 4.0
        run(s, "split", clips=[[0, 0, 10]], at=7)
        self.assertEqual(run(s, "length", clips=[[0, 7, 10]], by=-1), [[0, 7.0, 9.0]])
        c = s.tracks[0].arrangement_clips[1]
        self.assertEqual((c.looping, c.loop_start, c.loop_end, c.start_marker), (True, 0.0, 4.0, 3.0))

    def test_length_when_the_clip_starts_behind_its_loop(self):
        s = song_of((0, 8))
        c = s.tracks[0].arrangement_clips[0]
        c.loop_end, c.start_marker = 2.0, 5.0
        run(s, "length", clips=[[0, 0, 8]], by=2)
        c = s.tracks[0].arrangement_clips[0]
        self.assertEqual((c.end_time, c.loop_start, c.loop_end, c.start_marker), (10.0, 0.0, 2.0, 5.0))

    def test_length_without_loop(self):
        s = song_of((0, 8))
        s.tracks[0].arrangement_clips[0].looping = False
        run(s, "length", clips=[[0, 0, 8]], by=-3)
        self.assertEqual(spans(s.tracks[0]), [(0, 5)])
        self.assertFalse(s.tracks[0].arrangement_clips[0].looping)

    def test_length_without_warp(self):
        s = song_of((0, 8), midi=False)
        s.tracks[0].arrangement_clips[0].warping = False
        self.refused("not_warped", s, "length", clips=[[0, 0, 8]], by=2)
        self.assertEqual(run(s, "length", clips=[[0, 0, 8]], by=-2), [[0, 0.0, 6.0]])
        self.assertEqual(spans(s.tracks[0]), [(0, 6)])

    def test_length_says_where_it_ended(self):
        s = song_of((0, 6), (12, 16))
        self.assertEqual(run(s, "length", clips=[[0, 0, 6]], by=8), [[0, 0.0, 12.0]])

    def test_length_below_a_sixteenth(self):
        self.refused("bad_arg", song_of((0, 8)), "length", clips=[[0, 0, 8]], by=-7.8)


class MakeTest(EditCase):
    def test_mute(self):
        s = song_of((0, 4), (4, 8))
        self.assertEqual(run(s, "mute", clips=[[0, 0, 4]], on=True), [[0, 0.0, 4.0]])
        self.assertEqual([c.muted for c in s.tracks[0].arrangement_clips], [True, False])
        run(s, "mute", clips=[[0, 0, 4]], on=False)
        self.assertFalse(s.tracks[0].arrangement_clips[0].muted)
        self.refused("bad_arg", s, "mute", clips=[[0, 0, 4]], on="yes")

    def test_make(self):
        s = song_of((0, 8))
        self.assertEqual(run(s, "make", track=0, start=4, length=8), [[0, 4.0, 12.0]])
        self.assertEqual(spans(s.tracks[0]), [(0, 4), (4, 12)])
        self.refused("bad_arg", s, "make", track=0, start=-1, length=4)
        self.refused("bad_arg", s, "make", track=0, start=0, length=0)
        self.refused("bad_target", s, "make", track=7, start=0, length=4)

    def test_make_on_an_audio_track(self):
        self.refused("wrong_track_kind", two_kinds(), "make", track=2, start=0, length=4)

    def test_place_a_session_clip(self):
        s = two_kinds()
        clip = ArrClip(s.tracks[0], 0, 4, name="Hook")
        s.tracks[0].clip_slots = [Slot(), Slot(clip)]
        self.assertEqual(run(s, "place", track=0, scene=1, to_track=1, start=8), [[1, 8.0, 12.0]])
        self.assertEqual(named(s.tracks[1]), [("Hook", 8, 12)])
        self.assertIs(s.tracks[0].clip_slots[1].clip, clip)
        self.refused("no_clip", s, "place", track=0, scene=0, to_track=1, start=8)
        self.refused("wrong_track_kind", s, "place", track=0, scene=1, to_track=2, start=8)


class SectionTest(EditCase):
    def test_section_copy_cuts_at_both_edges(self):
        s = song_of((0, 8), (10, 20))
        run(s, "section_copy", start=4, end=12, to=40, name="")
        self.assertEqual(spans(s.tracks[0]), [(0, 8), (10, 20), (40, 44), (46, 48)])
        self.assertEqual(s.tracks[0].arrangement_clips[2].start_marker, 4.0)

    def test_section_copy_of_all_tracks(self):
        s = two_kinds()
        s.tracks[0].put(0, 4)
        s.tracks[2].put(2, 6)
        self.assertEqual(run(s, "section_copy", start=0, end=8, to=16, name=""), [[0, 16.0, 20.0], [2, 18.0, 22.0]])

    def test_section_copy_empties_the_place_first(self):
        s = song_of((0, 2), (6, 8), (43, 46))
        run(s, "section_copy", start=0, end=8, to=40, name="")
        self.assertEqual(spans(s.tracks[0]), [(0, 2), (6, 8), (40, 42), (46, 48)])

    def test_section_copy_onto_itself(self):
        for to in (0, 4, -4):
            self.refused("bad_arg", song_of((0, 8)), "section_copy", start=0, end=8, to=to, name="")

    def test_section_copy_right_behind_itself(self):
        s = song_of((0, 8))
        run(s, "section_copy", start=0, end=8, to=8, name="")
        self.assertEqual(spans(s.tracks[0]), [(0, 8), (8, 16)])

    def test_section_clear_keeps_what_is_outside(self):
        s = song_of((0, 16), (16, 20))
        self.assertEqual(run(s, "section_clear", start=4, end=8), [])
        self.assertEqual(spans(s.tracks[0]), [(0, 4), (8, 16), (16, 20)])
        self.assertEqual(s.tracks[0].arrangement_clips[1].start_marker, 8.0)

    def test_only_tracks_with_clips_there_count(self):
        s = two_kinds()
        s.tracks[0].put(0, 4)
        s.tracks[1].put(20, 24)
        s.tracks[1].is_frozen = True
        run(s, "section_clear", start=0, end=8)
        self.refused("track_frozen", s, "section_clear", start=0, end=21)

    def test_sections_need_a_length(self):
        for op, more in (("section_copy", {"to": 40}), ("section_clear", {})):
            self.refused("bad_arg", song_of((0, 8)), op, start=8, end=8, **more)


class LocatorTest(EditCase):
    def test_locator_waits_until_the_song_stands_there(self):
        s = song_of()
        s.stand(3.0)
        run(s, "locator", at=16, name="Drop")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(16.0, "Drop")])
        self.assertGreaterEqual(s.waits, 3)
        run(s, "locator", at=16, name="x")
        self.assertEqual(s.cue_points, [])

    def test_no_locator_while_playing(self):
        s = song_of((0, 4))
        s.stand(1.0)
        s.is_playing = True
        self.refused("playing", s, "locator", at=16, name="Drop")
        run(s, "section_copy", start=0, end=8, to=16, name="Drop")
        self.assertEqual((spans(s.tracks[0]), s.cue_points), ([(0, 4), (16, 20)], []))
        self.assertEqual((s.current_song_time, s.far.notes), (1.0, ["no_locator"]))

    def test_a_section_brings_its_locator(self):
        s = song_of((0, 4))
        s.cue_points = [Cue(0.0, "A"), Cue(18.0, "Old"), Cue(24.0, "Next")]
        run(s, "section_copy", start=0, end=8, to=16, name="A")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(0.0, "A"), (16.0, "A"), (24.0, "Next")])

    def test_a_locator_that_is_there_gets_the_name(self):
        s = song_of((0, 4))
        s.cue_points = [Cue(16.0, "Old")]
        run(s, "section_copy", start=0, end=8, to=16, name="A")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(16.0, "A")])


class ChecksTest(EditCase):
    EDITS = [("move", {"by": 4}), ("copy", {"by": 4}), ("delete", {}), ("split", {"at": 5})]

    def test_a_clip_that_moved_is_refused(self):
        for op, more in self.EDITS:
            self.refused("clip_changed", song_of((0, 8), (9, 17)), op, clips=[[0, 0, 8], [0, 8, 16]], **more)
            self.refused("clip_changed", song_of((0, 8)), op, clips=[[0, 0, 7]], **more)   # another end
            self.refused("clip_changed", song_of((0, 8)), op, clips=[[3, 0, 8]], **more)   # no such track

    def test_no_clips_or_nonsense(self):
        for clips in ([], None, 5, [5], [[0, 0]], [["x", 0, 8]], [[0, "a", 8]], [[0, float("nan"), 8]]):
            self.refused("bad_arg", song_of((0, 8)), "delete", clips=clips)
        self.refused("bad_arg", song_of((0, 8)), "move", clips=[[0, 0, 8]], by=float("inf"))

    def test_a_clip_after_30000_stops_the_edit(self):
        for op, more in self.EDITS:
            self.refused("song_too_long", song_of((0, 8), (29999, 30001)), op, clips=[[0, 0, 8]], **more)
        self.refused("song_too_long", song_of((0, 8)), "move", clips=[[0, 0, 8]], by=29999)

    def test_a_frozen_or_recording_track(self):
        for op, more in self.EDITS:
            s = song_of((0, 8))
            s.tracks[0].is_frozen = True
            self.refused("track_frozen", s, op, clips=[[0, 0, 8]], **more)
            s = song_of((0, 8))
            s.tracks[0].arm = s.record_mode = s.is_playing = True
            self.refused("recording", s, op, clips=[[0, 0, 8]], **more)
            s.record_mode = False
            run(s, op, clips=[[0, 0, 8]], **more)

    def test_a_frozen_target(self):
        s = two_kinds()
        s.tracks[0].put(0, 4)
        s.tracks[1].is_frozen = True
        self.refused("track_frozen", s, "copy", clips=[[0, 0, 4]], by=0, tracks=1)

    def test_too_many_clips(self):
        n = edit.MAX_CLIPS + 1
        s = song_of(*[(4 * i, 4 * i + 4) for i in range(n)])
        self.refused("too_many", s, "delete", clips=[[0, 4 * i, 4 * i + 4] for i in range(n)])

    def test_nothing_is_left_behind_the_song(self):
        more_edits = [("length", {"by": -2}), ("section_copy", {"start": 4, "end": 12, "to": 40, "name": "B"}),
                      ("section_clear", {"start": 4, "end": 12})]
        for op, more in self.EDITS + more_edits:
            for fail in [None] + list(range(1, 25)):
                s = song_of((0, 8), (8, 16))
                s.fail_after = fail
                try:
                    run(s, op, clips=[[0, 0, 8]], **more)
                except RuntimeError:
                    self.assertIsNotNone(fail)
                self.assertEqual([x for x in spans(s.tracks[0]) if x[1] > 1000], [], (op, fail))


class RunnerTest(unittest.TestCase):
    def setUp(self):
        self.now = 0.0
        self.renewed = 0

    def runner(self, song):
        def renew():
            self.renewed += 1

        def clock():
            self.now += 0.001
            return self.now
        return edit.Runner(renew, clock=clock, log=lambda m: None)

    def test_one_edit_is_one_undo_step(self):
        s = song_of((0, 8), (8, 16))
        r = self.runner(s)
        out = r.start(s, {"op": "move", "clips": [[0, 0, 8]], "by": 4})
        self.assertEqual(out, {"n": 1, "state": "done", "error": "", "clips": [[0, 4.0, 12.0]], "notes": []})
        self.assertEqual((s.begins, s.ends, self.renewed), (1, 1, 1))
        s.undo()
        self.assertEqual(spans(s.tracks[0]), [(0, 8), (8, 16)])
        self.assertEqual(r.start(s, {"op": "delete", "clips": [[0, 0, 8]]})["n"], 2)

    def test_a_refused_edit_opens_no_step(self):
        s = song_of((0, 8))
        for msg, code in (({"op": "move", "clips": [[0, 1, 8]], "by": 4}, "clip_changed"), ({"op": "clean"}, "bad_arg"),
                          ({}, "bad_arg"), ({"op": ["move"]}, "bad_arg")):
            with self.assertRaises(CommandError) as e:
                self.runner(s).start(s, msg)
            self.assertEqual((e.exception.code, s.begins, s.calls), (code, 0, 0))

    def test_an_edit_that_fails_leaves_the_song_as_it_was(self):
        edits = [{"op": "move", "clips": [[0, 0, 8]], "by": 4}, {"op": "split", "clips": [[0, 0, 8]], "at": 5},
                 {"op": "length", "clips": [[0, 0, 8]], "by": -2}, {"op": "mute", "clips": [[0, 0, 8]], "on": True},
                 {"op": "delete", "clips": [[0, 0, 8], [0, 8, 16]]}, {"op": "make", "track": 0, "start": 2, "length": 2},
                 {"op": "section_copy", "start": 4, "end": 12, "to": 20, "name": "B"},
                 {"op": "section_clear", "start": 4, "end": 12}, {"op": "locator", "at": 4, "name": "x"}]
        for msg in edits:
            for fail in range(1, 30):
                s = song_of((0, 8), (8, 16), (21, 30))
                s.tracks[0].arrangement_clips[2].name = "user"      # the edit of the user before it
                before = s._now()[0]
                calls = s.calls
                s.fail_after = calls + fail
                r = self.runner(s)
                out = r.start(s, msg)
                for _ in range(20):
                    s.next_tick()
                    r.tick(s)
                out = r.state(s)
                self.assertEqual(s.begins, s.ends)
                if s.calls < s.fail_after:
                    self.assertEqual(out["state"], "done")
                    break
                if out["state"] == "failed":
                    self.assertEqual(out["error"], "failed")
                    self.assertEqual([[(c._start, c._end, c._v) for c in t] for _, t, _ in s._now()[0]],
                                     [[(c._start, c._end, c._v) for c in t] for _, t, _ in before], (msg, fail))
                    self.assertEqual(s.cue_points, [])
            else:
                self.fail("never done: %r" % msg)

    def test_a_long_edit_takes_several_ticks(self):
        s = song_of(*[(4 * i, 4 * i + 4) for i in range(300)])
        r = self.runner(s)
        out = r.start(s, {"op": "delete", "clips": [[0, 4 * i, 4 * i + 4] for i in range(300)]})
        self.assertEqual(out["state"], "running")
        ticks, before = 0, s.calls
        while r.state(s)["state"] == "running":
            s.next_tick()
            r.tick(s)
            self.assertLessEqual(s.calls - before, 2 * edit.SLICE / 0.001 + 2)
            before, ticks = s.calls, ticks + 1
        self.assertGreater(ticks, 3)
        self.assertEqual((spans(s.tracks[0]), s.begins), ([], s.ends))

    def test_one_undo_takes_back_a_long_edit_and_no_more(self):
        s = song_of(*[(4 * i, 4 * i + 4) for i in range(40)])
        t = s.tracks[0]
        t.create_midi_clip(400.0, 4.0)       # what was done before
        before = spans(t)
        r = self.runner(s)
        r.start(s, {"op": "copy", "clips": [[0, 4 * i, 4 * i + 4] for i in range(40)], "by": 200})
        r.tick(s)            # the hub does this in the tick of the command
        while r.state(s)["state"] == "running":
            s.next_tick()
            r.tick(s)
        s.next_tick()
        after = spans(t)
        self.assertEqual(len(after), 81)
        t.create_midi_clip(500.0, 4.0)       # and what comes behind
        s.undo()
        self.assertEqual(spans(t), after)
        s.undo()
        self.assertEqual(spans(t), before)

    def test_one_undo_takes_back_a_section_with_its_locator(self):
        s = song_of((0, 8), (12, 16))
        r = self.runner(s)
        r.start(s, {"op": "section_copy", "start": 4, "end": 14, "to": 40, "name": "Drop"})
        r.tick(s)            # the hub does this in the tick of the command
        for _ in range(20):
            s.next_tick()
            r.tick(s)
        self.assertEqual((spans(s.tracks[0])[2:], len(s.cue_points)), ([(40, 44), (48, 50)], 1))
        s.undo()
        self.assertEqual((spans(s.tracks[0]), s.cue_points), ([(0, 8), (12, 16)], []))

    def test_a_small_edit_does_not_stop_halfway(self):
        s = song_of(*[(4 * i, 4 * i + 4) for i in range(edit.AT_ONCE)])
        r = self.runner(s)
        r._clock = lambda: setattr(self, "now", self.now + 1) or self.now      # a slow Live
        out = r.start(s, {"op": "delete", "clips": [[0, 4 * i, 4 * i + 4] for i in range(edit.AT_ONCE)]})
        self.assertEqual(out["state"], "done")

    def test_the_position_stays(self):
        for msg in ({"op": "move", "clips": [[0, 0, 8]], "by": 4}, {"op": "split", "clips": [[0, 0, 8]], "at": 5},
                    {"op": "section_copy", "start": 0, "end": 8, "to": 40, "name": "B"},
                    {"op": "make", "track": 0, "start": 20, "length": 4}, {"op": "locator", "at": 16, "name": "B"}):
            s = song_of((0, 8))
            s.stand(6.0, 3.0)
            r = self.runner(s)
            r.start(s, msg)
            for _ in range(20):
                s.next_tick()
                r.tick(s)
            self.assertEqual((r.state(s)["state"], s.current_song_time, s.start_time), ("done", 6.0, 3.0), msg)

    def test_the_position_stays_after_two_quick_edits(self):
        s = song_of()
        s.stand(6.0, 3.0)
        r = self.runner(s)
        for start in (20, 30):
            r.start(s, {"op": "make", "track": 0, "start": start, "length": 4})
            for _ in range(3):
                s.next_tick()
            if start == 20:
                self.assertEqual(s.current_song_time, 20.0)
        for _ in range(20):
            s.next_tick()
            r.tick(s)
        self.assertEqual((s.current_song_time, s.start_time), (6.0, 3.0))

    def test_the_user_moves_the_position_a_while_later(self):
        s = song_of()
        r = self.runner(s)
        r.start(s, {"op": "make", "track": 0, "start": 20, "length": 4})
        for _ in range(20):
            s.next_tick()
            r.tick(s)
        s.current_song_time = 12.0
        for _ in range(20):
            s.next_tick()
            r.tick(s)
        self.assertEqual(s.current_song_time, 12.0)

    def test_a_song_that_never_gets_there(self):
        s = song_of()
        r = self.runner(s)
        r.start(s, {"op": "locator", "at": 16, "name": "x"})
        for _ in range(100):
            r.tick(s)             # Live's own ticks do not come
        self.assertEqual((r.state(s)["state"], s.cue_points), ("failed", []))

    def test_the_song_does_not_get_longer(self):
        for msg, last in (({"op": "move", "clips": [[0, 0, 8]], "by": 4}, 16), ({"op": "split", "clips": [[0, 0, 8]], "at": 5}, 16),
                          ({"op": "section_clear", "start": 4, "end": 16}, 4), ({"op": "delete", "clips": [[0, 8, 16]]}, 8)):
            s = song_of((0, 8), (8, 16))
            for c in s.tracks[0].arrangement_clips:
                c.has_envelopes = True
            self.assertEqual(self.runner(s).start(s, msg)["state"], "done")
            self.assertEqual(s.last_event_time, last, msg)

    def test_play_pressed_before_the_locator(self):
        s = song_of((0, 4))
        r = self.runner(s)
        r.start(s, {"op": "section_copy", "start": 0, "end": 8, "to": 16, "name": "Drop"})
        s.stand(1.0)
        s.is_playing = True
        for _ in range(5):
            s.next_tick()
            r.tick(s)
        self.assertEqual((r.state(s)["notes"], s.cue_points, s.current_song_time), (["no_locator"], [], 1.0))

    def test_a_second_edit_waits(self):
        s = song_of()
        r = self.runner(s)
        r.start(s, {"op": "locator", "at": 4, "name": "x"})
        with self.assertRaises(CommandError) as e:
            r.start(s, {"op": "locator", "at": 8, "name": "y"})
        self.assertEqual(e.exception.code, "busy")
        for _ in range(8):
            s.next_tick()
            r.tick(s)
        self.assertEqual(r.state(s)["state"], "done")
        r.start(s, {"op": "locator", "at": 8, "name": "y"})

    def test_another_set_ends_the_edit(self):
        s, other = song_of(), song_of((0, 4))
        r = self.runner(s)
        r.start(s, {"op": "locator", "at": 4, "name": "x"})
        r.tick(other)
        self.assertEqual((r.state(other)["state"], other.calls, other.begins), ("failed", 0, 0))
        r.start(other, {"op": "delete", "clips": [[0, 0, 4]]})
        self.assertEqual(spans(other.tracks[0]), [])

    def test_without_undo_steps(self):
        class Plain(ArrSong):
            begin_undo_step = end_undo_step = property()     # hasattr says no
        s = Plain([ArrTrack("A").put(0, 8)])
        self.assertEqual(self.runner(s).start(s, {"op": "move", "clips": [[0, 0, 8]], "by": 4})["state"], "done")
        self.assertEqual(spans(s.tracks[0]), [(4, 12)])


class RoundedTest(EditCase):
    """Clips and locators at times that no short number says: triplets, and what was played without quantisation."""

    def test_deleting_a_locator_adds_none(self):
        s = song_of()
        s.cue_points = [Cue(17.25, "X")]
        run(s, "locator", at=17.2501)
        self.assertEqual(s.cue_points, [])

    def test_live_puts_a_locator_on_the_next_sixteenth(self):
        s = song_of((0, 4))
        run(s, "locator", at=7.3, name="Odd")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(7.25, "Odd")])
        run(s, "locator", at=7.3, name="x")            # the same press again
        self.assertEqual(s.cue_points, [])
        run(s, "section_copy", start=0, end=4, to=8.6667, name="Two")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(8.75, "Two")])
        run(s, "locator", at=7.125, name="Half")       # Python's round() goes down here, Live up
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(7.25, "Half"), (8.75, "Two")])

    def test_a_locator_between_two_sixteenths_stays_alone(self):
        s = song_of((0, 4))
        s.cue_points = [Cue(17.0, "Y"), Cue(17.123456, "X")]
        with self.assertRaises(RuntimeError):
            run(s, "locator", at=17.1235)
        both = [(17.0, "Y"), (17.123456, "X")]
        self.assertEqual([(c.time, c.name) for c in s.cue_points], both)
        run(s, "section_copy", start=0, end=4, to=16.0625, name="")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], both)
        run(s, "section_copy", start=0, end=4, to=16.0, name="A")
        self.assertEqual([(c.time, c.name) for c in s.cue_points], [(16.0, "A"), (17.123456, "X")])

    def test_to_the_start_of_the_song(self):
        s = song_of((14 / 3, 20 / 3))
        self.assertEqual(run(s, "move", clips=[[0, 4.6667, 6.6667]], by=-4.6667)[0][1], 0)
        self.assertEqual(s.tracks[0].arrangement_clips[0].start_time, 0)

    def test_the_neighbour_keeps_its_start(self):
        for op, by in (("copy", 0.3334), ("move", 0.3334)):
            s = song_of((1 / 3, 2 / 3), (1, 5))
            run(s, op, clips=[[0, 0.3333, 0.6667]], by=by)
            self.assertAlmostEqual(s.tracks[0].arrangement_clips[-1].start_time, 1, places=9)     # 40000 beats away, a float is that coarse
            self.assertAlmostEqual(s.tracks[0].arrangement_clips[-2].end_time, 1, places=9)

    def test_new_clips_too(self):
        s = song_of((1 / 3, 2 / 3))
        run(s, "make", track=0, start=0.6666, length=1)
        self.assertEqual([c.end_time for c in s.tracks[0].arrangement_clips][0], 2 / 3)

    def test_clips_say_where_they_are(self):
        s = song_of((14 / 3, 20 / 3))
        self.assertEqual(run(s, "copy", clips=[[0, 14 / 3, 20 / 3]], by=4), [[0, round(26 / 3, 9), round(32 / 3, 9)]])


class TempoTest(EditCase):
    def test_no_cut_where_the_tempo_makes_another_length(self):
        for op, msg in (("section_clear", {"start": 0, "end": 4}), ("section_copy", {"start": 0, "end": 4, "to": 20}),
                        ("split", {"clips": [[0, 0, 8]], "at": 4}), ("length", {"clips": [[0, 0, 8]], "by": -4})):
            s = song_of((0, 8), midi=False)
            s.tracks[0].arrangement_clips[0].warping = False
            s.stretch = 0.75
            r = edit.Runner(lambda: None)
            out = r.start(s, dict(msg, op=op))
            self.assertEqual((out["state"], out["error"], spans(s.tracks[0])), ("failed", "not_warped", [(0, 8)]), op)

    def test_a_whole_clip_goes_anywhere(self):
        s = song_of((0, 8), midi=False)
        s.tracks[0].arrangement_clips[0].warping = False
        s.stretch = 0.75
        run(s, "move", clips=[[0, 0, 8]], by=16)
        self.assertEqual(s.tracks[0].arrangement_clips[0].start_time, 16)

    def test_length_by_nothing(self):
        for by in (0, -1e-4):
            s = song_of((0, 8), midi=False)
            s.tracks[0].arrangement_clips[0].warping = False
            calls = s.calls
            self.assertEqual(run(s, "length", clips=[[0, 0, 8]], by=by), [[0, 0, 8]])
            self.assertEqual(s.calls, calls)


class DisturbedTest(unittest.TestCase):
    """A long edit, and somebody else does something in the middle of it."""
    MOVE = {"op": "move", "clips": [[0, 4 * i, 4 * i + 4] for i in range(40)], "by": 200}
    EDITS = [MOVE, {"op": "delete", "clips": MOVE["clips"]}, {"op": "mute", "clips": MOVE["clips"], "on": True}]

    def song(self):
        s = ArrSong([ArrTrack("A"), ArrTrack("B")])
        for i in range(40):
            s.tracks[0].put(4 * i, 4 * i + 4, "c%d" % i)
        s.tracks[0].create_midi_clip(400, 4)        # the edit of the user before it
        s.next_tick()
        return s

    def start(self, s, msg):
        self.now = 0.0

        def clock():
            self.now += edit.SLICE / 9
            return self.now
        r = edit.Runner(lambda: None, clock=clock)
        r.start(s, msg)
        r.tick(s)
        return r

    def go(self, s, r, at, act):
        """To the end. act: in tick number at."""
        for i in range(400):
            if r.state(s)["state"] != "running":
                return i
            s.next_tick()
            if i == at:
                act()
                s.next_tick()
            r.tick(s)
        self.fail("never done")

    def all_moments(self, act, check, edits=None):
        for msg in edits or self.EDITS:
            at, last = 0, 1
            while at < last:
                s = self.song()
                track = s.tracks[0]
                before = [(c.start_time, c.end_time, c.muted) for c in track.arrangement_clips]
                r = self.start(s, msg)
                last = self.go(s, r, at, lambda: act(s, r))
                check(s, r, track, before, (msg["op"], at))
                at += 1
            self.assertGreater(at, 3)

    def look(self, track):
        return [(c.start_time, c.end_time, c.muted) for c in track.arrangement_clips]

    def test_undo_waits(self):
        def act(s, r):
            with self.assertRaises(CommandError) as e:
                r.undo(s)
            self.assertEqual(e.exception.code, "busy")

        def check(s, r, track, before, what):
            self.assertEqual(r.state(s)["state"], "done", what)
        self.all_moments(act, check)

    def test_undo_in_live_itself(self):
        def check(s, r, track, before, what):
            if r.state(s)["state"] == "failed":       # before our first change it took back the edit of the user
                self.assertEqual(self.look(track), before[:-1] if what[1] == 0 else before, what)
        self.all_moments(lambda s, r: s.undo(), check)

    def test_a_change_of_somebody_else_and_then_an_error(self):
        def act(s, r):
            s.foreign()
            s.fail_after = s.calls + 5

        def check(s, r, track, before, what):
            if r.state(s)["state"] == "failed":
                self.assertEqual(self.look(track), before, what)
        self.all_moments(act, check)

    def test_a_change_of_somebody_else_and_then_undo(self):
        def check(s, r, track, before, what):
            self.assertEqual(r.state(s)["state"], "done", what)
            self.undo(s, r, track, before, what)
        self.all_moments(lambda s, r: s.foreign(), check)

    def undo(self, s, r, track, before, what):
        """One undo. Two if the change of somebody else came behind our last one."""
        after = self.look(track)
        r.undo(s)
        if self.look(track) == after:
            r.undo(s)
        self.assertEqual(self.look(track), before, what)

    def test_undo_takes_back_no_more_than_the_last_thing(self):
        s = self.song()
        r = self.start(s, self.MOVE)
        self.go(s, r, -1, None)
        after = self.look(s.tracks[0])
        s.foreign()                 # volume, or a clip on another track
        r.undo(s)
        self.assertEqual(self.look(s.tracks[0]), after)
        r.undo(s)
        self.assertEqual(len(after), len(self.look(s.tracks[0])))
        self.assertEqual(self.look(s.tracks[0])[0][0], 0)
        r.undo(s)                   # the edit of the user before it
        self.assertEqual(len(self.look(s.tracks[0])), 40)

    def test_a_song_that_never_comes_back_as_it_was(self):
        s = self.song()
        r = self.start(s, self.MOVE)

        def act():
            s.foreign()
            s.tracks[0].put(1000, 1004)          # no undo knows this one
            for past in s._past:
                past[0][0][1].append(s.tracks[0]._clips[-1].to(s.tracks[0], 1000))
            s.fail_after = s.calls + 5
        steps = len(s._past)
        self.go(s, r, 5, act)
        self.assertEqual(r.state(s)["state"], "failed")
        self.assertGreaterEqual(len(s._past), steps)          # nothing of the user is gone
        self.assertLess(max(c.end_time for c in s.tracks[0].arrangement_clips), edit.SONG_END)

    def test_a_track_comes_in_above(self):
        def act(s, r):
            t = ArrTrack("New").put(0, 4, "new")
            t.song = s
            s.foreign(lambda: s.tracks.insert(0, t))

        def check(s, r, track, before, what):
            self.assertEqual(r.state(s)["state"], "done", what)
            self.assertEqual(r.state(s)["clips"], [], what)          # they would name another track
            self.assertEqual(spans(s.tracks[0]), [(0, 4)], what)
            self.assertLess(max([c.end_time for c in track.arrangement_clips] or [0]), 1000, what)
            self.undo(s, r, track, before, what)
        self.all_moments(act, check)

    def test_a_piece_that_stays_is_told(self):
        s = song_of((0, 8), (8, 16))
        s.stuck = True
        out = edit.Runner(lambda: None).start(s, {"op": "section_clear", "start": 0, "end": 8})
        self.assertEqual((out["state"], out["notes"]), ("done", []))      # no piece was needed
        for piece in (False, True):
            s = song_of((0, 8), (8, 16))
            far = edit.Far(s)
            if piece:
                s.tracks[0].put(41000, 41004)
                far.used.add(0)
                s.stuck = True
            far.clean()
            self.assertEqual(far.notes, ["pieces_left"] if piece else [])

    def test_the_clips_are_read_once(self):
        def asked(n):
            s = song_of(*[(4 * i, 4 * i + 4) for i in range(n)])
            s.asked = 0
            step = edit.move(s, {"clips": [[0, 4 * i, 4 * i + 4] for i in range(n)], "by": 4}, edit.Far(s))
            next(step)
            return s.asked
        self.assertLessEqual(asked(400), 3 * 400)


if __name__ == "__main__":
    unittest.main()
