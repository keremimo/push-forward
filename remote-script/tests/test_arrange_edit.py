import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from arrlive import ArrSong, ArrTrack, spans  # noqa: E402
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
    """One edit from start to end, as the runner does it."""
    far = edit.Far(song)
    step = getattr(edit, op)(song, msg, far)
    try:
        while True:
            next(step)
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

    def test_the_kinds_do_not_mix(self):
        s = ArrSong([ArrTrack("M"), ArrTrack("A", midi=False)])
        s.tracks[0].put(0, 4)
        with self.assertRaises(RuntimeError):
            s.tracks[1].duplicate_clip_to_arrangement(s.tracks[0].arrangement_clips[0], 0.0)

    def test_a_locator_goes_on_and_off_at_the_position(self):
        s = song_of()
        s.current_song_time = 16.0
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
        for op, more in self.EDITS:
            for fail in [None] + list(range(1, 13)):
                s = song_of((0, 8), (8, 16))
                s.fail_after = fail
                try:
                    run(s, op, clips=[[0, 0, 8]], **more)
                except RuntimeError:
                    self.assertIsNotNone(fail)
                self.assertEqual([x for x in spans(s.tracks[0]) if x[1] > 1000], [], (op, fail))


if __name__ == "__main__":
    unittest.main()
