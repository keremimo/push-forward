"""The named banks of own.device, with a made-up table in place of Live's."""
import copy
import os
import sys
import types
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from lom import Chain, Device, Param  # noqa: E402
from test_own import OwnCase  # noqa: E402
from PushHack.ns import banks  # noqa: E402

TABLE = "ableton.v2.control_surface.default_bank_definitions"


class Slot(object):
    """As Live's use("A").if_parameter("Mode").has_value("b").else_use("B"): asks the parameters by original_name, and
    listens to what it asked for."""

    def __init__(self, name, when, value, other):
        self.name, self.when, self.value, self.other, self.now = name, when, value, other, ""
        self._default_parameter_name = other
        self._conditions = [{"ResultingName": name, "ConditionsListName": [{"ConditionName": when, "Predicate": None}]}]

    def set_parameter_host(self, host):
        p = next((p for p in host.parameters if p.original_name == self.when), None)
        self.now = self.name if str(p) == self.value else self.other
        if p is not None:
            p.add_value_listener(lambda: None)

    def __str__(self):
        return self.now


class BankTest(OwnCase):
    def setUp(self):
        super().setUp()
        self.synth.class_name = "Synth"
        self.synth.parameters = [Param("Device On", 1.0), Param("Freq", 0.2), Param("Mode", 0.0), Param("Reso", 0.3),
                                 Param("Rate", 0.4), Param("Rate", 0.5)]
        for p in self.synth.parameters:
            p.original_name = p.name
        self.synth.parameters[3].name = "Resonance"                          # Live shows another name
        self.synth.parameters[2].str_for_value = lambda v: "sync" if v else "free"
        self.table({"Synth": {"Main": {"Parameters": ("Freq", "Reso", "", "Nowhere", Slot("Rate", "Mode", "sync", "Freq"))},
                              "Empty": {"Parameters": ("",) * 8}}})
        self.listen("own.device")
        self.set(device_id=self.synth._live_ptr)

    def table(self, definitions):
        banks.forget()
        names = TABLE.split(".")
        for i in range(1, len(names) + 1):
            m = types.ModuleType(".".join(names[:i]))
            m.__path__ = []
            self.addCleanup(sys.modules.pop, m.__name__, None)
            sys.modules[m.__name__] = m
        m.BANK_DEFINITIONS, m.BANK_PARAMETERS_KEY = definitions, "Parameters"
        self.module = m

    def all(self):
        return self.one("own.device").get("banks", "none")

    def banks(self):
        """Those of the table."""
        got = self.all()
        return got if got == "none" else [b for b in got if not b["name"].startswith("More ")]

    def test_what_is_in_no_bank_comes_behind_them(self):
        """Seen on a Push: 8 of Meld's 129 parameters are in Live's table."""
        self.assertEqual(self.all()[2:], [{"name": "More 1", "params": [2, 5]}])   # 0 is Device On, 4 can be in Main
        for i in range(8):
            p = Param("Extra %d" % i, 0.0)
            p.original_name = p.name
            self.synth.parameters.append(p)
        self.assertEqual(self.all()[2:], [{"name": "More 1", "params": [2, 5, 6, 7, 8, 9, 10, 11]}, {"name": "More 2", "params": [12, 13]}])

    def more(self):
        return [b for b in self.all() if b["name"].startswith("More ")]

    def test_what_comes_behind_does_not_move_when_a_mode_changes(self):
        """A finger can be on one of those knobs."""
        self.table({"Synth": {"Main": {"Parameters": ("Freq", Slot("Rate", "Mode", "sync", "Reso"))}}})
        before = self.more()
        self.assertEqual(before, [{"name": "More 1", "params": [2, 5]}])      # not the hidden one of Rate and Reso
        self.synth.parameters[2].value = 1.0
        self.assertEqual(self.more(), before)

    def test_the_same_with_a_table_of_a_newer_live(self):
        slot = Slot("Rate", "Mode", "sync", "Reso")
        del slot._conditions, slot._default_parameter_name
        self.table({"Synth": {"Main": {"Parameters": ("Freq", slot)}}})
        before = self.more()
        self.synth.parameters[2].value = 1.0
        self.assertEqual(self.more(), before)

    def test_two_devices_in_turn_need_the_table_once_each(self):
        copies = []
        old = banks.copy.deepcopy
        banks.copy.deepcopy = lambda x: copies.append(1) or old(x)
        self.addCleanup(setattr, banks.copy, "deepcopy", old)
        two = Device("Two", [Param("Device On", 1.0), Param("Freq", 0.2)])
        two.class_name = "Other"
        for p in two.parameters:
            p.original_name = p.name
        self.module.BANK_DEFINITIONS["Other"] = {"Main": {"Parameters": ("Freq",)}}
        b = banks.Banks()
        said = lambda d: [{"name": p.name, "display": str(p.value), "v": p.value} for p in d.parameters]
        for _ in range(3):
            for d in (self.synth, two):
                self.assertTrue(b.of(d, said(d)))
        self.assertEqual(len(copies), 2)

    def test_nothing_is_left(self):
        self.module.BANK_DEFINITIONS["Synth"] = {"Main": {"Parameters": ("Freq", "Mode", "Reso", "Rate")}}
        self.synth.parameters = self.synth.parameters[:5]
        self.assertEqual([b["name"] for b in self.all()], ["Main"])

    def test_the_rest_of_a_max_device(self):
        d = self.synth
        d.get_bank_count, d.get_bank_name, d.get_bank_parameters = lambda: 1, lambda i: "Tone", lambda i: [1, 2] if i == 0 else []
        self.assertEqual(self.all(), [{"name": "Tone", "params": [1, 2]}, {"name": "More 1", "params": [3, 4, 5]}])

    def test_simpler_gets_real_knobs_on_its_first_page(self):
        """Live's table has names there that only Push's own script knows, and a page Warp with nothing on it."""
        self.synth.class_name = "OriginalSimpler"
        names = ("Device On", "S Start", "S Length", "S Loop Length", "S Loop Fade", "Filter Freq", "Transpose", "Detune", "Volume", "Pan")
        self.synth.parameters = [Param(n, 0.0) for n in names]
        for p in self.synth.parameters:
            p.original_name = p.name
        self.module.BANK_DEFINITIONS["OriginalSimpler"] = {
            "Main": {"Parameters": ("Start", "End", "", "", "", "Transpose", "Detune", "Mode")},
            "Warp": {"Parameters": ("Warp", "")}, "Pan": {"Parameters": ("Pan",)}}
        self.assertEqual(self.all(), [{"name": "Main", "params": [1, 2, 3, 4, 5, 6, 7, 8]}, {"name": "Pan", "params": [9]}])

    def test_places_in_params(self):
        self.assertEqual(self.banks(), [{"name": "Main", "params": [1, 3, None, None, 1]},
                                        {"name": "Empty", "params": [None] * 8}])

    def test_a_knob_that_depends_on_another(self):
        self.banks()
        self.synth.parameters[2].value = 1.0
        self.assertEqual(self.banks()[0]["params"], [1, 3, None, None, 4])     # the first of that name, as Live
        self.synth.parameters[2].value = 0.0
        self.assertEqual(self.banks()[0]["params"][4], 1)

    def test_lives_own_table_and_parameters_stay_as_they_are(self):
        slot = self.module.BANK_DEFINITIONS["Synth"]["Main"]["Parameters"][4]
        self.banks()
        self.assertEqual(slot.now, "")
        self.assertFalse(hasattr(Param, "add_value_listener"))       # a listener on a real one would have failed

    def test_looked_up_once(self):
        looks = []

        class Counted(Slot):
            def set_parameter_host(self, host):
                looks.append(1)
                Slot.set_parameter_host(self, host)

        self.module.BANK_DEFINITIONS["Synth"]["Main"]["Parameters"] = (Counted("Rate", "Mode", "sync", "Freq"),)
        self.banks()
        for i in range(5):
            self.synth.parameters[1].value = i / 10.0
            self.one("own.device")
        self.assertEqual(len(looks), 1)

    def test_another_device(self):
        self.banks()
        self.other = Device("Synth 2")
        self.other.class_name, self.other.parameters = "Synth", [copy.copy(p) for p in self.synth.parameters]
        self.other.parameters[2].value = 1.0
        self.keys.devices = [self.other]
        self.set(device_id=self.other._live_ptr)
        self.assertEqual(self.banks()[0]["params"][4], 4)
        self.keys.devices = [Device("Other")]
        self.set(device_id=self.keys.devices[0]._live_ptr)
        self.assertEqual(self.banks(), "none")
        self.set(device_id=self.synth._live_ptr)
        self.assertEqual(len(self.banks()), 2)
        self.synth.parameters = self.synth.parameters[:2]
        self.assertEqual(self.banks()[0]["params"], [1, None, None, None, 1])

    def test_at_most_eight(self):
        self.module.BANK_DEFINITIONS["Synth"] = {"Long": {"Parameters": ("Freq",) * 9}}
        self.assertEqual(self.banks(), [{"name": "Long", "params": [1] * 8}])

    def test_none(self):
        self.module.BANK_DEFINITIONS["Rack"] = {"Macros": {"Parameters": ("Gain",)}}
        self.set(device_id=self.rack._live_ptr)
        self.assertEqual(self.banks(), "none")
        self.module.BANK_DEFINITIONS["Synth"] = {"Main": {"Parameters": ("Nowhere", "")}}
        self.set(device_id=self.synth._live_ptr)
        self.assertEqual(self.banks(), "none")

    def test_live_without_the_table(self):
        self.table({})
        for how in (lambda: delattr(self.module, "BANK_DEFINITIONS"), lambda: sys.modules.__setitem__(TABLE, None)):
            how()
            banks.forget()
            self.set(device_id=self.synth._live_ptr)
            d = self.one("own.device")
            self.assertEqual((d["name"], "banks" in d), ("Synth", False))

    def test_a_table_that_this_live_changed(self):
        class Broken(Slot):
            def set_parameter_host(self, host): raise TypeError("new")
        self.module.BANK_DEFINITIONS["Synth"] = {"Main": {"Parameters": ("Freq", Broken("", "", "", ""))}}
        self.assertEqual(self.banks(), "none")

    def test_a_max_device_has_its_own(self):
        d = self.synth
        d.class_name = "MxDeviceInstrument"
        d.get_bank_count = lambda: 2
        d.get_bank_name = lambda i: ("Tone", "")[i]
        d.get_bank_parameters = lambda i: {-1: [3], 0: [1, -1, 2, 99] + [0] * 5, 1: [4]}[i]
        self.assertEqual(self.banks(), [{"name": "Main", "params": [3]}, {"name": "Tone", "params": [1, None, 2, None, 0, 0, 0, 0]},
                                        {"name": "Bank 2", "params": [4]}])
        d.get_bank_parameters = lambda i: {-1: [], 0: [1], 1: [4]}[i]
        self.assertEqual([b["name"] for b in self.banks()], ["Tone", "Bank 2"])
        d.get_bank_count = lambda: 0
        self.assertEqual(self.banks(), "none")


if __name__ == "__main__":
    unittest.main()
