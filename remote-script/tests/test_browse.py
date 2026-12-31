"""Live's browser one folder at a time, and loading at a place."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Chain, Device, Item, Pad, steps  # noqa: E402
from test_surface import SurfaceCase  # noqa: E402
from PushHack.ns import load  # noqa: E402


class BrowseTest(SurfaceCase):
    def setUp(self):
        super().setUp()
        self.synth, self.eq = Device("Synth"), Device("EQ")
        self.eq.type = 2
        self.bass.devices = [self.synth, self.eq]
        self.keys.devices = [Device("Piano"), Device("Hall")]
        self.keys.view.selected_device = self.keys.devices[0]

    def open(self, *names):
        d = self.ok("browser", "open")
        for n in names:
            d = self.ok("browser", "open", item=next(i["item"] for i in d["items"] if i["name"] == n))
        return d

    def item(self, *names):
        return next(i["item"] for i in self.open(*names[:-1])["items"] if i["name"] == names[-1])

    def names(self):
        return [d.name for d in self.bass.devices]

    def test_open(self):
        d = self.open()
        self.assertEqual((d["item"], d["name"], d["total"]), (None, "", 5))
        self.assertEqual([(i["key"], i["name"]) for i in d["items"]],
                         [("sounds", "Sounds"), ("audio_effects", "Audio Effects"), ("plugins", "Plug-Ins"),
                          ("samples", "Samples"), ("user_folders", "My Folder")])
        d = self.open("Sounds", "Bass")
        self.assertEqual((d["name"], d["total"]), ("Bass", 2))
        self.assertEqual({k: v for k, v in d["items"][0].items() if k != "item"},
                         {"name": "Wobble.adg", "folder": False, "loadable": True, "device": False, "kind": "preset"})
        d = self.open("Audio Effects")
        self.assertEqual([(i["name"], i["folder"], i["device"]) for i in d["items"]],
                         [("Echo", True, True), ("Amp", False, True), ("Late", False, True)])   # Echo has presets

    def test_kinds(self):
        def kinds(*names):
            return [i.get("kind") for i in self.open(*names)["items"]]
        self.assertEqual(kinds(), [None] * 5)
        self.assertEqual(kinds("Audio Effects"), ["audio_effect"] * 3)
        self.assertEqual(kinds("Samples")[0], "sample")
        self.assertEqual(kinds("Plug-Ins"), [None])
        self.assertEqual(kinds("Plug-Ins", "Maker"), ["plugin"])
        for uri, kind in (("query:Synths#Operator", "instrument"), ("query:M4L#Max%20MIDI%20Effect:X", "midi_effect"),
                          ("query:LivePacks#1:X", None)):
            self.assertEqual(load.kind_of(Item("X", what="effect").at(uri)), kind)
        self.assertEqual(load.kind_of(Item("A.alc", what="clip")), "clip")

    def test_pages(self):
        n = self.item("Samples")
        self.assertEqual(len(self.ok("browser", "open", item=n)["items"]), 100)
        opened = self.browser.samples.opened
        d = self.ok("browser", "open", item=n, offset=200, count=100)
        self.assertEqual((len(d["items"]), d["items"][0]["name"], d["total"]), (50, "s200.wav", 250))
        self.assertEqual(self.browser.samples.opened, opened)       # read once
        self.fails("browser", "open", "bad_arg", item=n, offset=-1)

    def test_looks_once_for_presets_below_a_device(self):
        """A look costs Live 0.7 ms, and there are 52 effects."""
        self.open("Audio Effects")
        echo = self.browser.audio_effects.children[0]
        looked = echo.opened
        self.open("Audio Effects")
        self.assertEqual(echo.opened, looked)

    def test_old_numbers_are_gone(self):
        n = self.item("Sounds")
        for _ in range(512):
            self.ok("browser", "open", item=n)
        self.fails("browser", "open", "gone", item=n)
        self.fails("browser", "preview", "gone", item=99999999)

    def test_preview(self):
        self.ok("browser", "preview", item=self.item("Samples", "s1.wav"))
        self.ok("browser", "preview_stop")
        self.assertEqual(self.browser.previewed, ["s1.wav", None])

    def load(self, *names, **k):
        return self.ok("browser", "load_on", item=self.item(*names), track=0, **k)

    def comes_back(self):
        self.assertIs(self.view.selected_track, self.keys)
        self.assertIs(self.keys.view.selected_device, self.keys.devices[0])
        self.assertEqual(self.bass.view.device_insert_mode, 0)

    def test_load_at_a_place(self):
        d = self.load("Audio Effects", "Amp")
        self.assertEqual((self.names(), d), (["Synth", "EQ", "Amp"],
                         {"device_id": self.bass.devices[2]._live_ptr, "track_id": self.bass._live_ptr, "track": 0,
                          "placed": True}))
        self.load("Audio Effects", "Echo", after=self.synth._live_ptr)
        self.assertEqual(self.names(), ["Synth", "Echo", "EQ", "Amp"])
        self.load("Audio Effects", "Echo", before=self.eq._live_ptr)
        self.assertEqual(self.names(), ["Synth", "Echo", "Echo", "EQ", "Amp"])
        self.load("Sounds", "Bass", "Wobble.adg", replace=self.synth._live_ptr)
        self.assertEqual(self.names(), ["Wobble", "Echo", "Echo", "EQ", "Amp"])
        self.comes_back()
        self.assertEqual(len(steps()), 4)

    def test_load_on_the_track_of_the_push(self):
        self.view.selected_track = self.bass
        self.bass.view.selected_device = self.eq
        self.load("Audio Effects", "Amp")
        self.assertIs(self.view.selected_track, self.bass)
        self.assertIs(self.bass.view.selected_device, self.eq)

    def test_load_on_a_pad(self):
        kick = Pad(36, "Kick")
        kick.chains = [Chain("k")]
        kit = Device("Kit", drum_pads=[Pad(35), kick])
        kit.view.selected_drum_pad = kit.drum_pads[0]
        self.bass.devices = [Device("Outer", chains=[Chain("c", [kit])])]
        d = self.load("Samples", "s3.wav", pad=36)
        self.assertEqual((kick.name, d["device_id"]), ("s3", kick.chains[0].devices[0]._live_ptr))
        self.assertIs(kit.view.selected_drum_pad, kit.drum_pads[0])
        self.fails("browser", "load_on", "bad_pad", item=self.item("Samples", "s3.wav"), track=0, pad=99)

    def test_a_track_of_another_kind(self):
        """Live makes a new track for an instrument when the own one is audio. Then nothing goes away."""
        self.audio.devices = [Device("Comp"), Device("Rack", chains=[Chain("c", [Device("Inner")])])]
        wobble = self.item("Sounds", "Bass", "Wobble.adg")
        for n in (self.audio.devices[0], self.audio.devices[1].chains[0].devices[0]):
            d = self.ok("browser", "load_on", item=wobble, track=2, replace=n._live_ptr)
            new = self.song.tracks[-1]
            self.assertEqual(d, {"device_id": new.devices[0]._live_ptr, "track_id": new._live_ptr,
                                 "track": len(self.song.tracks) - 1, "placed": False})
        self.assertEqual([x.name for x in self.audio.devices], ["Comp", "Rack"])
        self.assertEqual(len(self.audio.devices[1].chains[0].devices), 1)
        self.comes_back()

    def test_replace_in_a_rack(self):
        inner = Device("Inner")
        chain = Chain("c", [inner, Device("Last")])
        self.bass.devices.append(Device("Rack", chains=[chain]))
        self.assertTrue(self.load("Audio Effects", "Amp", replace=inner._live_ptr)["placed"])
        self.assertEqual([x.name for x in chain.devices], ["Amp", "Last"])

    def test_it_lands_in_another_chain(self):
        inner = Device("Inner")
        chain = Chain("c", [inner])
        self.bass.devices.append(Device("Rack", chains=[chain]))
        self.browser.load_item = lambda item: self.bass.devices.append(Device("Amp"))
        d = self.load("Audio Effects", "Amp", replace=inner._live_ptr)
        self.assertEqual((d["placed"], d["track"]), (False, 0))
        self.assertEqual(chain.devices, [inner])

    def test_a_preset_for_the_same_device(self):
        """Live loads it into the device: no new number, and nothing to delete."""
        d = self.load("Sounds", "Bass", "Warm.adv", replace=self.synth._live_ptr)
        self.assertEqual((self.names(), d["device_id"], d["placed"]), (["Warm", "EQ"], self.synth._live_ptr, True))

    def test_an_instrument_that_is_there_already(self):
        """Live loads it into the one that is there."""
        self.browser.sounds.children[0].children[1].at("query:Synths#Synth").is_device = True
        warm = self.item("Sounds", "Bass", "Warm.adv")
        self.synth.name, self.synth.type = "Warm", 1
        for k in ({}, {"replace": self.synth._live_ptr}):
            d = self.ok("browser", "load_on", item=warm, track=0, **k)
            self.assertEqual((d["device_id"], d["placed"]), (self.synth._live_ptr, True))

    def test_a_sample_on_an_audio_track(self):
        self.view.selected_scene = self.song.scenes[0]      # Loop is there: Live would write over it
        s7 = self.item("Samples", "s7.wav")
        d = self.ok("browser", "load_on", item=s7, track=2)
        slots = self.audio.clip_slots
        self.assertEqual(d, {"device_id": None, "track_id": self.audio._live_ptr, "track": 2, "placed": True,
                             "scene": 1, "clip_id": slots[1].clip._live_ptr})
        self.assertIs(slots[0].clip, self.loop)
        self.assertEqual(self.ok("browser", "load_on", item=s7, track=2, scene=0)["scene"], 0)      # it was asked for
        self.assertEqual(slots[0].clip.name, "s7")
        self.ok("browser", "load_on", item=s7, track=2)
        self.assertEqual(self.ok("browser", "load_on", item=s7, track=2)["scene"], 3)               # a new scene
        self.assertIs(self.view.selected_scene, self.song.scenes[0])
        self.comes_back()

    def test_replace_an_effect_by_what_goes_elsewhere(self):
        """Live puts an instrument in the place of the synth, a preset into it, a MIDI effect before it."""
        self.browser.sounds.children[0]._children.append(Item("Arp", what="midi"))
        for what, there in (("Warm.adv", ["Warm", "EQ"]), ("Wobble.adg", ["Wobble", "EQ"]), ("Arp", ["Arp", "Wobble", "EQ"])):
            d = self.load("Sounds", "Bass", what, replace=self.eq._live_ptr)
            self.assertEqual((self.names(), d["placed"]), (there, False))
            self.assertEqual(d["device_id"], self.bass.devices[0]._live_ptr)
        self.comes_back()

    def test_beside_but_it_took_the_place_of_another(self):
        arp = Device("Arp")
        arp.type = 4
        self.bass.devices.insert(0, arp)
        d = self.load("Sounds", "Bass", "Wobble.adg", replace=arp._live_ptr)
        self.assertEqual((self.names(), d["placed"]), (["Arp", "Wobble", "EQ"], False))
        d = self.load("Sounds", "Bass", "Wobble.adg", after=self.bass.devices[1]._live_ptr)    # took its place
        self.assertEqual((self.names(), d["placed"]), (["Arp", "Wobble", "EQ"], False))
        d = self.load("Sounds", "Bass", "Wobble.adg", after=self.eq._live_ptr)
        self.assertEqual((self.names(), d["placed"]), (["Arp", "Wobble", "EQ"], False))

    def test_the_same_preset_of_the_synth_once_more(self):
        self.synth.name = "Warm"
        d = self.load("Sounds", "Bass", "Warm.adv", replace=self.eq._live_ptr)
        self.assertEqual((self.names(), d["device_id"], d["placed"]), (["Warm", "EQ"], self.synth._live_ptr, False))

    def kit(self, *pads):
        kit = Device("Kit", chains=[c for p in pads for c in p.chains], drum_pads=list(pads))
        self.bass.devices = [kit]
        return kit

    def pad(self, note, *devices):
        p = Pad(note)
        p.chains = [Chain("Pad %d" % note, list(devices))] if devices else []
        return p

    def test_a_sample_on_a_pad_that_live_shows_late(self):
        """The new chain is in the rack, but the pad has the old one still."""
        for what in ((Device("Snare"),), ()):
            pad = self.pad(38, *what)
            pad.is_behind = True
            self.kit(self.pad(36, Device("Kick")), pad)
            d = self.load("Samples", "s3.wav", pad=38)
            self.assertTrue(d["placed"])
            self.assertEqual(self.bass.devices[0].chains[-1].devices[0]._live_ptr, d["device_id"])

    def test_a_sample_on_a_pad_with_a_rack(self):
        """Seen on a Push with the 808 Core Kit: Live puts it into that rack, a level deeper."""
        rack = lambda name: Device(name, chains=[Chain(name, [Device("Synth")])])
        self.kit(self.pad(36, rack("Kick")), self.pad(38, rack("Snare")))
        self.assertTrue(self.load("Samples", "s3.wav", pad=38)["placed"])

    def test_a_sample_in_the_rack_on_another_pad(self):
        rack = lambda name: Device(name, chains=[Chain(name, [Device("Synth")])])
        kit = self.kit(self.pad(36, rack("Kick")), self.pad(38, rack("Snare")))
        kit.view = type("V", (), {"selected_drum_pad": property(lambda v: kit.drum_pads[0], lambda v, p: None)})()
        self.assertFalse(self.load("Samples", "s3.wav", pad=38)["placed"])

    def test_a_sample_on_a_pad_with_a_simpler(self):
        old = Device("Old")
        old.class_name = "OriginalSimpler"
        self.kit(self.pad(36, Device("Kick")), self.pad(38, old))
        for _ in range(2):                                   # the same sample twice: nothing is new, nothing has a new name
            d = self.load("Samples", "s3.wav", pad=38)
            self.assertEqual((d["placed"], d["device_id"]), (True, old._live_ptr))

    def test_a_plugin_that_comes_later_on_a_pad(self):
        self.kit(self.pad(36, Device("Kick")))
        d = self.load("Plug-Ins", "Maker", "Reverb X", pad=36)
        self.assertEqual((d["placed"], d["device_id"]), (False, None))

    def test_a_sample_on_another_pad_than_we_said(self):
        kit = self.kit(self.pad(36), self.pad(38))
        kit.view = type("V", (), {"selected_drum_pad": property(lambda v: kit.drum_pads[0], lambda v, p: None)})()
        self.assertFalse(self.load("Samples", "s3.wav", pad=38)["placed"])

    def test_a_sample_beside_the_rack(self):
        kit = self.kit(self.pad(36), self.pad(38))
        kit.view = type("V", (), {"selected_drum_pad": property(lambda v: None, lambda v, p: None)})()
        self.assertFalse(self.load("Samples", "s3.wav", pad=38)["placed"])

    def test_an_instrument_in_a_rack_and_on_a_pad(self):
        inner, last = Device("Inner"), Device("Last")
        last.type = 2
        chain = Chain("c", [inner, last])
        self.bass.devices = [Device("Rack", chains=[chain])]
        d = self.load("Sounds", "Bass", "Wobble.adg", replace=inner._live_ptr)
        self.assertEqual(([x.name for x in chain.devices], d["placed"]), (["Wobble", "Last"], True))
        kick = Pad(36, "Kick")
        kick.chains = [Chain("k", [Device("Simpler"), Device("Dirt")])]
        kick.chains[0].devices[1].type = 2
        self.bass.devices = [Device("Kit", chains=kick.chains, drum_pads=[kick])]
        d = self.load("Audio Effects", "Amp", replace=kick.chains[0].devices[1]._live_ptr)
        self.assertEqual(([x.name for x in kick.chains[0].devices], d["placed"]), (["Simpler", "Amp"], True))

    def test_live_selects_what_it_loaded_some_ms_later(self):
        self.load("Audio Effects", "Amp")
        self.view.later()
        self.comes_back()
        self.view.selected_track = self.audio                # with no device to select again
        self.load("Audio Effects", "Amp")
        self.view.later()
        self.assertIs(self.view.selected_track, self.audio)

    def test_live_refuses_the_load(self):
        def refuse(item):
            raise RuntimeError("no")
        self.browser.load_item = refuse
        self.fails("browser", "load_on", "failed", item=self.item("Audio Effects", "Amp"), track=0, after=self.synth._live_ptr)
        self.assertEqual(self.names(), ["Synth", "EQ"])
        self.comes_back()

    def test_a_set_is_never_loaded(self):
        self.browser.sounds.children[0]._children.append(Item("Song.als", what="effect"))
        self.fails("browser", "load_on", "not_loadable", item=self.item("Sounds", "Bass", "Song.als"), track=0)
        self.fails("browser", "load", "not_loadable", name="Song", scope="sounds")
        self.assertEqual((self.names(), self.view.selected, steps()), (["Synth", "EQ"], [], []))

    def test_the_first_look_can_start_further_down(self):
        d = self.ok("browser", "open", offset=3)
        self.assertEqual(([i["name"] for i in d["items"]], d["total"]), (["Samples", "My Folder"], 5))

    def test_which_drum_rack(self):
        def kit(name):
            p = Pad(36, "")
            return Device(name, drum_pads=[p])
        one, two = kit("One"), kit("Two")
        self.bass.devices = [one, two, self.eq]
        self.load("Samples", "s3.wav", pad=36, device_id=two._live_ptr)
        self.assertEqual((one.drum_pads[0].name, two.drum_pads[0].name), ("", "s3"))
        s3 = self.item("Samples", "s3.wav")
        self.fails("browser", "load_on", "not_a_drum_rack", item=s3, track=0, pad=36, device_id=self.eq._live_ptr)
        self.fails("browser", "load_on", "bad_device", item=s3, track=1, pad=36, device_id=two._live_ptr)

    def test_a_plugin_that_comes_later(self):
        d = self.load("Audio Effects", "Late", replace=self.eq._live_ptr)
        self.assertEqual((d["device_id"], self.names()), (None, ["Synth", "EQ"]))   # nothing is lost
        self.comes_back()

    def test_refusals(self):
        amp = self.item("Audio Effects", "Amp")
        self.fails("browser", "load_on", "not_loadable", item=self.item("Sounds"), track=0)
        self.fails("browser", "load_on", "bad_device", item=amp, track=0, after=5)
        self.fails("browser", "load_on", "bad_device", item=amp, track=0, after=self.keys.devices[0]._live_ptr)
        self.fails("browser", "load_on", "bad_arg", item=amp, track=0, after=self.eq._live_ptr, before=self.eq._live_ptr)
        self.fails("browser", "load_on", "not_a_drum_rack", item=amp, track=0, pad=36)
        self.fails("browser", "load_on", "gone", item=99999, track=0)
        self.bass.is_frozen = True
        self.fails("browser", "load_on", "track_frozen", item=amp, track=0)
        self.assertEqual(self.names(), ["Synth", "EQ"])
        self.comes_back()


if __name__ == "__main__":
    unittest.main()
