"""Commands for a second surface: clips, notes, devices, tracks. All by number."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import LOG, Chain, Clip, Device, Note, Pad, Slot, steps, with_live  # noqa: E402
from test_lom_namespaces import Base  # noqa: E402


class SurfaceCase(Base):
    def setUp(self):
        super().setUp()
        self.live = with_live(self)
        self.browser = self.live.Application.get_application().browser
        self.bass, self.keys, self.audio = self.song.tracks
        self.clip = Clip("Riff")
        self.clip.notes = [Note(1, 60, 0.0), Note(2, 64, 1.0), Note(3, 67, 2.5)]
        self.bass.clip_slots[1] = Slot(self.clip)
        self.loop = Clip("Loop", midi=False)
        self.audio.clip_slots[0] = Slot(self.loop)
        self.view = self.song.view
        self.view.selected_track = self.keys       # on the Push
        self.id = {"clip_id": self.clip._live_ptr}

    def tick(self, n=1):
        for _ in range(n):
            self.hub.tick()

    def one_step(self):
        self.assertEqual(len(steps()), 1, steps())


class SessionTest(SurfaceCase):
    def test_copy_clip_over_another(self):
        self.keys.clip_slots[2] = Slot(Clip("Old"))
        self.ok("session", "copy_clip", track=0, scene=1, to_track=1, to_scene=2)
        self.assertEqual(self.keys.clip_slots[2].clip.name, "Riff")
        self.one_step()
        to = {"to_track": "id:%d" % self.keys._live_ptr, "to_scene": "id:%d" % self.song.scenes[0]._live_ptr}
        self.ok("session", "copy_clip", **dict(self.id, **to))
        self.assertEqual(self.keys.clip_slots[0].clip.name, "Riff")

    def test_copy_clip_refusals(self):
        self.fails("session", "copy_clip", "no_clip", track=0, scene=0, to_track=1, to_scene=0)
        self.fails("session", "copy_clip", "wrong_track_kind", track=0, scene=1, to_track=2, to_scene=1)
        self.fails("session", "copy_clip", "bad_scene", track=0, scene=1, to_track=1, to_scene=9)
        self.fails("session", "copy_clip", "bad_target", track=0, scene=1, to_track=0, to_scene=1)
        self.keys.clip_slots[0].is_group_slot = True
        self.fails("session", "copy_clip", "bad_target", track=0, scene=1, to_track=1, to_scene=0)
        self.keys.is_frozen = True
        self.fails("session", "copy_clip", "track_frozen", track=0, scene=1, to_track=1, to_scene=1)
        self.assertEqual(steps(), [])

    def test_duplicate_clip_makes_a_scene_when_all_is_full(self):
        self.assertEqual(self.ok("session", "duplicate_clip", track=0, scene=1), {"scene": 2})
        scene = self.view.selected_scene
        self.assertEqual(self.ok("session", "duplicate_clip", track=0, scene=2), {"scene": 3})
        self.assertEqual(len(self.song.scenes), 4)
        self.assertIs(self.view.selected_scene, scene)
        self.fails("session", "duplicate_clip", "no_clip", track=0, scene=0)

    def test_new_picks_the_next_empty_slot(self):
        self.bass.playing_slot_index = 1
        self.assertEqual(self.ok("session", "new", track=0),
                         {"scene": 2, "scene_id": self.song.scenes[2]._live_ptr, "track_id": self.bass._live_ptr})
        self.assertEqual(self.bass.calls, ["stop_all_clips"])
        for s in self.bass.clip_slots[2:]:
            s.clip = Clip("x")
        self.assertEqual(self.ok("session", "new", track=0)["scene"], 3)
        self.assertEqual(len(self.song.scenes), 4)
        self.assertIs(self.view.selected_scene, self.song.scenes[0])
        self.fails("session", "new", "bad_track", track="master")

    def test_duplicate_scene_by_number_keeps_the_selection(self):
        s = self.song.scenes[1]
        self.view.selected_scene = self.song.scenes[2]
        d = self.ok("session", "duplicate_scene", scene="id:%d" % s._live_ptr)
        self.assertEqual(d, {"scene": 2, "id": self.song.scenes[2]._live_ptr})
        self.assertEqual(self.view.selected_scene.name, "Chorus")
        self.ok("session", "delete_scene", scene="id:%d" % s._live_ptr)
        self.assertNotIn(s, self.song.scenes)
        self.fails("session", "delete_scene", "bad_scene", scene="id:%d" % s._live_ptr)


class RecordTest(SurfaceCase):
    def rec(self, **k):
        return self.ok("session", "record", **dict({"track": 0, "scene": 0}, **k))

    def test_an_empty_slot_records(self):
        self.bass.implicit_arm = True
        self.assertEqual(self.rec(), {"does": "record"})
        self.assertEqual(self.bass.clip_slots[0].calls, ["fire"])

    def test_with_a_length(self):
        self.bass.arm = True
        calls = self.bass.clip_slots[0].calls
        self.rec(length=8)
        self.assertEqual(calls.pop(), ("fire", 8.0, None))
        self.rec(length=2)                      # not on the next bar, else it records four beats
        self.assertEqual(calls.pop(), ("fire", 2.0, 7))
        self.song.clip_trigger_quantization = 1  # eight bars
        self.rec(length=8)
        self.assertEqual(calls.pop(), ("fire", 8.0, 4))
        self.fails("session", "record", "bad_arg", track=0, scene=0, length=-1)

    def test_live_makes_a_bar_of_it_and_we_the_length(self):
        self.bass.arm = True
        self.rec(length=2)
        self.tick(3)
        c = Clip("new")
        self.bass.clip_slots[0].clip = c
        c.is_recording = True
        self.tick(3)
        self.assertEqual(c.loop_end, 4.0)
        c.is_recording = False
        self.tick()
        self.assertEqual((c.loop_end, c.end_marker), (2.0, 2.0))
        c.loop_end = 3.0                        # the user, later
        self.tick(3)
        self.assertEqual(c.loop_end, 3.0)

    def test_not_armed(self):
        self.fails("session", "record", "not_armed", track=0, scene=0)
        self.assertEqual(self.bass.clip_slots[0].calls, [])

    def test_only_an_empty_slot(self):
        self.bass.arm = self.clip.is_playing = True
        self.fails("session", "record", "slot_taken", track=0, scene=1, only_empty=True)
        self.assertEqual((self.bass.clip_slots[1].calls, self.song.session_record), ([], False))
        self.assertEqual(self.rec(only_empty=True), {"does": "record"})

    def test_again_while_it_records_ends_the_recording(self):
        self.bass.arm = self.clip.is_recording = True
        self.assertEqual(self.rec(scene=1), {"does": "end"})
        self.assertEqual(self.bass.clip_slots[1].calls, ["fire"])

    def test_a_clip_overdubs(self):
        self.bass.arm = self.clip.is_playing = True
        self.assertEqual(self.rec(scene=1), {"does": "overdub"})
        self.assertEqual((self.song.session_record, self.clip.is_overdubbing), (True, True))
        self.assertEqual(self.rec(scene=1), {"does": "stop"})
        self.assertEqual((self.song.session_record, self.clip.is_overdubbing), (False, False))
        self.assertEqual(self.bass.clip_slots[1].calls, [])
        self.audio.arm = True
        self.fails("session", "record", "wrong_clip_kind", track=2, scene=0)

    def test_overdub_while_another_track_records(self):
        self.bass.arm = self.clip.is_playing = self.song.session_record = True
        self.clip.is_overdubbing = self.clip.is_recording = False
        self.assertEqual(self.rec(scene=1), {"does": "overdub"})

    def test_overdub_waits_until_the_clip_plays(self):
        self.bass.arm = True
        self.assertEqual(self.rec(scene=1), {"does": "overdub"})
        self.tick(2)                            # Live does not show the start at once
        self.bass.clip_slots[1].is_triggered = True
        self.tick(80)                           # eight bars
        self.assertEqual((self.bass.clip_slots[1].calls, self.song.session_record), (["fire"], False))
        self.clip.is_playing = True
        self.tick()
        self.assertTrue(self.clip.is_overdubbing)

    def test_overdub_of_a_clip_that_never_starts(self):
        self.bass.arm = True
        self.rec(scene=1)
        self.tick(30)
        self.clip.is_playing = True             # much later, by hand
        self.tick()
        self.assertFalse(self.clip.is_overdubbing)

    def test_overdub_said_again_before_the_clip_plays(self):
        self.bass.arm = True
        self.rec(scene=1)
        self.bass.clip_slots[1].is_triggered = True
        self.assertEqual(self.rec(scene=1), {"does": "stop"})
        self.clip.is_playing = True
        self.tick(2)
        self.assertFalse(self.song.session_record)

    def test_overdub_records_nothing_on_the_track_of_the_push(self):
        """Live's switch records a new clip on each track that is armed and has an empty slot in the scene."""
        self.bass.arm = self.clip.is_playing = self.keys.implicit_arm = True
        self.rec(scene=1)
        self.assertFalse(self.keys.clip_slots[0].has_clip)
        self.assertTrue(self.keys.implicit_arm)


class ClipSetTest(SurfaceCase):
    def test_new_names(self):
        self.ok("clip", "set", start=1, end=3, signature=[3, 8], **self.id)
        c = self.clip
        self.assertEqual((c.start_marker, c.end_marker, c.signature_numerator, c.signature_denominator), (1.0, 3.0, 3, 8))
        self.ok("clip", "set", clip_id=self.loop._live_ptr, pitch=5, fine=-20)
        self.assertEqual((self.loop.pitch_coarse, self.loop.pitch_fine), (5, -20))

    def test_both_ends_move_in_the_right_order(self):
        self.ok("clip", "set", loop_start=8, loop_end=12, **self.id)
        self.assertEqual((self.clip.loop_start, self.clip.loop_end), (8.0, 12.0))
        self.ok("clip", "set", loop_start=0, loop_end=4, start=16, end=20, **self.id)
        self.assertEqual((self.clip.loop_start, self.clip.loop_end, self.clip.start_marker), (0.0, 4.0, 16.0))

    def test_what_live_refuses(self):
        r = self.call("clip", "set", start=9, **self.id)
        self.assertEqual((r["error"], r["data"]), ("refused", {"name": "start", "changed": []}))
        self.fails("clip", "set", "failed", start_marker=9, **self.id)     # as before 0.7.0
        self.fails("clip", "set", "bad_arg", signature=4, **self.id)
        self.fails("clip", "set", "wrong_clip_kind", pitch=1, **self.id)


class NotesEditTest(SurfaceCase):
    def edit(self, **k):
        return self.ok("clip", "edit_notes", **dict(self.id, **k))

    def test_add_change_and_remove_in_one_step(self):
        d = self.edit(add=[{"pitch": 72, "start": 3, "length": 0.5, "velocity": 90, "chance": 0.5}],
                      change=[{"id": 2, "start": 1.1, "velocity": 20, "mute": True}], remove=[1])
        self.assertEqual(d, {"added": [4]})
        self.assertEqual([(n.note_id, n.pitch, n.start_time, n.velocity, n.mute, n.probability) for n in self.clip.notes],
                         [(2, 64, 1.1, 20.0, True, 1.0), (3, 67, 2.5, 100.0, False, 1.0), (4, 72, 3.0, 90.0, False, 0.5)])
        self.one_step()

    def test_all_or_nothing(self):
        before = list(self.clip.notes)
        good = [{"pitch": 72, "start": 3}]
        for k in ({"add": good, "remove": [99]}, {"add": good, "change": [{"id": 99, "pitch": 1}]}):
            self.fails("clip", "edit_notes", "bad_note", **dict(self.id, **k))
        for k in ({"add": [{"pitch": 128, "start": 3}]}, {"add": [{"start": 3}]}, {"add": 5}, {"change": [{"id": 1}]},
                  {"add": good, "change": [{"id": 1, "velocity": "x"}]}, {"change": [{"id": 1, "length": 0}]},
                  {"change": [{"id": 1, "pitch": 3}], "remove": [1]}, {"change": [{"pitch": 3}]}):
            self.fails("clip", "edit_notes", "bad_arg", **dict(self.id, **k))
        self.fails("clip", "edit_notes", "no_changes", **self.id)
        self.fails("clip", "edit_notes", "wrong_clip_kind", clip_id=self.loop._live_ptr, remove=[1])
        self.assertEqual((self.clip.notes, steps()), (before, []))

    def test_live_refuses_halfway(self):
        self.clip.add_new_notes = lambda specs: 1 / 0
        self.song.can_undo = True
        self.fails("clip", "edit_notes", "failed", add=[{"pitch": 72, "start": 3}], remove=[1], **self.id)
        self.assertEqual(self.song.calls, ["undo"])

    def test_copy_notes(self):
        self.ok("clip", "copy_notes", **dict(self.id, **{"from": 0, "to": 2, "at": 4}))
        self.assertEqual([(n.pitch, n.start_time) for n in self.clip.notes[3:]], [(60, 4.0), (64, 5.0)])
        self.ok("clip", "copy_notes", **dict(self.id, **{"from": 0, "to": 2, "at": 8, "pitch": 64}))
        self.assertEqual([(n.pitch, n.start_time) for n in self.clip.notes[5:]], [(64, 9.0)])
        self.fails("clip", "copy_notes", "bad_arg", **dict(self.id, **{"from": 2, "to": 2, "at": 4}))

    def test_double_quantize_transpose(self):
        self.clip.looping = False
        self.ok("clip", "double", **self.id)
        self.ok("clip", "quantize", grid=5, amount=0.5, **self.id)
        self.ok("clip", "quantize", grid=5, pitch=60, **self.id)
        self.assertEqual(self.clip.calls, ["duplicate_loop", ("quantize", 5, 0.5), ("quantize_pitch", 60, 5, 1.0)])
        self.fails("clip", "double", "wrong_clip_kind", clip_id=self.loop._live_ptr)
        self.ok("clip", "transpose", by=12, **self.id)
        self.ok("clip", "transpose", by=-1, pitches=[72], **self.id)
        self.assertEqual([n.pitch for n in self.clip.notes], [71, 76, 79])
        self.fails("clip", "transpose", "bad_arg", by=60, **self.id)       # one would leave the keyboard
        self.assertEqual([n.pitch for n in self.clip.notes], [71, 76, 79])
        self.ok("clip", "transpose", by=3, clip_id=self.loop._live_ptr)
        self.assertEqual(self.loop.pitch_coarse, 3)

    def test_clear_automation(self):
        vol, pan = self.bass.mixer_device.volume, self.bass.mixer_device.panning
        self.clip.envelopes = [vol, pan]
        self.ok("clip", "clear_automation", param_id=vol._live_ptr, **self.id)
        self.assertEqual(self.clip.envelopes, [pan])
        self.ok("clip", "clear_automation", **self.id)
        self.assertEqual(self.clip.envelopes, [])


class ConvertTest(SurfaceCase):
    def test_the_selection_comes_back_also_when_live_takes_seconds(self):
        self.ok("clip", "convert", clip_id=self.loop._live_ptr, kind="drums")
        self.tick(20)
        self.live.Conversions.arrive(self.song)
        self.assertEqual(self.view.selected_track.name, "MIDI")
        self.tick()
        self.assertIs(self.view.selected_track, self.keys)

    def test_at_once(self):
        self.ok("clip", "convert", clip_id=self.loop._live_ptr, kind="simpler")
        self.assertIs(self.view.selected_track, self.keys)

    def test_what_the_user_picks_meanwhile_stays(self):
        self.ok("clip", "convert", clip_id=self.loop._live_ptr, kind="melody")
        self.view.selected_track = self.audio
        self.tick(3)
        self.assertIs(self.view.selected_track, self.audio)
        self.live.Conversions.arrive(self.song)
        self.tick()
        self.assertIs(self.view.selected_track, self.audio)

    def test_by_track_and_scene_as_before(self):
        self.ok("clip", "convert", track=2, scene=0, kind="simpler")
        self.tick(3)
        self.assertEqual(self.view.selected_track.name, "MIDI")


class DeviceTest(SurfaceCase):
    def setUp(self):
        super().setUp()
        self.a, self.b, self.c = Device("A"), Device("B"), Device("C")
        self.chain = Chain("one", [self.a, self.b])
        self.rack = Device("Rack", chains=[self.chain])
        self.bass.devices = [self.rack, self.c]

    def names(self, holder):
        return [d.name for d in holder.devices]

    def test_move_and_delete_by_number(self):
        self.assertEqual(self.ok("device", "move", device_id=self.a._live_ptr, by=1), {"index": 1})
        self.assertEqual(self.names(self.chain), ["B", "A"])
        self.assertEqual(self.ok("device", "move", device_id=self.a._live_ptr, by=-1), {"index": 0})
        self.assertEqual(self.names(self.chain), ["A", "B"])
        self.assertEqual(self.ok("device", "move", device_id=self.a._live_ptr, by=-1), {"index": 0})   # the first
        self.b.stuck = True
        self.fails("device", "move", "refused", device_id=self.b._live_ptr, by=-1)
        self.fails("device", "move", "bad_arg", device_id=self.a._live_ptr, by=2)
        self.ok("device", "delete", device_id=self.a._live_ptr)
        self.ok("device", "delete", device_id=self.c._live_ptr)
        self.assertEqual((self.names(self.chain), self.names(self.bass)), (["B"], ["Rack"]))
        self.ok("device", "set_active", device_id=self.b._live_ptr, on=False)
        self.assertEqual(self.b.parameters[0].value, 0.0)

    def test_reset_param(self):
        p = self.a.parameters[1]
        p.value = 0.9
        d = self.ok("device", "reset_param", param_id=p._live_ptr)
        self.assertEqual((p.value, d["v"]), (0.5, 0.5))
        self.fails("device", "reset_param", "refused", device_id=self.a._live_ptr, index=2)    # a list: no start value
        p.is_enabled = False
        self.fails("device", "reset_param", "param_disabled", param_id=p._live_ptr)

    def test_chain_volume(self):
        self.ok("device", "set_chain", chain_id=self.chain._live_ptr, volume=0.4, pan=-3)
        m = self.chain.mixer_device
        self.assertEqual((m.volume.value, m.panning.value), (0.4, -1.0))
        self.fails("device", "set_chain", "bad_arg", chain_id=self.chain._live_ptr, volume="x", mute=True)
        self.assertFalse(self.chain.mute)

    def test_drum_pads(self):
        kick, hat, none = Pad(36, "Kick"), Pad(42, "Hat"), Pad(43, "")
        kick.chains, hat.chains, none.chains = [Chain("k")], [Chain("h")], []
        kit = Device("Kit", drum_pads=[kick, hat, none])
        self.chain.devices.append(kit)
        n = {"device_id": kit._live_ptr}
        ps = self.ok("notes", "drum_pads", **n)["pads"]
        self.assertEqual([(p["note"], p["name"], p["color"], p["chain_id"]) for p in ps],
                         [(36, "Kick", 5, kick.chains[0]._live_ptr), (42, "Hat", 5, hat.chains[0]._live_ptr), (43, "", None, None)])
        self.ok("notes", "copy_drum_pad", **dict(n, **{"from": 36, "to": 43}))
        self.assertEqual(none.name, "Kick")
        none.chains = []
        self.fails("notes", "copy_drum_pad", "bad_pad", **dict(n, **{"from": 43, "to": 36}))
        self.fails("notes", "copy_drum_pad", "bad_pad", **dict(n, **{"from": 36, "to": 128}))
        self.fails("notes", "clear_drum_pad", "bad_pad", note=43, **n)
        del LOG[:]
        self.ok("notes", "clear_drum_pad", note=42, **n)
        self.assertEqual((hat.chains, len(steps())), ([], 1))
        self.ok("notes", "pad_to_track", note=36, **n)
        self.assertIs(self.view.selected_track, self.keys)


class TrackTest(SurfaceCase):
    def test_reset(self):
        m = self.bass.mixer_device
        m.volume.value, m.panning.value, m.sends[1].value = 0.1, 0.5, 0.7
        for what in ("volume", "pan", "send:1"):
            self.ok("track", "reset", track=0, what=what)
        self.assertEqual((m.volume.value, m.panning.value, m.sends[1].value), (0.85, 0.0, 0.0))
        for what in ("send:9", "name", None, "send:x"):
            self.fails("track", "reset", "bad_arg", track=0, what=what)

    def test_create_after(self):
        d = self.ok("track", "create", kind="midi", after="id:%d" % self.bass._live_ptr)
        self.assertEqual((self.song.tracks[1]._live_ptr, d["id"], d["tracks"]), (d["id"], d["id"], 4))
        self.assertIs(self.view.selected_track, self.keys)
        d = self.ok("track", "create", kind="audio", after="return:0")       # behind all others
        self.assertEqual(self.song.tracks[-1]._live_ptr, d["id"])
        d = self.ok("track", "create", kind="return", after="master")
        self.assertEqual(self.song.return_tracks[-1]._live_ptr, d["id"])
        self.assertIs(self.view.selected_track, self.keys)
        self.ok("track", "create", kind="midi")                              # as before: Live selects it
        self.assertIsNot(self.view.selected_track, self.keys)


class TransportTest(SurfaceCase):
    def test_set_and_topic(self):
        self.assertEqual(sorted(self.ok("transport", "set", automation=True, record_quantize=5, swing=0.3)["changed"]),
                         ["automation", "record_quantize", "swing"])
        d = self.ok("transport", "get")
        self.assertEqual((d["automation"], d["record_quantize"], d["swing"], d["count_in"], d["automation_overridden"]),
                         (True, 5, 0.3, 1, False))
        self.fails("transport", "set", "bad_arg", record_quantize=9)

    def test_refused(self):
        r = self.call("transport", "set", metronome=True, count_in=2)
        self.assertEqual((r["error"], r["data"]), ("refused", {"name": "count_in", "changed": ["metronome"]}))

    def test_restore_automation(self):
        self.song.re_enable_automation_enabled = True
        self.assertTrue(self.ok("transport", "get")["automation_overridden"])
        self.ok("transport", "restore_automation")
        self.assertFalse(self.song.re_enable_automation_enabled)


if __name__ == "__main__":
    unittest.main()
