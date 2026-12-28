import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from arrlive import ArrSong, ArrTrack, spans  # noqa: E402


def song_of(*clips, **kw):
    """A Set with one track and clips at (start, end)."""
    s = ArrSong([ArrTrack("A", **kw)])
    for a, b in clips:
        s.tracks[0].put(a, b)
    return s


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


if __name__ == "__main__":
    unittest.main()
