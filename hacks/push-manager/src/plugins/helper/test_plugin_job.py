#!/usr/bin/env python3
"""Run: python3 hacks/push-manager/src/plugins/helper/test_plugin_job.py"""
import ctypes
import json
import os
import signal
import struct
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import formats
import plugin_job
from test_unpack import Case, zipped

VITAL = formats.VITAL_CLASS_ID
SURGE = formats.SURGE_XT_CLASS_ID


def preset(comp, class_id=VITAL, cont=False):
    data = formats.vstpreset(formats.Preset(class_id, "", "a", comp, b"<x/>"))
    if cont:  # a Cont chunk formats.vstpreset() would not write
        data = formats.vstpreset(formats.Preset(class_id, "", "a", b"#pgm=" + comp, b"<x/>"))
    return data


def program(machine):
    """Head of a Windows program."""
    return b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0" + struct.pack("<H", machine) + bytes(18)


def vital(style, volume=1.0):
    return json.dumps({"preset_style": style, "settings": {"volume": volume}}).encode()


class DigestsTest(Case):
    def test_digests(self):
        a = self.put("lib/A/one.vstpreset", preset(b"one"))
        b = self.put("lib/two.VSTPRESET", preset(b"two", SURGE))
        self.put("lib/bad.vstpreset", preset(b"x")[:-7])
        self.put("lib/note.txt", preset(b"three"))
        got = self.run_job("digests", os.path.join(self.dir, "lib"))
        self.assertEqual(got, {"digests": {
            formats.digest(formats.Preset(VITAL, "", "", b"one", b"")): a,
            formats.digest(formats.Preset(SURGE, "", "", b"two", b"")): b}})
        self.assertEqual(self.run_job("digests", os.path.join(self.dir, "none")), {"digests": {}})


class OriginalsTest(Case):
    def test_originals(self):
        fxp = (b"CcnK" + bytes(4) + b"FPCh" + struct.pack(">I", 1) + b"cjs3" + struct.pack(">II", 1, 1)
               + b"Deep".ljust(28, b"\0") + struct.pack(">I", 38) + b"sub3" + bytes(28) + b"<xml/>")
        xml = b'<ValhallaSupermassive presetName="Sky"/>'
        plain = json.dumps({"settings": {}}, separators=(",", ":")).encode()
        for name, data in {"Pad/One.vital": vital("Pad - Big"), "Two.vital": plain, "Bass/Deep.fxp": fxp,
                           "Echo/Sky.vpreset": xml, "x.vstpreset": preset(b"else", "0" * 32)}.items():
            self.put("in/" + name, data)
        sets, out, in_ = (os.path.join(self.dir, n) for n in ("sets", "own", "in"))
        self.assertEqual(len(self.run_job("convert", in_, sets)["made"]), 5)
        got = self.run_job("originals", sets, out)
        files = {}
        for m in got["made"]:
            with open(os.path.join(out, m["name"]), "rb") as f:
                files[m["to"]] = f.read()
        self.assertEqual(sorted(files), ["Bass/Deep.fxp", "Echo/Sky.vpreset", "Presets/Pad - Big/One.vital",
                                         "Presets/Two.vital"])
        self.assertEqual(files["Bass/Deep.fxp"], fxp)
        self.assertEqual(files["Presets/Two.vital"], plain)
        # they give the same presets again
        for name, data in files.items():
            self.put("again/" + name, data)
        again = os.path.join(self.dir, "again")
        got = self.run_job("originals", sets, out + "2", "--beside=" + again, "--beside=" + self.dir + "/none")
        self.assertEqual((got["made"], len(got["there"])), ([], 4))
        self.assertTrue(got["there"][0]["path"].startswith(again))


class ScanTest(Case):
    def test_scan(self):
        self.put("p/Linux.vst3/Contents/x86_64-linux/Linux.so")
        self.put("p/Linux.vst3/Contents/x86_64-win/Linux.vst3")
        self.put("p/Linux.vst3/Contents/Resources/in.vital", vital("Bass"))
        self.put("p/Linux.vst3/Contents/Resources/Nested.vst3/Contents/MacOS/n")
        self.put("p/Mac.vst3/Contents/MacOS/Mac")
        self.put("Win.vst3/Contents/x86_64-win/Win.vst3")
        self.put("One.vst3", b"MZ")
        self.put("Odd.vst3/readme", b"hi")
        self.put("presets/b.vitalbank", zipped([("x/One.vital", vital("Pad")),
                                                ("x/Two.vital", vital("Pad", 2))]))
        self.put("presets/s.vstpreset", preset(b"s", SURGE))
        self.put("presets/broken.fxp", b"nope")
        self.put("presets/readme.txt", b"hi")
        self.put("presets/._junk.vital", b"junk")
        got = self.run_job("scan", self.dir)
        systems = {os.path.relpath(b["path"], self.dir): (b["name"], b["system"]) for b in got["bundles"]}
        self.assertEqual(systems, {"p/Linux.vst3": ("Linux", "linux"), "p/Mac.vst3": ("Mac", "mac"),
                                   "Win.vst3": ("Win", "windows"), "One.vst3": ("One", "windows"),
                                   "Odd.vst3": ("Odd", "other")})
        self.assertEqual((got["presets"], got["class_ids"], got["unknown"]),
                         (4, sorted([VITAL, SURGE]), 2))

    def test_wrong_system(self):
        self.put("W.vst3/Contents/x86_64-win/W.vst3")
        got = self.run_job("scan", self.dir)
        self.assertEqual([b["system"] for b in got["bundles"]], ["windows"])

    def test_every_windows(self):
        for i, arch in enumerate(("x86_64-win", "x86-win", "arm64-win", "arm64ec-win", "arm64x-win")):
            self.put("%d.vst3/Contents/%s/a.vst3" % (i, arch))
        got = self.run_job("scan", self.dir)
        self.assertEqual([b["system"] for b in got["bundles"]], ["windows", "windows32", "other", "other", "other"])

    def test_windows_bits(self):
        self.put("a/Old.vst3", program(0x14c))
        self.put("a/Arm.vst3", program(0xaa64))
        self.put("a/New.vst3", program(0x8664))
        self.put("b/Old.vst3/Contents/x86_64-win/Old.vst3", program(0x14c))
        got = self.run_job("scan", self.dir)
        self.assertEqual([(b["name"], b["system"]) for b in got["bundles"]],
                         [("Arm", "other"), ("New", "windows"), ("Old", "windows32"), ("Old", "windows32")])

    def test_installers(self):
        one = self.put("in/Setup.EXE", program(0x14c))
        self.put("in/text.exe", b"hello")
        two = self.put("in/Setup.msi", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1..")
        self.put("in/text.msi", b"hello")
        self.put("in/._Setup.exe", b"MZ")
        self.put("P.vst3/Contents/x86_64-win/P.vst3", program(0x8664))
        self.put("P.vst3/Contents/Resources/tool.exe", program(0x14c))
        got = self.run_job("scan", self.dir)
        self.assertEqual((got["installers"], got["unknown"]), ([one, two], 2))

    def test_scan_root(self):
        # like /data/.vst3 on Push: root named .vst3 is not a bundle
        root = os.path.join(self.dir, ".vst3")
        self.put(".vst3/Vital.vst3/Contents/x86_64-linux/Vital.so")
        self.put(".vst3/yabridge/X.vst3/Contents/x86_64-linux/X.so")
        self.put(".vst3/sub/.vst3/readme", b"hi")
        got = self.run_job("scan", root)
        self.assertEqual(sorted(os.path.relpath(b["path"], root) for b in got["bundles"]),
                         ["Vital.vst3", "yabridge/X.vst3"])
        # nor is any other root
        got = self.run_job("scan", os.path.join(root, "Vital.vst3"))
        self.assertEqual(got["bundles"], [])

    def test_big_is_no_preset(self):
        # 'PK' start does not skip the size limit
        big = b"PK" + preset(bytes(2000))
        for name in ("x.vstpreset", "x.fxp", "x.vital"):
            self.put("in/" + name, big)
        self.put("in/x.bin", bytes(2000))
        with mock.patch.object(plugin_job, "PRESET_MAX", 1000), \
                mock.patch.object(formats, "read", side_effect=AssertionError("read whole")):
            got = plugin_job.scan(os.path.join(self.dir, "in"))
            made = plugin_job.convert(os.path.join(self.dir, "in"), os.path.join(self.dir, "out"))
        self.assertEqual((got["presets"], got["unknown"]), (0, 4))
        self.assertEqual(made["made"], [])
        self.assertEqual(sorted(b["file"] for b in made["bad"]), ["x.fxp", "x.vital", "x.vstpreset"])

    def test_zip_one_at_a_time(self):
        self.put("in/x.zip", zipped([("One.vital", vital("Bass")), ("Two.vital", vital("Pad"))]))
        self.put("in/no.zip", zipped([("readme.txt", b"hi")]))
        self.put("in/y.h2p", zipped([("Three.vital", vital("Keys"))]))
        self.put("in/z.bin", b"PK junk")
        with mock.patch.object(formats, "read", side_effect=AssertionError("read whole")):
            got = plugin_job.scan(os.path.join(self.dir, "in"))
            made = plugin_job.convert(os.path.join(self.dir, "in"), os.path.join(self.dir, "out"))
        self.assertEqual((got["presets"], got["unknown"]), (3, 2))
        self.assertEqual((len(made["made"]), made["bad"]), (3, []))

    def test_bank_that_starts_like_preset(self):
        self.put("in/b.vitalbank", b"VST3" + zipped([("One.vital", vital("Bass"))]))
        (m,) = plugin_job.convert(os.path.join(self.dir, "in"), os.path.join(self.dir, "out"))["made"]
        self.assertEqual(formats.split(self.get(m["file"]))[0], VITAL)


class ConvertTest(Case):
    def convert(self, *more):
        return self.run_job("convert", os.path.join(self.dir, "in"), os.path.join(self.dir, "out"), *more)

    def test_convert(self):
        self.put("in/a/One.vital", vital("Bass"))
        self.put("in/b/One.vital", vital("Bass", 2))
        self.put("in/c/Copy.vital", vital("Bass"))
        self.put("in/bank.vitalbank", zipped([("x/Two.vital", vital("Pad")), ("x/No.vital", b"no")]))
        self.put("in/broken.fxp", b"nope")
        self.put("in/readme.txt", b"hi")
        got = self.convert()
        self.assertEqual(got["same"], 1)
        self.assertEqual(sorted(b["file"] for b in got["bad"]), ["bank.vitalbank/x/No.vital", "broken.fxp"])
        self.assertTrue(all(b["why"] for b in got["bad"]))
        self.assertEqual(self.tree(os.path.join(self.dir, "out")),
                         ["%s/%s.vstpreset" % (VITAL, n) for n in ("Bass - One (2)", "Bass - One", "Pad - Two")])
        for m in got["made"]:
            self.assertEqual(m["class_id"], VITAL)
            class_id, comp = formats.split(self.get(m["file"]))
            self.assertEqual(formats.digest(formats.Preset(class_id, "", "", comp, b"")), m["digest"])

    def test_convert_limits(self):
        self.put("in/b.vitalbank", zipped([("%d.vital" % i, vital("Bass", i)) for i in range(5)]))
        size = len(formats.vstpreset(formats._vital("0.vital", vital("Bass", 0))))
        out = os.path.join(self.dir, "out")
        for more, word in ((("--max-files", "4"), "too many"), (("--max-bytes", str(size * 4)), "too big")):
            self.assertIn(word, self.convert(*more)["error"])
            self.assertFalse(os.path.exists(out))
        # what was there stays
        keep = self.put("out/%s/keep" % VITAL)
        self.assertIn("too many", self.convert("--max-files", "4")["error"])
        self.assertEqual(self.tree(out), ["%s/keep" % VITAL])
        self.assertTrue(os.path.exists(keep))
        self.assertEqual(len(self.convert("--max-files", "5", "--max-bytes", str(size * 6))["made"]), 5)

    def test_convert_known(self):
        self.put("in/One.vital", vital("Bass"))
        self.put("in/Two.vital", vital("Pad"))
        first = self.convert()["made"]
        digest = [m["digest"] for m in first if "Two" in m["file"]]
        known = self.put("digests.txt", ("\n".join(digest) + "\n").encode())
        got = self.run_job("convert", os.path.join(self.dir, "in"), os.path.join(self.dir, "o2"),
                           "--known", known)
        self.assertEqual((got["same"], got["same_ids"], len(got["made"])), (1, {VITAL: 1}, 1))
        self.assertEqual(got["known"], {VITAL: digest})
        # twice in the input is no reason to be in "known"
        self.put("in/Copy.vital", vital("Bass"))
        self.assertEqual((self.convert()["same"], self.convert()["known"]), (1, {}))

    def test_convert_copies_ready(self):
        data = preset(b"state", SURGE, cont=True)
        self.put("in/Lead.vstpreset", data)
        (m,) = self.convert()["made"]
        self.assertEqual(os.path.relpath(m["file"], self.dir), "out/%s/Lead.vstpreset" % SURGE)
        self.assertEqual(self.get(m["file"]), data)
        # second run into same folder overwrites nothing
        (m,) = self.convert()["made"]
        self.assertTrue(m["file"].endswith("Lead (2).vstpreset"))

    def test_convert_glob(self):
        self.put("in/usr/a/One.vital", vital("Bass"))
        self.put("in/usr/b/Two.vital", vital("Pad"))
        got = self.convert("--glob", "usr/a/**")
        self.assertEqual(len(got["made"]), 1)


FAKE = """
import os, sys, time
sys.path.insert(0, %r)
import plugin_job

def make():
    def load(comp):
        print("plugin noise", flush=True)
        os.write(1, b"more noise")
        if comp == b"die":
            os._exit(3)
        if comp == b"stall":
            time.sleep(60)
        return 5 if comp == b"no" else 0
    return load

plugin_job.serve(sys.argv[1], make)
"""


class TryTest(Case):
    def attempt(self, comps, script=None, **more):
        root = os.path.join(self.dir, "in")
        for i, comp in enumerate(comps):
            self.put("in/%03d.vstpreset" % i, preset(comp))
        fake = self.put("fake/loader.py", (script or textwrap.dedent(FAKE % HERE)).encode())
        # child's stderr goes to a file, not into the test output
        with tempfile.TemporaryFile() as err:
            saved = os.dup(2)
            os.dup2(err.fileno(), 2)
            try:
                return plugin_job.try_presets(root, [sys.executable, fake, root], **more)
            finally:
                os.dup2(saved, 2)
                os.close(saved)
                err.seek(0)
                self.noise = err.read()

    def test_try_leaves_wine(self):
        """What the child started: ended with it, but not for a Windows plugin."""
        root, fake = os.path.join(self.dir, "in"), os.path.join(self.dir, "fake.py")
        os.makedirs(root)
        with open(os.path.join(root, "a.vstpreset"), "wb") as f:
            f.write(b"x")
        with open(fake, "w") as f:
            f.write("import subprocess, sys\nsys.stdin.read()\n"
                    "p = subprocess.Popen(['sleep', '60'], stdout=2)\n"
                    "open(%r, 'w').write(str(p.pid))\nprint('{\"done\": true}', flush=True)\nimport time; time.sleep(60)\n" % (fake + ".pid"))
        for alone in False, True:
            plugin_job.try_presets(root, [sys.executable, fake], alone=alone)
            with open(fake + ".pid") as f:
                pid = int(f.read())
            time.sleep(0.2)
            lives = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True).stdout.strip()
            self.assertEqual(bool(lives) and not lives.startswith(b"Z"), alone)
            if alone:
                os.kill(pid, signal.SIGKILL)

    def test_try_all(self):
        self.assertEqual(self.attempt([b"a", b"no"]),
                         {"ok": 1, "bad": [{"file": "001.vstpreset", "why": "refused (5)"}]})
        self.assertIn(b"plugin noise", self.noise)
        self.assertIn(b"more noise", self.noise)

    def test_try_survives_death(self):
        got = self.attempt([b"a", b"die", b"b"])
        self.assertEqual(got["ok"], 2)
        self.assertEqual([b["file"] for b in got["bad"]], ["001.vstpreset"])
        self.assertIn("crash", got["bad"][0]["why"])

    def test_try_stall(self):
        got = self.attempt([b"a", b"stall", b"b"], stall=1.0)
        self.assertEqual((got["ok"], [b["file"] for b in got["bad"]]), (2, ["001.vstpreset"]))
        self.assertIn("answer", got["bad"][0]["why"])

    def test_try_too_many_deaths(self):
        self.assertEqual(len(self.attempt([b"die"] * 20)["bad"]), 20)
        with self.assertRaises(plugin_job.JobError):
            self.attempt([b"die"] * 21)

    def test_try_dies_before_any_file(self):
        with self.assertRaises(plugin_job.JobError):
            self.attempt([b"a"], script="import os\nos._exit(7)\n")

    def test_try_command(self):
        self.put("in/a.vstpreset", preset(b"a"))
        got = self.run_job("try", os.path.join(self.dir, "No.vst3"), VITAL, os.path.join(self.dir, "in"))
        self.assertIn("plugin", got["error"])
        os.mkdir(os.path.join(self.dir, "none"))
        self.assertEqual(self.run_job("try", "No.vst3", VITAL, os.path.join(self.dir, "none")),
                         {"ok": 0, "bad": []})

    def test_stream(self):
        # call stream through its COM table, like a plugin does
        pi = plugin_job.plugin_info()
        s = plugin_job.Stream()
        s.set(b"0123456789")
        i32, i64 = ctypes.c_int32, ctypes.c_int64
        buf, got, pos = ctypes.create_string_buffer(16), i32(), i64()
        read = pi.method(s.ptr, 3, i32, ctypes.c_void_p, i32, ctypes.POINTER(i32))
        seek = pi.method(s.ptr, 5, i32, i64, i32, ctypes.POINTER(i64))
        tell = pi.method(s.ptr, 6, i32, ctypes.POINTER(i64))
        self.assertEqual(read(buf, 4, ctypes.byref(got)), 0)
        self.assertEqual((buf.raw[:4], got.value), (b"0123", 4))
        self.assertEqual(seek(-2, 2, ctypes.byref(pos)), 0)
        self.assertEqual(pos.value, 8)
        self.assertEqual(read(buf, 16, None), 0)
        self.assertEqual(buf.raw[:2], b"89")
        self.assertEqual(seek(1, 0, None), 0)
        self.assertEqual(seek(2, 1, None), 0)
        self.assertEqual(tell(ctypes.byref(pos)), 0)
        self.assertEqual(pos.value, 3)
        self.assertNotEqual(seek(-9, 0, None), 0)
        self.assertNotEqual(seek(0, 7, None), 0)
        out = ctypes.c_void_p(1)
        self.assertNotEqual(pi.method(s.ptr, 0, i32, ctypes.c_char_p, pi.c_void_pp)(
            bytes(16), ctypes.byref(out)), 0)
        self.assertIsNone(out.value)


class LimitTest(Case):
    """Push-manager can die while a helper runs. Then nobody stops it from outside."""

    def ends(self, argv, stdin=b""):
        env = dict(os.environ, PUSH_HACK_LIMIT="1")
        r = subprocess.run(argv, env=env, input=stdin, capture_output=True, timeout=10)
        self.assertEqual(r.returncode, -signal.SIGALRM, r)

    def test_command(self):
        os.mkfifo(os.path.join(self.dir, "known"))  # open() waits for a writer
        self.ends([sys.executable, os.path.join(HERE, "plugin_job.py"), "convert", self.dir,
                   os.path.join(self.dir, "out"), "--known", os.path.join(self.dir, "known")])

    def test_child_that_tries(self):
        # hangs in C, as a plugin does
        code = ("import ctypes, sys; sys.path.insert(0, %r); import plugin_job\n"
                "plugin_job.plugin_loader = lambda b, c: ctypes.CDLL(None).sleep(60)\n"
                "plugin_job.main(['_try', 'b', 'c', 'd'])\n") % HERE
        self.ends([sys.executable, "-c", code], b"[]")


if __name__ == "__main__":
    unittest.main()
