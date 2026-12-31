import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import LomSong, Track  # noqa: E402
from PushHack.errors import Later  # noqa: E402
from test_play import PORT, PlayCase  # noqa: E402


class NewTrackTest(PlayCase):
    """Another input for a track that Live has just made ends Live."""

    def setUp(self):
        super().setUp()
        self.addCleanup(lambda: self.assertFalse(self.song.ended, "Live has ended"))
        self.wait(0.3)

    def wait(self, seconds):
        for _ in range(int(round(seconds * 10))):
            super().wait(0.1)
            self.song.breathe()

    def say(self, n, ns, cmd, client="c", **kw):
        self.hub.on_line(client, json.dumps(dict(kw, id=n, ns=ns, cmd=cmd)).encode())

    def answers(self):
        return [(m["id"], m["ok"]) for m in self.sent if "id" in m]

    def made(self):
        return self.song.tracks[-1]

    def test_ensure_makes_the_track_and_sets_its_input_later(self):
        self.say(1, "track", "ensure", kind="midi", name="Bass 2", input_type=PORT, monitoring=0)
        self.assertEqual((self.made().name, self.answers()), ("Bass 2", []))
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, True)])
        d = self.sent[0]["data"]
        self.assertEqual((d["created"], d["changed"], d["track"]), (True, ["input_type", "monitoring"], 3))
        self.assertEqual((self.input(self.made())[0], d["routing"]["input"]["type"]), (PORT, PORT))

    def test_ensure_says_a_wrong_name_later_too(self):
        self.say(1, "track", "ensure", kind="midi", name="X", input_type="Nope")
        self.wait(0.3)
        self.assertEqual([(m["ok"], m["error"]) for m in self.sent], [(False, "bad_routing")])

    def test_a_track_that_is_there_is_answered_at_once(self):
        self.say(1, "track", "ensure", kind="midi", name=self.bass.name, input_type=PORT)
        self.assertEqual(self.answers(), [(1, True)])

    def test_ensure_without_an_input_is_answered_at_once(self):
        self.say(1, "track", "ensure", kind="audio", name="Print", output_type="Sends Only")
        self.assertEqual(self.answers(), [(1, True)])

    def test_two_commands_in_one_go(self):
        self.say(1, "track", "create", kind="midi")
        self.say(2, "track", "set_routing", track=3, input_type="No Input")
        self.assertEqual(self.answers(), [(1, True)])
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, True), (2, True)])
        self.assertEqual(self.input(self.made())[0], "No Input")

    def test_what_a_client_says_stays_in_order_and_the_others_do_not_wait(self):
        self.say(1, "track", "create", kind="midi")
        self.say(2, "track", "set_routing", track=3, input_type="No Input")
        self.say(3, "track", "get", track=3)
        self.say(9, "track", "get", client="d", track=0)
        self.assertEqual(self.answers(), [(1, True), (9, True)])
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, True), (9, True), (2, True), (3, True)])

    def test_a_new_track_is_played_a_moment_later(self):
        self.say(1, "track", "create", kind="midi")
        self.song.view.selected_track = self.audio          # else the Push plays it too: All Ins, as it is
        self.say(2, "play", "take", track=3, input=PORT)
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, True), (2, True)])
        self.assertEqual(self.input(self.made())[0], PORT)

    def test_the_push_selects_the_new_track_while_we_play(self):
        self.take(0)
        self.wait(0.3)
        self.say(1, "track", "create", kind="midi")
        self.wait(0.1)
        self.assertEqual(self.input(self.made())[0], "All Ins")
        self.wait(0.3)
        self.assertEqual(self.input(self.made())[0], "FromPush")

    def test_a_copy_of_a_track_that_we_play_gets_its_input_later(self):
        """The mark is copied with it."""
        self.take(0)
        self.wait(4.7)
        for _ in range(60):
            t = self.song.create_midi_track()
            t.set_data("pushhack.play", {"type": "All Ins", "channel": "", "port": PORT})
            self.take(0)
            self.wait(0.1)
        self.wait(5)
        self.take(0)

    def test_listen_points_its_new_track_later(self):
        self.bass.name = "Computer"             # an input of that name is there
        self.song.view.selected_track = self.bass
        self.say(1, "listen", "on", port="Ext. Out")
        self.assertEqual(self.answers(), [])
        self.song.view.selected_track = self.bass           # Live selected the new one
        self.wait(0.4)
        self.assertEqual((self.answers(), self.sent[0]["data"]["source"]), ([(1, True)], "Computer"))
        self.assertEqual(len(self.song.tracks), 4)
        self.assertEqual(self.input(self.made())[0], "Computer Keyboard")

    def test_the_number_of_a_deleted_track_comes_again(self):
        old = self.song.tracks.pop()
        t = self.song.create_midi_track()
        t._live_ptr = old._live_ptr
        self.say(1, "track", "set_routing", track=2, input_type="No Input")
        self.assertEqual(self.answers(), [])
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, True)])

    def test_what_waits_keeps_its_track(self):
        """The number of a track and "selected" can mean another one by then."""
        for ref, move in ((3, lambda: self.song.tracks.insert(0, Track("First"))),
                          ("selected", lambda: setattr(self.song.view, "selected_track", self.keys))):
            self.song.tracks[:] = [self.bass, self.keys, self.audio]
            self.wait(0.3)
            self.say(1, "track", "create", kind="midi")
            new = self.made()
            self.say(2, "track", "set_routing", track=ref, input_type="No Input")
            move()
            self.wait(0.3)
            self.assertEqual([self.input(t)[0] for t in (new, self.bass, self.keys)], ["No Input", "All Ins", "All Ins"])

    def test_the_track_is_deleted_while_its_command_waits(self):
        for cmd in (("track", "set_routing", {"input_type": "No Input"}), ("play", "take", {"input": PORT})):
            self.sent = []
            self.say(1, "track", "create", kind="midi", index=0)
            self.say(2, *cmd[:2], track=0, **cmd[2])
            self.song.tracks.pop(0)._live_ptr = 0
            self.wait(0.3)
            self.assertEqual([m.get("error") for m in self.sent], [None, "bad_track"])
            self.assertEqual(self.input(self.bass)[0], "All Ins")

    def test_play_keeps_its_track_too(self):
        self.say(1, "track", "create", kind="midi")
        self.say(2, "play", "take", track=1, input=PORT)
        self.song.tracks.insert(0, Track("First"))
        self.wait(0.4)
        self.assertEqual([self.input(t)[0] for t in (self.bass, self.keys)], ["All Ins", PORT])
        self.assertEqual(self.sent[-1]["data"]["track"], 2)

    def test_what_has_no_track_is_answered_with_another_set_too(self):
        self.say(1, "track", "ensure", kind="midi", name="Bass 2", input_type=PORT)
        self.hub.on_line("c", b'{"id": 2, "cmd": "subscribe", "topics": ["tracks"]}')
        self.song = LomSong()
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, False), (2, True)])
        self.assertTrue([m for m in self.sent if m.get("topic") == "tracks"])

    def test_master_and_returns_do_not_wait(self):
        self.say(1, "track", "set_routing", track="master", input_type="Ext. In")
        self.say(2, "track", "set_routing", track="return:0", input_type="Ext. In")
        self.assertEqual([m["error"] for m in self.sent], ["bad_arg", "bad_arg"])

    def test_nobody_waits_for_ever(self):
        def never(song, msg):
            raise Later()
        self.hub.registry.command("debug", "never", never)
        self.say(1, "debug", "never")
        self.say(2, "track", "get", track=0)
        self.wait(3)
        self.assertEqual(self.answers(), [(1, False), (2, True)])

    def test_another_set_is_opened_while_a_command_waits(self):
        self.say(1, "track", "ensure", kind="midi", name="Bass 2", input_type=PORT)
        self.song = LomSong()
        self.wait(0.3)
        self.assertEqual(self.answers(), [(1, False)])
        self.assertEqual([self.input(t)[0] for t in self.song.tracks if t.has_midi_input], ["All Ins", "All Ins"])

    def test_the_client_is_gone_while_its_command_waits(self):
        self.say(1, "track", "ensure", kind="midi", name="Bass 2", input_type=PORT)
        self.hub.drop_client("c")
        self.wait(0.3)
        self.assertEqual((self.answers(), self.input(self.made())[0]), ([], PORT))


del PlayCase
