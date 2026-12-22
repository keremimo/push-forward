#!/usr/bin/env python3
"""Run: python3 hacks/push-manager/src/plugins/helper/test_formats.py"""
import io
import json
import struct
import tempfile
import os
import unittest
import zipfile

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
