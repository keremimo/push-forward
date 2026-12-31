import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import with_live  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402


class UsageTest(Base):
    def setUp(self):
        Base.setUp(self)
        self.app = with_live(self).Application.get_application()
        self.app.average_process_usage, self.app.peak_process_usage = 12.345, 40.06

    def impact(self, *all_):
        for track, n in zip(self.song.tracks, all_):
            track.performance_impact = n

    def test_average_and_peak(self):
        d = self.ok("usage", "get")
        self.assertEqual((d["average"], d["peak"]), (12.3, 40.1))

    def test_heaviest_tracks_first_and_no_more_than_three(self):
        self.impact(0.1, 0.5, 0.3)
        self.song.return_tracks[0].performance_impact = 0.4
        got = [(t["ref"], t["name"], t["impact"]) for t in self.ok("usage", "get")["tracks"]]
        self.assertEqual(got, [(1, "Keys", 0.5), ("return:0", "A Reverb", 0.4), (2, "Audio", 0.3)])

    def test_a_track_without_load_is_left_out(self):
        self.impact(0.0, 0.2, float("nan"))
        self.assertEqual([t["name"] for t in self.ok("usage", "get")["tracks"]], ["Keys"])

    def test_a_live_without_these_numbers_says_so(self):
        del self.app.average_process_usage
        self.fails("usage", "get", "failed")

    def test_the_topic_comes_once_a_second_at_most(self):
        self.hub.on_line("c", b'{"id":1,"cmd":"subscribe","topics":["usage"]}')
        self.hub.tick()
        self.sent = []
        self.app.average_process_usage = 50.0
        for _ in range(5):
            self.hub.tick()
        self.assertEqual(self.sent, [])
        for _ in range(10):
            self.hub.tick()
        self.assertEqual([e["data"]["average"] for e in self.sent], [50.0])


if __name__ == "__main__":
    unittest.main()
