#!/usr/bin/env python3
"""Run: python3 hacks/push-manager/src/plugins/helper/test_formats.py"""
import io
import json
import struct
import tempfile
import tracemalloc
import os
import unittest
import zipfile
from unittest import mock

import formats

SURGE_ID = "ABCDEF019182FAEB566D624153675854"
VITAL_ID = "56535456697461766974616C00000000"
DIVA_ID = "D39D5B69D6AF42FA1234567844695661"
H2P = b"/*@Meta\n*/\n#AM=Diva\n#Vers=1\n"


def vital(style):
    return json.dumps({"preset_style": style, "settings": {"volume": 1.5}}).encode()


def surge_chunk(name):
    xml = ('<patch><meta name="%s"/></patch>' % name).encode()
    return b"sub3" + struct.pack("<I", len(xml)) + bytes(24) + xml + bytes(16)


def fxp(chunk):
    return b"CcnK" + bytes(4) + b"FPCh" + bytes(44) + struct.pack(">I", len(chunk)) + chunk


def bank(members, method=zipfile.ZIP_DEFLATED):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", method) as z:
        for name, data in members:
            z.writestr(name, data)
    return buf.getvalue()


def spoil(data):
    """Overwrite first member's packed bytes."""
    at = 30 + struct.unpack("<H", data[26:28])[0] + struct.unpack("<H", data[28:30])[0]
    return data[:at + 4] + b"\xff" * 12 + data[at + 16:]


class Case(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name

    def read(self, rel, data):
        path = os.path.join(self.dir, os.path.basename(rel))
        with open(path, "wb") as f:
            f.write(data)
        return formats.read(path, rel)


class ReadTest(Case):
    def test_vital(self):
        (p,) = self.read("x/One.vital", vital("Bass"))
        self.assertEqual((p.class_id, p.style, p.name), (VITAL_ID, "Bass", "One"))
        self.assertTrue(p.comp.startswith(b"VstW"))
        self.assertIn(b"'Vital Audio'", p.info)
        (p,) = self.read("Two.vital", vital(""))
        self.assertEqual(p.style, "Other")

    def test_bank(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as z:
            z.writestr("b/One.vital", vital("Bass"))
            z.writestr("b/Two.vital", vital("Pad"))
            z.writestr("b/._x.vital", b"junk")
        got = self.read("b.vitalbank", buf.getvalue())
        self.assertEqual([p.name for p in got], ["One", "Two"])

    def test_supermassive(self):
        xml = b'<ValhallaSupermassive pluginVersion="2.0.0" presetName="Big &amp; Wide" Mix="1.0"\r\n    Mode="0.6"/>'
        head = b'<?xml version="1.0" encoding="UTF-8"?>\r\n\r\n'
        (p,) = self.read("Factory/ECHOES/x.vpreset", head + xml + b"\r\n")
        self.assertEqual((p.class_id, p.style, p.name),
                         ("565354734D617376616C68616C6C6173", "ECHOES", "Big & Wide"))
        self.assertEqual(p.comp, b"VC2!" + struct.pack("<I", len(xml) + 1) + xml + b"\0")
        self.assertEqual(formats.split(formats.vstpreset(p)), (p.class_id, p.comp))
        (p,) = self.read("x.vpreset", xml.replace(b"Big &amp; Wide", b" "))
        self.assertEqual((p.style, p.name), ("", "x"))
        self.assertEqual(self.read("x.vpreset", head + b'<ValhallaRoom presetName="a"/>'), [])
        for cut in (head + xml[:-20], head + xml[:-1]):
            with self.assertRaises(ValueError):
                self.read("x.vpreset", cut)

    def test_surge(self):
        chunk = surge_chunk("Deep")
        (p,) = self.read("Basses/A.fxp", fxp(chunk))
        self.assertEqual((p.class_id, p.style, p.name), (SURGE_ID, "Basses", "Deep"))
        self.assertEqual(p.comp, chunk + bytes(16) + b"JUCEPrivateData")
        (p,) = self.read("Author/Pads/A.fxp", fxp(chunk))
        self.assertEqual(p.style, "Pads")

    def test_diva(self):
        (p,) = self.read("3 Keys/Soft.h2p", H2P)
        self.assertEqual((p.class_id, p.style, p.name), (DIVA_ID, "Keys", "Soft"))
        self.assertEqual(p.comp, b"#pgm=Soft.h2p\n" + H2P)

    def test_by_content(self):
        (p,) = self.read("Basses/A.bin", fxp(surge_chunk("Deep")))
        self.assertEqual(p.class_id, SURGE_ID)
        (p,) = self.read("A.json", vital("Bass"))
        self.assertEqual(p.class_id, VITAL_ID)

    def test_unknown(self):
        for rel, data in (("a.txt", b"hello"), ("a.json", b'{"settings": {}}'),
                          ("a.fxp", fxp(b"abcd" + bytes(40))), ("a.h2p", b"#AM=Zebra\n"),
                          ("._a.vital", b"junk")):
            self.assertEqual(self.read(rel, data), [], rel)

    def test_damaged(self):
        good = fxp(surge_chunk("Deep"))
        preset = formats.vstpreset(formats.Preset(VITAL_ID, "", "a", b"comp", b"info"))
        for rel, data in (("a.fxp", good[:-5]), ("a.fxp", good[:58]), ("a.fxp", b"nope"),
                          ("a.fxp", fxp(b"sub3")), ("a.fxp", b"CcnK" + bytes(6)), ("a.vital", b"not json"),
                          ("a.vital", b"[1]"), ("a.vitalbank", b"x"),
                          ("a.vstpreset", preset[:30]), ("a.vstpreset", preset[:-9]),
                          ("a.vstpreset", b"junk")):
            with self.assertRaises(ValueError, msg=(rel, data[:8])):
                self.read(rel, data)


class BankTest(Case):
    def test_damaged_member(self):
        for method in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED, zipfile.ZIP_BZIP2, zipfile.ZIP_LZMA):
            data = spoil(bank([("One.vital", vital("Bass") * 20)], method))
            with self.assertRaises(ValueError, msg=method):
                self.read("a.vitalbank", data)

    def test_missing_file(self):
        with self.assertRaises(OSError):
            formats.read(os.path.join(self.dir, "no.vitalbank"), "no.vitalbank")

    def test_limits(self):
        self.assertEqual((formats.BANK_MAX_MEMBER, formats.BANK_MAX_TOTAL, formats.BANK_MAX_MEMBERS),
                         (64 << 20, 1 << 30, 5000))
        one = vital("Bass")
        data = bank([("One.vital", one), ("Two.vital", one), ("readme.txt", b"x")])
        fits = {"BANK_MAX_MEMBER": len(one), "BANK_MAX_TOTAL": 2 * len(one) + 1, "BANK_MAX_MEMBERS": 3}
        with mock.patch.multiple(formats, **fits):
            self.assertEqual(len(self.read("a.vitalbank", data)), 2)
        for name, limit in fits.items():
            # nothing unpacked when over
            with mock.patch.object(formats, name, limit - 1), \
                    mock.patch.object(zipfile.ZipFile, "open", return_value=io.BytesIO()) as opened:
                with self.assertRaises(ValueError, msg=name):
                    self.read("a.vitalbank", data)
                opened.assert_not_called()

    def test_long_list_refused_unread(self):
        # zipfile loads the whole list first: refuse before that
        self.assertEqual(formats.BANK_MAX_DIRECTORY, 1 << 20)
        data = bank([("One.vital", vital("Bass")), ("Two.vital", vital("Bass"))])
        size = 2 * (46 + len("One.vital"))
        with mock.patch.object(formats, "BANK_MAX_DIRECTORY", size):
            self.assertEqual(len(self.read("a.vitalbank", data)), 2)
        with mock.patch.object(formats, "BANK_MAX_DIRECTORY", size - 1), \
                mock.patch.object(zipfile, "ZipFile") as opened:
            with self.assertRaises(ValueError):
                self.read("a.vitalbank", data)
            opened.assert_not_called()

    def test_lying_size(self):
        # real deflate, content far over limit, declared 10 bytes
        data = bytearray(bank([("One.vital", bytes(8 << 20))]))
        for sig, at in ((b"PK\x03\x04", 22), (b"PK\x01\x02", 24)):
            i = data.index(sig) + at
            data[i:i + 4] = struct.pack("<I", 10)
        path = os.path.join(self.dir, "a.vitalbank")
        with open(path, "wb") as f:
            f.write(data)
        tracemalloc.start()
        self.addCleanup(tracemalloc.stop)
        with mock.patch.object(formats, "BANK_MAX_MEMBER", 1000):
            with self.assertRaises(ValueError):
                formats.read(path, "a.vitalbank")
        self.assertLess(tracemalloc.get_traced_memory()[1], 1 << 20)

    def test_other_codecs_refused(self):
        # bzip2/lzma output can't be capped: not opened at all
        for method in (zipfile.ZIP_BZIP2, zipfile.ZIP_LZMA):
            data = bank([("One.vital", vital("Bass"))], method)
            with mock.patch.object(zipfile.ZipFile, "open", return_value=io.BytesIO()) as opened:
                with self.assertRaises(ValueError, msg=method):
                    self.read("a.vitalbank", data)
                opened.assert_not_called()

    def test_member_read_is_capped(self):
        # even if zipfile gave more than declared
        class Endless(io.RawIOBase):
            given = 0

            def read(self, n=-1):
                assert 0 < n <= 1 << 16, n
                Endless.given += n
                return b"x" * n
        data = bank([("One.vital", vital("Bass"))])
        with mock.patch.object(formats, "BANK_MAX_MEMBER", 100000), \
                mock.patch.object(zipfile.ZipFile, "open", return_value=Endless()):
            with self.assertRaises(ValueError):
                self.read("a.vitalbank", data)
        self.assertLessEqual(Endless.given, 100001)


class UnknownTest(Case):
    def test_magic_without_extension(self):
        preset = formats.vstpreset(formats.Preset(VITAL_ID, "", "a", b"comp", b"info"))
        junk = (b"VST3", b"VST3 notes", preset[:-9], b"PK", b"PK\x03\x04junk",
                bank([("One.vital", b"not json")]), spoil(bank([("One.vital", vital("B") * 20)])))
        for data in junk:
            self.assertEqual(self.read("a.bin", data), [], data[:8])
        for rel, data in (("a.vstpreset", b"VST3 notes"), ("a.vitalbank", b"PK"),
                          ("a.vital", b"PK\x03\x04junk"),
                          ("a.vitalbank", bank([("One.vital", b"not json")]))):
            with self.assertRaises(ValueError, msg=(rel, data[:8])):
                self.read(rel, data)


class WriteTest(Case):
    def test_vstpreset_roundtrip(self):
        p = formats.Preset(VITAL_ID, "Bass", "One", b"state", b"<xml/>")
        data = formats.vstpreset(p)
        self.assertEqual(formats.split(data), (p.class_id, p.comp))
        (got,) = self.read("Some Dir/Bass - One.vstpreset", data)
        self.assertEqual(got, formats.Preset(VITAL_ID, "", "Bass - One", b"state", b"<xml/>"))
        self.assertEqual(formats.file_name(got, set()), "Bass - One.vstpreset")
        self.assertEqual(formats.vstpreset(got), data)

    def test_cont(self):
        # Diva keeps state in Cont too, others leave it empty
        def size(p, i):  # chunk size from the list: 0 Comp, 1 Cont
            data = formats.vstpreset(p)
            (off,) = struct.unpack("<Q", data[40:48])
            return struct.unpack("<Q", data[off + 8 + 20 * i + 12:off + 8 + 20 * i + 20])[0]
        (d,) = self.read("Soft.h2p", H2P)
        self.assertEqual(size(d, 1), len(d.comp))
        self.assertEqual(size(formats.Preset(VITAL_ID, "", "a", b"state", b""), 1), 0)

    def test_digest(self):
        p = formats.Preset(VITAL_ID, "Bass", "One", b"state", b"")
        self.assertEqual(formats.digest(p), formats.digest(p._replace(style="", name="x", info=b"i")))
        self.assertNotEqual(formats.digest(p), formats.digest(p._replace(comp=b"other")))
        self.assertNotEqual(formats.digest(p), formats.digest(p._replace(class_id=SURGE_ID)))
        self.assertEqual(len(formats.digest(p)), 64)

    def test_names(self):
        def p(name, style=""):
            return formats.Preset(VITAL_ID, style, name, b"", b"")
        used = set()
        self.assertEqual(formats.file_name(p("Ä"), used), "Ä.vstpreset")
        long = formats.file_name(p("x" + "Ä" * 299), used)  # 'x' puts byte 240 mid-character
        self.assertEqual(long, "x" + "Ä" * 119 + ".vstpreset")
        self.assertEqual(formats.file_name(p("a"), used), "a.vstpreset")
        self.assertEqual(formats.file_name(p("A"), used), "A (2).vstpreset")
        self.assertEqual(formats.file_name(p("b", "Pad"), used), "Pad - b.vstpreset")
        self.assertEqual(formats.file_name(p("../a/b:c\0d"), used), "-a-b-c-d.vstpreset")
        self.assertEqual(formats.file_name(p("..."), used), "patch.vstpreset")
        self.assertEqual(formats.file_name(p("bad\udcff"), used), "bad-.vstpreset")
        # many clashes of a long name still fit, none overwrites another
        names = [formats.file_name(p("y" * 300), used) for _ in range(120)]
        self.assertEqual(len(set(names)), 120)
        self.assertLessEqual(max(len(n.encode()) for n in names), 255)
        self.assertEqual(names[1], "y" * 240 + " (2).vstpreset")


if __name__ == "__main__":
    unittest.main()
