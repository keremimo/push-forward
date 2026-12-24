#!/usr/bin/env python3
"""Run: python3 hacks/push-manager/src/plugins/helper/test_unpack.py"""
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
import unittest
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import unpack

SCRIPT = os.path.join(HERE, "plugin_job.py")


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
        m = unpack.matcher(["a/*", "**/z.?"])
        for name, want in (("a/b", True), ("a/b/c", False), ("z.q", True), ("p/q/z.r", True),
                           ("pz.r", False), ("A/b", False)):
            self.assertEqual(m(name), want, name)
        self.assertTrue(unpack.matcher(None)("any/thing"))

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

    def disk(self):
        """What goes to the disk, and what waits there: (flags, length, bytes on their way, files)."""
        self.addCleanup(setattr, unpack.Calm, "call", staticmethod(unpack.Calm.call))
        log, out = [], {}

        def call(fd, begin, length, flags):
            key = os.fstat(fd).st_ino, begin
            self.assertGreaterEqual(os.fstat(fd).st_size, begin + length)  # not in our own buffer
            if flags == unpack.Calm.START:
                out[key] = length
            else:
                self.assertEqual((flags, out.pop(key)), (unpack.Calm.WAIT, length))
            log.append((flags, length, sum(out.values()), len(out)))
            return 0
        unpack.Calm.call = staticmethod(call)
        return log, out

    def fds(self):
        return len(os.listdir("/dev/fd"))

    def test_little_waits_for_the_disk(self):
        log, out = self.disk()
        big, small = 3 * unpack.PART + 5, 100
        members = [("big", b"b" * big)] + [("s/%d" % i, b"s" * 10) for i in range(small)] + [("empty", b"")]
        archive, before = self.put("pkg", tar(members)), self.fds()
        unpack.unpack(archive, os.path.join(self.dir, "out"))
        started = [x[1] for x in log if x[0] == unpack.Calm.START]
        self.assertEqual(started, [unpack.PART] * 3 + [5] + [10] * small)
        self.assertEqual(out, {})  # all is there at the end
        self.assertLessEqual(max(x[2] for x in log), 2 * unpack.PART)
        self.assertEqual(max(x[3] for x in log), unpack.OPEN + 1)
        self.assertEqual(self.fds(), before)

    def test_disk_does_not_take_it(self):
        self.disk()

        def bad(_fd, _begin, _length, flags):
            unpack.ctypes.set_errno(unpack.errno.EIO)
            return 0 if flags == unpack.Calm.START else -1
        unpack.Calm.call = staticmethod(bad)
        archive, out = self.put("pkg", tar([("a", b"x"), ("b", b"x")])), os.path.join(self.dir, "out")
        before = self.fds()
        with self.assertRaisesRegex(OSError, "Input/output error"):
            unpack.unpack(archive, out)
        self.assertFalse(os.path.exists(out))
        self.assertEqual(self.fds(), before)

    @unittest.skipUnless(sys.platform == "linux", "only there")
    def test_real_call(self):
        self.assertTrue(unpack.Calm.call)
        archive = self.put("pkg", tar([("a", b"x" * 5000000)]))
        got = self.run_job("unpack", archive, os.path.join(self.dir, "out"))
        self.assertEqual(got, {"files": 1, "bytes": 5000000})


if __name__ == "__main__":
    unittest.main()
