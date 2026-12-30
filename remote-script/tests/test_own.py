import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Chain, Clip, Device, LomSong, Note, Pad, Slot, Track  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402
from PushHack.ns import common  # noqa: E402

TOPICS = ["own.window", "own.track", "own.device", "own.clip", "own.play", "own.notes", "own.drums", "own.slices"]


class OwnCase(Base):
    def setUp(self):
        super().setUp()
        self.bass, self.keys, self.audio = self.song.tracks
        self.events = []
        self.hub._send = self.receive
        self.inner = Device("Inner")
        self.chain = Chain("c0", [self.inner, Device("EQ")])
        self.rack = Device("Rack", chains=[self.chain, Chain("c1")])
        self.synth = Device("Synth")
        self.bass.devices = [self.synth, self.rack]
        self.clip = Clip("Riff")
        self.clip.notes = [Note(1, 60, 0.0), Note(2, 64, 1.0), Note(3, 67, 2.5)]
        self.bass.clip_slots[1] = Slot(self.clip)

    def receive(self, client, text):
        m = json.loads(text)
        if m.get("t") == "event":
            self.events.append((m["topic"], m["data"]))
        else:
            self.sent.append(m)

    def listen(self, *topics):
        self.hub.on_line("c", json.dumps({"cmd": "subscribe", "topics": list(topics)}).encode())

    def set(self, **k):
        self.ok("own", "set", **k)

    def got(self, topic, ticks=4):
        """What came of this topic in the next ticks."""
        self.events = []
        for _ in range(ticks):
            self.hub.tick()
        return [d for t, d in self.events if t == topic]

    def one(self, topic, ticks=4):
        d = self.got(topic, ticks)
        self.assertEqual(len(d), 1, d)
        return d[0]


class NullTest(OwnCase):
    def test_nothing_is_picked(self):
        self.listen(*TOPICS)
        for _ in range(10):
            self.hub.tick()
        self.assertEqual(sorted(t for t, d in self.events if d is None),
                         sorted(t for t in TOPICS if t != "own.play"))     # once each
        self.assertEqual([d for t, d in self.events if t == "own.play"],
                         [{"playing": False, "beat": 0.0, "tempo": 120.0, "pos": None}])

    def test_gone_says_null_once(self):
        self.listen("own.track", "own.clip", "own.device")
        self.set(track="id:%d" % self.bass._live_ptr, clip_id=self.clip._live_ptr, device_id=self.inner._live_ptr)
        self.assertEqual(self.one("own.clip")["name"], "Riff")
        self.bass.clip_slots[1].delete_clip()
        self.chain.delete_device(0)
        self.events = []
        for _ in range(12):
            self.hub.tick()
        self.assertEqual(sorted(x for x in self.events if x[0] != "own.track"), [("own.clip", None), ("own.device", None)])

    def test_unknown_is_no_error(self):
        self.listen("own.track", "own.clip", "own.device")
        self.got("own.track")
        self.set(track="id:5", clip_id=5, device_id=5)
        self.events = []
        self.hub.tick()
        self.assertEqual(sorted(self.events), [("own.clip", None), ("own.device", None), ("own.track", None)])
        self.set(track=77)
        self.assertEqual(self.got("own.track"), [None])
        for bad in ({"track": [1]}, {"track": "nope"}, {"clip_id": "x"}, {"device_id": True}, {"window": 5},
                    {"window": {"track": "x"}}, {"notes": {"from": 0}}):
            self.fails("own", "set", "bad_arg", **bad)

    def test_sent_again_after_own_set_with_the_same_data(self):
        self.listen("own.track", "own.clip", "own.device", "own.notes", "own.window")
        self.set(track=0, clip_id="playing", device_id="selected")
        self.got("own.track")
        self.set(track=0)
        self.events = []
        self.hub.tick()
        self.assertEqual(sorted(t for t, _ in self.events), ["own.clip", "own.device", "own.notes", "own.track"])
        self.set(clip_id=self.clip._live_ptr)
        self.assertEqual(self.got("own.track"), [])

    def test_only_built_for_a_subscriber(self):
        self.set(track=0)
        self.bass.view = None      # a look at it would log an error
        logs = []
        self.hub._log = logs.append
        self.hub.tick()
        self.assertEqual((self.events, logs), ([], []))


class WordsTest(OwnCase):
    def test_the_track_stays_when_tracks_move(self):
        self.listen("own.track")
        self.set(track=0)
        self.assertEqual(self.one("own.track")["ref"], 0)
        self.song.tracks.insert(0, Track("New"))
        d = self.one("own.track")
        self.assertEqual((d["ref"], d["name"]), (1, "Bass"))

    def test_words_follow_live(self):
        self.listen("own.track", "own.device", "own.clip")
        self.set(track="selected", device_id="selected", clip_id="playing")
        self.assertEqual(self.one("own.track")["name"], "Bass")
        self.bass.view.selected_device = self.inner
        self.assertEqual(self.one("own.device")["name"], "Inner")
        self.bass.playing_slot_index = 1
        self.assertEqual(self.one("own.clip")["name"], "Riff")
        self.song.view.selected_track = self.keys
        self.assertEqual(self.one("own.track")["name"], "Keys")
        self.assertEqual(self.got("own.clip"), [])          # said null already
        self.assertEqual(self.song.view.selected_track, self.keys)

    def test_master_and_return(self):
        self.listen("own.track")
        for ref in ("master", "return:0"):
            self.set(track=ref)
            self.assertEqual(self.one("own.track")["ref"], ref)


class DataTest(OwnCase):
    def test_window(self):
        self.listen("own.window")
        self.bass.clip_slots[0].has_stop_button = False
        self.bass.clip_slots[1].is_triggered = True
        self.clip.is_playing = True
        self.keys.solo = True
        self.set(window={"track": 0, "scene": 0, "tracks": 2, "scenes": 2})
        d = self.one("own.window")
        self.assertEqual((d["track"], d["scene"], d["total_tracks"], d["total_scenes"]), (0, 0, 3, 3))
        self.assertEqual([(t["ref"], t["name"], t["kind"], t["solo"]) for t in d["tracks"]],
                         [(0, "Bass", "midi", False), (1, "Keys", "midi", True)])
        self.assertEqual(d["tracks"][0]["id"], self.bass._live_ptr)
        self.assertEqual(d["scenes"][1], {"id": self.song.scenes[1]._live_ptr, "name": "Verse", "color": 0, "triggered": False})
        self.assertEqual(d["grid"], [[False, None], [
            {"id": self.clip._live_ptr, "name": "Riff", "color": 0x112233, "playing": True, "triggered": True,
             "recording": False, "midi": True}, None]])

    def test_window_beyond_the_set_and_too_big(self):
        self.listen("own.window")
        self.set(window={"track": 2, "scene": 2, "tracks": 8, "scenes": 8})
        d = self.one("own.window")
        self.assertEqual((len(d["tracks"]), len(d["scenes"]), len(d["grid"]), len(d["grid"][0])), (1, 1, 1, 1))
        self.fails("own", "set", "too_big", window={"track": 0, "scene": 0, "tracks": 65, "scenes": 8})

    def test_track(self):
        self.listen("own.track")
        self.bass.playing_slot_index = 1
        self.synth.parameters[0]._value = 0.0
        self.set(track=0)
        d = self.one("own.track")
        self.assertEqual((d["name"], d["playing_slot"], d["fired_slot"], d["clip_id"]), ("Bass", 1, -1, self.clip._live_ptr))
        self.assertEqual(d["volume"]["v"], 0.85)
        m = self.bass.mixer_device
        m.panning.automation_state, m.sends[1].automation_state = 1, 2
        d = self.one("own.track")
        self.assertEqual((d["volume"]["auto"], d["pan"]["auto"], [x["auto"] for x in d["sends"]]), (0, 1, [0, 2]))
        self.assertEqual(d["devices"], [
            {"id": self.synth._live_ptr, "name": "Synth", "class": "Synth", "type": 1, "on": False, "chains": 0, "drums": False},
            {"id": self.rack._live_ptr, "name": "Rack", "class": "Rack", "type": 1, "on": True, "chains": 2, "drums": False,
             "instrument": "Inner"}])
        self.assertIsNone(d["drum_rack"])
        self.assertNotIn("meters", d)       # else it is another one in each tick

    def test_a_drum_rack_inside_a_rack_is_named(self):
        kit = Device("Kit", drum_pads=[Pad(36)])
        self.chain.devices.append(kit)
        self.listen("own.track")
        self.set(track=0)
        self.assertEqual(self.one("own.track")["drum_rack"], kit._live_ptr)

    def kit(self):
        kick, hat, none = Pad(36, "Kick"), Pad(42, "Hat"), Pad(43, "")
        kick.chains, hat.chains, none.chains, hat.mute = [Chain("k", [Device("Drum Sampler")])], [Chain("h")], [], True
        kit = Device("Kit", drum_pads=[kick, hat, none])
        kit.view.selected_drum_pad = none
        return kit

    def test_drums(self):
        kit = self.kit()
        self.chain.devices.append(kit)
        self.listen("own.drums")
        self.set(track=0)
        d = self.one("own.drums", 6)
        kick, hat, _ = kit.drum_pads
        self.assertEqual(d, {"device_id": kit._live_ptr, "selected": 43, "pads": [
            {"note": 36, "name": "Kick", "mute": False, "solo": False, "color": 5, "chain_id": kick.chains[0]._live_ptr},
            {"note": 42, "name": "Hat", "mute": True, "solo": False, "color": 5, "chain_id": hat.chains[0]._live_ptr}]})
        self.set(track=1)
        self.assertEqual(self.got("own.drums", 6), [None])

    def test_slices(self):
        simpler = Device("Simpler")
        simpler.playback_mode, simpler.slicing_playback_mode = 2, 0
        simpler.sample = type("S", (), {"slices": [0, 500, 900], "length": 1000})()
        self.bass.devices.insert(1, simpler)
        self.listen("own.slices")
        self.set(track=0)
        self.assertEqual(self.one("own.slices", 6), {"device_id": simpler._live_ptr, "playback_mode": 2, "slicing_mode": 0,
                                                     "slices": [0, 500, 900], "length": 1000})
        simpler.playback_mode = 0
        self.assertEqual(self.got("own.slices", 6), [None])

    def test_the_instrument_in_a_rack(self):
        effect, small = Device("Amp"), Device("Small", chains=[Chain("x", [Device("Wavetable")])])
        effect.type = 2
        self.chain.devices = [effect, small]
        self.listen("own.track")
        self.set(track=0)
        self.assertEqual([d.get("instrument") for d in self.one("own.track")["devices"]], [None, "Wavetable"])

    def test_device_in_a_rack(self):
        self.listen("own.device")
        self.inner.parameters[1].automation_state = 2
        self.set(device_id=self.inner._live_ptr)
        d = self.one("own.device")
        self.assertEqual((d["id"], d["name"], d["track"], d["index"], d["on"]), (self.inner._live_ptr, "Inner", 0, 0, True))
        self.assertEqual(d["path"], [{"id": self.rack._live_ptr, "name": "Rack"}, {"id": self.chain._live_ptr, "name": "c0"}])
        self.assertEqual(d["parent"], {"device_id": self.rack._live_ptr, "chain_id": self.chain._live_ptr})
        self.assertEqual(d["type"], 1)
        self.assertEqual([(s["name"], s["type"]) for s in d["siblings"]], [("Inner", 1), ("EQ", 1)])
        self.assertEqual([s["chains"] for s in d["siblings"]], [0, 0])
        p = d["params"][1]
        self.assertEqual((p["id"], p["default"], p["auto"], p["v"]), (self.inner.parameters[1]._live_ptr, 0.5, 2, 0.5))
        self.assertIsNone(d["params"][2]["default"])     # Live has none for a list of choices
        self.assertEqual((d["chains"], d["drums"], d["macros"]), ([], False, 0))

    def test_rack(self):
        self.listen("own.device")
        self.set(device_id=self.rack._live_ptr)
        d = self.one("own.device")
        self.assertEqual((d["parent"], d["path"], d["index"], d["macros"]), (None, [], 1, 8))
        self.assertEqual([(c["name"], [x["name"] for x in c["devices"]]) for c in d["chains"]], [("c0", ["Inner", "EQ"]), ("c1", [])])
        self.assertEqual(d["chains"][0]["id"], self.chain._live_ptr)
        self.assertEqual(d["chains"][0]["devices"][0]["type"], 1)
        v = self.chain.mixer_device.volume
        self.assertEqual(d["chains"][0]["volume"], {"id": v._live_ptr, "v": 0.85, "min": 0.0, "max": 1.0, "display": v.str_for_value(0.85)})
        self.chain.devices.append(Device("Small", chains=[Chain("x", []), Chain("y", [])]))
        self.assertEqual([x["chains"] for x in self.one("own.device")["chains"][0]["devices"]], [0, 0, 2])

    def test_many_chains_have_no_volume(self):
        """128 of them cost 2 ms in Live."""
        self.rack.chains = [Chain("c%d" % i) for i in range(33)]
        self.listen("own.device")
        self.set(device_id=self.rack._live_ptr)
        self.assertNotIn("volume", self.one("own.device")["chains"][0])

    def test_midi_and_audio_clip(self):
        self.listen("own.clip")
        self.set(clip_id=self.clip._live_ptr)
        d = self.one("own.clip")
        self.assertEqual((d["track"], d["scene"], d["midi"], d["start"], d["end"], d["signature"]), (0, 1, True, 0.0, 4.0, [4, 4]))
        self.assertEqual((d["overdub"], d["recording"]), (False, False))
        self.assertFalse({"gain", "gain_text", "pitch", "fine", "warping", "warp_mode"} & set(d))
        a = Clip("Loop", midi=False)
        self.audio.clip_slots[0] = Slot(a)
        self.set(clip_id=a._live_ptr)
        d = self.one("own.clip")
        self.assertEqual((d["gain"], d["gain_text"], d["pitch"], d["fine"], d["warping"], d["warp_mode"]),
                         (0.5, "-6 dB", 0, 0, True, 0))

    def test_play(self):
        self.listen("own.play")
        self.set(clip_id=self.clip._live_ptr)
        self.assertIsNone(self.got("own.play")[-1]["pos"])
        self.clip.is_playing, self.clip.playing_position = True, 1.5
        self.assertEqual(self.one("own.play", 1)["pos"], 1.5)

    def test_notes(self):
        self.listen("own.notes")
        self.set(clip_id=self.clip._live_ptr)
        self.assertEqual(self.got("own.notes"), [None])       # no part was named
        self.set(notes={"from": 1, "to": 4})
        d = self.one("own.notes")
        self.assertEqual(d, {"clip_id": self.clip._live_ptr, "from": 1.0, "to": 4.0,
                             "notes": [[2, 64, 1.0, 0.25, 100.0, False, 1.0], [3, 67, 2.5, 0.25, 100.0, False, 1.0]]})
        self.clip.notes = [Note(i, 60, 1.0) for i in range(1, 2100)]
        d = self.one("own.notes")
        self.assertEqual((len(d["notes"]), d["more"]), (2000, True))
        a = Clip("Loop", midi=False)
        self.audio.clip_slots[0] = Slot(a)
        self.set(clip_id=a._live_ptr)
        self.assertEqual(self.got("own.notes"), [None])


class NamesTest(OwnCase):
    def test_scene_clip_chain_and_param_by_id(self):
        self.ok("session", "fire_scene", scene="id:%d" % self.song.scenes[2]._live_ptr)
        self.assertEqual(self.song.scenes[2].calls, ["fire"])
        self.ok("session", "fire_clip", track="id:%d" % self.bass._live_ptr, scene="id:%d" % self.song.scenes[1]._live_ptr)
        self.assertEqual(self.bass.clip_slots[1].calls, ["fire"])
        self.assertEqual(self.ok("clip", "get", clip_id=self.clip._live_ptr)["name"], "Riff")
        self.ok("session", "stop_clip", clip_id=self.clip._live_ptr)
        self.assertEqual(self.bass.clip_slots[1].calls, ["fire", "stop"])
        self.ok("device", "set_chain", chain_id=self.chain._live_ptr, mute=True)
        self.assertTrue(self.chain.mute)
        p = self.inner.parameters[1]
        d = self.ok("device", "set_param", param_id=p._live_ptr, value=0.7)
        self.assertEqual((p.value, d["v"], d["id"]), (0.7, 0.7, p._live_ptr))
        self.ok("device", "set_param", param_id=self.bass.mixer_device.volume._live_ptr, value=0.4)
        self.assertEqual(self.bass.mixer_device.volume.value, 0.4)

    def test_unknown(self):
        self.fails("session", "fire_scene", "bad_scene", scene="id:5")
        self.fails("session", "fire_clip", "bad_scene", track=0, scene="id:x")
        self.fails("clip", "get", "no_clip", clip_id=5)
        self.fails("clip", "get", "no_clip", clip_id="x")
        self.fails("device", "set_chain", "bad_chain", chain_id=5, mute=True)
        self.fails("device", "set_param", "bad_param", param_id=5, value=0)

    def test_a_deleted_one_is_not_found_again(self):
        n, p = self.inner._live_ptr, self.inner.parameters[1]._live_ptr
        self.ok("device", "params", device_id=n)
        self.ok("device", "set_param", param_id=p, value=0.7)
        self.chain.delete_device(0)
        self.fails("device", "params", "bad_device", device_id=n)
        self.fails("device", "set_param", "bad_param", param_id=p, value=0.7)

    def walks(self):
        """How often all of the Set was gone through, by name."""
        seen = {}
        for name in ("all_devices", "_all_clips", "_all_params", "_all_chains"):
            real = getattr(common, name)
            self.addCleanup(setattr, common, name, real)

            def counted(song, name=name, real=real):
                seen[name] = seen.get(name, 0) + 1
                return real(song)
            setattr(common, name, counted)
        return seen

    def test_what_is_gone_is_searched_once(self):
        self.listen(*TOPICS)
        self.set(track=0, device_id=self.inner._live_ptr, clip_id=self.clip._live_ptr, notes={"from": 0, "to": 4})
        self.got("own.clip")
        self.chain.delete_device(0)
        self.bass.clip_slots[1].delete_clip()
        seen = self.walks()
        self.got("own.clip", 40)
        self.assertEqual(seen, {"all_devices": 1, "_all_clips": 1})
        for _ in range(50):
            self.fails("device", "set_param", "bad_param", param_id=5, value=0.1, turn=True)
            self.fails("device", "set_chain", "bad_chain", chain_id=5, mute=True)
        self.assertEqual((seen["_all_params"], seen["_all_chains"]), (1, 1))

    def test_a_number_that_live_gives_again(self):
        self.fails("device", "params", "bad_device", device_id=77)
        new = Device("New")
        new._live_ptr = 77
        self.bass.devices.append(new)
        self.assertEqual(self.ok("device", "list", track=0)["devices"][-1]["id"], 77)
        self.assertEqual(self.ok("device", "params", device_id=77)["name"], "New")

    def test_another_set_forgets_all(self):
        self.listen(*TOPICS)
        n = self.inner._live_ptr
        self.set(track=0, device_id=n, clip_id="playing", window={"track": 0, "scene": 0}, notes={"from": 0, "to": 4})
        self.fails("device", "params", "bad_device", device_id=77)
        self.got("own.device")
        self.song = LomSong()
        self.song.tracks[0].devices = [Device("Other")]
        self.song.tracks[0].devices[0]._live_ptr = 77
        self.events = []
        self.got("own.device", 12)
        self.assertEqual(sorted(t for t, d in self.events if d is None), ["own.device", "own.track", "own.window"])
        self.fails("device", "params", "bad_device", device_id=n)
        self.assertEqual(self.ok("device", "params", device_id=77)["name"], "Other")
        self.assertEqual(self.ok("own", "set", device_id="selected")["window"], None)

    def test_the_second_time_nothing_is_searched(self):
        self.ok("clip", "get", clip_id=self.clip._live_ptr)
        tracks, self.song.tracks = self.song.tracks, None      # a search would fail
        self.assertEqual(self.ok("clip", "get", clip_id=self.clip._live_ptr)["name"], "Riff")
        self.song.tracks = tracks


if __name__ == "__main__":
    unittest.main()
