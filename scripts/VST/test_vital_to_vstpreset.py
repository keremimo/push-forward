#!/usr/bin/env python3
"""Run: python3 scripts/VST/test_vital_to_vstpreset.py"""
import importlib.util
import json
import os
import struct
import tempfile
import unittest
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("v", os.path.join(HERE, "vital-to-vstpreset.py"))
v = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v)

PRESET = json.dumps({"preset_style": "Bass", "settings": {"volume": 1.5}}).encode()


class StateTest(unittest.TestCase):
    def test_layout(self):
        # Offsets as in the state Vital 1.5.5 gives its host
        s = v.comp_state(b"{}")
        self.assertEqual(s[:16], b"VstW" + struct.pack(">III", 8, 1, 0))
        self.assertEqual(struct.unpack(">I", s[20:24])[0], len(s) - 24)
        self.assertEqual(s[24:40], b"FBCh\0\0\0\x02Vita\0\x01\x05\x05")
        self.assertEqual(struct.unpack(">I", s[172:176])[0], len(s) - 176)
        self.assertEqual(s[176:], b"{}\0" + bytes(16) + b"JUCEPrivateData")


class ConvertTest(unittest.TestCase):
    def test_files_banks_and_bad_input(self):
        with tempfile.TemporaryDirectory() as d:
            src, out = os.path.join(d, "in"), os.path.join(d, "out")
            os.makedirs(src)
            for name, data in (("One.vital", PRESET), ("Bad.vital", b"not json"), ("._One.vital", b"x"), ("Broken.vitalbank", b"x")):
                with open(os.path.join(src, name), "wb") as f:
                    f.write(data)
            with zipfile.ZipFile(os.path.join(src, "b.vitalbank"), "w") as z:
                z.writestr("p/Presets/../../One.vital", PRESET)
            made, skipped = v.convert(src, out)
            self.assertEqual(sorted(os.listdir(out)), ["Bass - One (2).vstpreset", "Bass - One.vstpreset"])
            self.assertEqual(len(made), 2)
            self.assertEqual(sorted(os.path.basename(p) for p, _ in skipped), ["Bad.vital", "Broken.vitalbank"])
            with open(made[0], "rb") as f:
                self.assertEqual(f.read()[8:40].decode(), v.VITAL_CLASS_ID)


if __name__ == "__main__":
    unittest.main()
