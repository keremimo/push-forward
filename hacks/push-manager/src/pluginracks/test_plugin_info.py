import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "plugin_info.py")


def run(*args):
    return subprocess.run([sys.executable, SCRIPT, *args],
                          capture_output=True, text=True, timeout=60)


class DbTest(unittest.TestCase):
    def test_db_lists_enabled(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "plugins.db")
            con = sqlite3.connect(path)
            with open(os.path.join(HERE, "testdata", "plugins.sql")) as f:
                con.executescript(f.read())
            con.commit()
            con.close()
            r = run("db", path)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(json.loads(r.stdout), [{
            "uid": "ABCDEF019182FAEB566D624153675854",
            "name": "Good",
            "vendor": "Acme, LLC",
            "path": "/data/.vst3/Good.vst3",
            "type": "instr",
        }, {
            "uid": "0A0B0C0D0E0F10111213141516171819",
            "name": "",
            "vendor": "",
            "path": "/data/.vst3/Fx.vst3",
            "type": "audiofx",
        }])

    def test_db_missing(self):
        r = run("db", "/nonexistent/plugins.db")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(r.stdout, "")
        self.assertTrue(r.stderr)


class ClassIdTest(unittest.TestCase):
    def test_id_with_zero_bytes(self):
        # Vital's ID ends in zero bytes
        sys.path.insert(0, HERE)
        import plugin_info
        raw = b"VSTVitavital" + bytes(4)
        for t in (plugin_info.PClassInfo, plugin_info.PClassInfo2):
            info = t()
            info.cid[:] = raw
            self.assertEqual(bytes(info.cid), raw)


class GuardTest(unittest.TestCase):
    def test_plugin_noise_goes_to_stderr(self):
        code = ("import sys; sys.path.insert(0, %r); import plugin_info as p\n"
                "def load():\n print('noise'); return {'a': 1}\n"
                "p.guarded(load)\n") % HERE
        r = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
        self.assertEqual(json.loads(r.stdout), {"a": 1})
        self.assertIn("noise", r.stderr)


@unittest.skipUnless(os.environ.get("PLUGIN_INFO_BUNDLE"), "PLUGIN_INFO_BUNDLE not set")
class InfoTest(unittest.TestCase):
    def test_info_livedevice(self):
        r = run("info", os.environ["PLUGIN_INFO_BUNDLE"])
        self.assertEqual(r.returncode, 0, r.stderr)
        out = json.loads(r.stdout)
        self.assertIsInstance(out["vendor"], str)
        kinds = {c["name"]: c["kind"] for c in out["classes"]}
        # the MIDI class "Example Octave" is an Instrument to the plugin too
        self.assertEqual(kinds["Example Sine"], "instrument", kinds)
        self.assertEqual(kinds["Example Gain"], "effect", kinds)
        for c in out["classes"]:
            self.assertRegex(c["uid"], r"^[0-9A-F]{32}$")
            if c["kind"] in ("instrument", "effect"):
                self.assertTrue(c["params"], c["name"])
            for p in c["params"]:
                self.assertIsInstance(p["id"], int)
                self.assertIsInstance(p["flags"], int)
                self.assertIsInstance(p["list"], bool)


if __name__ == "__main__":
    unittest.main()
