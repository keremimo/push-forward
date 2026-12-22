#!/usr/bin/env python3
"""Run: python3 hacks/push-manager/src/plugins/helper/test_plugin_job.py"""
import ctypes
import gzip
import io
import json
import lzma
import os
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest
import zipfile
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import formats
import plugin_job

SCRIPT = os.path.join(HERE, "plugin_job.py")
VITAL = formats.VITAL_CLASS_ID
SURGE = formats.SURGE_XT_CLASS_ID


class Kind(bytes):
    """Tar member type, not content."""


def tar(members, mode="w:gz", fmt=tarfile.PAX_FORMAT):
    """members: (name, bytes | None for folder | Kind, mode)."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode=mode, format=fmt) as t:
        for name, data, *rest in members:
            i = tarfile.TarInfo(name)
            i.mode = rest[0] if rest else 0o644
            i.uid = i.gid = 0
            i.mtime = 1
            if data is None:
                i.type = tarfile.DIRTYPE
                t.addfile(i)
            elif not isinstance(data, Kind):
                i.size = len(data)
                t.addfile(i, io.BytesIO(data))
            else:
                i.type = data
                i.linkname = "a"
                t.addfile(i)
    return buf.getvalue()


def zipped(members, method=zipfile.ZIP_DEFLATED):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", method) as z:
        for name, data, *rest in members:
            i = zipfile.ZipInfo(name)
            i.external_attr = (rest[0] if rest else 0o100644) << 16
            i.compress_type = method
            z.writestr(i, data)
    return buf.getvalue()


def ar(members):
    out = bytearray(b"!<arch>\n")
    for name, data in members:
        out += b"%-16s%-12d%-6d%-6d%-8s%-10d`\n" % (name.encode(), 0, 0, 0, b"100644", len(data))
        out += data + b"\n" * (len(data) & 1)
    return bytes(out)


def deb(data_name, data):
    return ar([("debian-binary", b"2.0\n"), ("control.tar.gz", tar([("./control", b"x")])),
               (data_name, data)])


def preset(comp, class_id=VITAL, cont=False):
    data = formats.vstpreset(formats.Preset(class_id, "", "a", comp, b"<x/>"))
    if cont:  # a Cont chunk formats.vstpreset() would not write
        data = formats.vstpreset(formats.Preset(class_id, "", "a", b"#pgm=" + comp, b"<x/>"))
    return data


def vital(style, volume=1.0):
    return json.dumps({"preset_style": style, "settings": {"volume": volume}}).encode()


class Case(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = os.path.realpath(d.name)

    def put(self, rel, data=b""):
        path = os.path.join(self.dir, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)
        return path

    def get(self, path):
        with open(path, "rb") as f:
            return f.read()

    def tree(self, top):
        return sorted(os.path.relpath(os.path.join(d, f), top).replace(os.sep, "/")
                      for d, _, files in os.walk(top) for f in files)

    def run_job(self, *args):
        p = subprocess.run([sys.executable, SCRIPT] + [str(a) for a in args],
                           capture_output=True, timeout=60)
        lines = p.stdout.decode().splitlines()
        self.assertEqual(len(lines), 1, (p.stdout, p.stderr))
        got = json.loads(lines[0])
        self.assertEqual(p.returncode, 1 if "error" in got else 0, (got, p.stderr))
        return got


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


class UnpackTest(Case):
    FILES = [("top/a.txt", b"hello"), ("top/bin/run", b"#!x" * 100000)]

    def unpack(self, data, *more, name="pkg"):
        archive = self.put(name, data)
        return self.run_job("unpack", archive, os.path.join(self.dir, "out"), *more)

    def check(self, got, out="out"):
        out = os.path.join(self.dir, out)
        self.assertEqual(got, {"files": 2, "bytes": 300005})
        self.assertEqual(self.tree(out), ["top/a.txt", "top/bin/run"])
        for name, data in self.FILES:
            self.assertEqual(self.get(os.path.join(out, name)), data)
        self.assertEqual(stat.S_IMODE(os.stat(os.path.join(out, "top/a.txt")).st_mode), 0o644)
        self.assertEqual(stat.S_IMODE(os.stat(os.path.join(out, "top/bin/run")).st_mode), 0o755)

    def test_unpack_kinds(self):
        members = [("./", None), ("./top/", None), ("./top/a.txt", b"hello", 0o4600),
                   ("./top/bin/run", self.FILES[1][1], 0o700), ("./__MACOSX/x", b"junk"),
                   ("./top/._a.txt", b"junk")]
        kinds = {
            "zip": zipped([("top/", b"", 0o40755), ("top/a.txt", b"hello"),
                           ("top/bin/run", self.FILES[1][1], 0o100755), ("__MACOSX/x", b"junk")]),
            "tar.gz": tar(members, "w:gz"),
            "tar.xz": tar(members, "w:xz", tarfile.GNU_FORMAT),
            "deb xz": deb("data.tar.xz", tar(members, "w:xz")),
            "deb gz": deb("data.tar.gz/", tar(members, "w:gz")),
            "deb tar": deb("data.tar", tar(members, "w")),
            "two gzip streams": gzip.compress(tar(members, "w")[:700]) + gzip.compress(tar(members, "w")[700:]),
        }
        for kind, data in kinds.items():
            with self.subTest(kind):
                out = "out " + kind
                archive = self.put("pkg " + kind, data)
                self.check(self.run_job("unpack", archive, os.path.join(self.dir, out)), out)

    def test_unpack_only(self):
        data = tar([("./a/x.vst3/Contents/m.so", b"1"), ("./a/y.vst3/n", b"2"),
                    ("./share/p/deep/er/q.fxp", b"3"), ("./share/big", bytes(5000))])
        got = self.unpack(data, "--only", "a/x.vst3/**", "--only", "share/**/*.fxp",
                          "--max-bytes", "100")
        self.assertEqual(got, {"files": 2, "bytes": 2})
        self.assertEqual(self.tree(os.path.join(self.dir, "out")),
                         ["a/x.vst3/Contents/m.so", "share/p/deep/er/q.fxp"])

    def test_glob(self):
        m = plugin_job.matcher(["a/*", "**/z.?"])
        for name, want in (("a/b", True), ("a/b/c", False), ("z.q", True), ("p/q/z.r", True),
                           ("pz.r", False), ("A/b", False)):
            self.assertEqual(m(name), want, name)
        self.assertTrue(plugin_job.matcher(None)("any/thing"))

    def refused(self, data, *more, word=""):
        got = self.unpack(data, *more)
        self.assertIn("error", got)
        self.assertIn(word, got["error"])
        self.assertFalse(os.path.exists(os.path.join(self.dir, "out")), got)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "x")))

    def test_unpack_refuses(self):
        ok = ("ok/first", b"data")
        for kind, make in (("zip", zipped), ("tar", tar)):
            for name in ("../x", "/x", "a/../../x", "./../x"):
                with self.subTest((kind, name)):
                    self.refused(make([ok, (name, b"bad")]), word="path")
                    # filtered out, still refused
                    self.refused(make([ok, (name, b"bad")]), "--only", "ok/**", word="path")
        for t in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE, tarfile.BLKTYPE, tarfile.FIFOTYPE):
            with self.subTest(t):
                self.refused(tar([ok, ("l", Kind(t))]), "--only", "ok/**", word="link")
        self.refused(zipped([ok, ("l", b"a", 0o120777)]), word="link")
        self.refused(zipped([ok, ("l", b"", 0o10644)]), word="link")
        for method in (zipfile.ZIP_BZIP2, zipfile.ZIP_LZMA):
            self.refused(zipped([ok], method), word="compression")
        self.refused(tar([ok, ("ok/first", b"again")]), word="twice")
        self.refused(tar([("a", b"file"), ("a/b", b"under")]), word="")
        self.refused(tar([ok, ("n" * 300, b"x")]), word="")

    def test_unpack_depth(self):
        deep = "d/" * 31 + "f"  # 32 parts
        self.assertEqual(self.unpack(tar([(deep, b"x")]))["files"], 1)
        for make in (tar, zipped):
            for levels in (32, 450):
                os.path.isdir(os.path.join(self.dir, "out")) and shutil.rmtree(os.path.join(self.dir, "out"))
                self.refused(make([("d/" * levels + "f", b"x"), ("../x", b"x")]), word="deep")

    def test_unpack_limits(self):
        two = [("a", bytes(600)), ("b", bytes(600))]
        for data in (zipped(two), tar(two), deb("data.tar.xz", tar(two, "w:xz"))):
            self.refused(data, "--max-bytes", "1000", word="big")
            self.refused(data, "--max-files", "1", word="too many")
        self.refused(tar([("a", None), ("b", None), ("c", None)]), "--max-files", "2", word="too many")
        self.assertEqual(self.unpack(zipped(two), "--max-bytes", "1200", "--max-files", "2"),
                         {"files": 2, "bytes": 1200})

    def test_unpack_zip_lies(self):
        data = bytearray(zipped([("a", bytes(1 << 20))]))
        for sig, at in ((b"PK\x03\x04", 22), (b"PK\x01\x02", 24)):
            i = data.index(sig) + at
            data[i:i + 4] = struct.pack("<I", 10)
        self.refused(bytes(data), "--max-bytes", "1000")

    def test_unpack_broken(self):
        whole = tar([("a", os.urandom(100000))], "w:xz")
        self.refused(whole[:-2000])
        self.refused(tar([("a", os.urandom(100000))])[:-2000])
        self.refused(tar([("a", os.urandom(100000))], "w")[:5000])
        self.refused(zipped([("a", b"x" * 100)])[:-30])
        self.refused(b"just text", word="not a")
        self.refused(deb("data.tar.zst", b"\x28\xb5\x2f\xfd"), word="zst")
        self.refused(ar([("debian-binary", b"2.0\n")]), word="data")
        self.refused(b"!<arch>\n" + b"data.tar".ljust(48) + b"-5".ljust(10) + b"`\n")

    def test_unpack_memory(self):
        # dictionary above memlimit: 1.5 GB asked for in the LZMA2 filter byte
        data = bytearray(lzma.compress(b"x", format=lzma.FORMAT_XZ, check=lzma.CHECK_NONE))
        i = 12  # block header: size, flags, filter 0x21, 1, dict byte
        self.assertEqual(data[i + 2:i + 4], b"\x21\x01")
        data[i + 4] = 39
        n = (data[i] + 1) * 4
        data[i + n - 4:i + n] = struct.pack("<I", __import__("zlib").crc32(bytes(data[i:i + n - 4])))
        self.refused(bytes(data), word="memory")
        # giant pax header is not read into memory
        i = tarfile.TarInfo("x")
        i.type = tarfile.XHDTYPE
        i.size = 1 << 30
        self.refused(gzip.compress(i.tobuf(tarfile.USTAR_FORMAT) + bytes(4096)), word="header")
        # many small ones neither
        g = tarfile.TarInfo("g")
        g.type = tarfile.XGLTYPE
        g.size = 0
        self.refused(gzip.compress(g.tobuf(tarfile.USTAR_FORMAT) * 20000), word="header")

    def test_unpack_folder(self):
        archive = self.put("pkg", tar([("a", b"x")]))
        keep = self.put("full/keep")
        self.assertIn("empty", self.run_job("unpack", archive, os.path.dirname(keep))["error"])
        self.assertTrue(os.path.exists(keep))
        os.symlink(self.dir, os.path.join(self.dir, "ln"))
        self.assertIn("error", self.run_job("unpack", archive, os.path.join(self.dir, "ln")))
        # empty folder that was there stays, empty
        empty = os.path.join(self.dir, "empty")
        os.mkdir(empty)
        bad = self.put("bad", tar([("d/a", b"x"), ("../x", b"x")]))
        self.assertIn("error", self.run_job("unpack", bad, empty))
        self.assertEqual(os.listdir(empty), [])

    def test_usage(self):
        for args in ((), ("nope",), ("unpack",), ("-h",), ("scan", os.path.join(self.dir, "none"))):
            self.assertIn("error", self.run_job(*args), args)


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
        self.assertEqual([b["system"] for b in got["bundles"]], ["windows"] * 5)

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
        self.assertEqual((got["same"], len(got["made"])), (1, 1))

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


if __name__ == "__main__":
    unittest.main()
