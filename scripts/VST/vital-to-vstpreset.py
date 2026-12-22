#!/usr/bin/env python3
"""Turn Vital presets (.vital, .vitalbank) into .vstpreset files for the Push 3 User Library.

Vital has no preset parameter and its window cannot show on Push, so a preset must
come from Push's or Live's browser. No Live and no Vital needed for the conversion.

    ./scripts/VST/vital-to-vstpreset.py "My Vital presets" --install push.local

How the files are built (read from the state that Vital 1.5.5 gives its host):

  .vital         JSON, one preset.
  .vitalbank     a zip with .vital files in it.
  Comp state     'VstW', 8, 1, 0 (big-endian), then a VST2 bank header: 'CcnK',
                 size, 'FBCh', 2, 'Vita', version, zeros, chunk size. Then the
                 same JSON, a zero byte, 16 zero bytes and 'JUCEPrivateData'.

The other chunks of a .vstpreset are the same for every plugin, see
surge-fxp-to-vstpreset.py. Names are "<Style> - <Preset>".
"""
import argparse
import importlib.util
import json
import os
import struct
import sys
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location(
    "surge", os.path.join(HERE, "surge-fxp-to-vstpreset.py"))
surge = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(surge)

VITAL_CLASS_ID = "56535456697461766974616C00000000"
VITAL_VERSION = 0x00010505
INFO_XML = (surge.INFO_XML.replace(b"'Surge XT'", b"'Vital'")
            .replace(b"'Surge Synth Team'", b"'Vital Audio'"))


def comp_state(text):
    """Vital's component state for one preset, given its JSON as bytes."""
    chunk = text + b"\0" + surge.JUCE_END_MARK
    bank = b"FBCh" + struct.pack(">I", 2) + b"Vita" + struct.pack(">I", VITAL_VERSION)
    bank += bytes(132) + struct.pack(">I", len(chunk)) + chunk
    return b"VstW" + struct.pack(">III", 8, 1, 0) + b"CcnK" + struct.pack(">I", len(bank)) + bank


def parse(data):
    """(JSON bytes, style) of one preset. ValueError when it is not one."""
    doc = json.loads(data.decode("utf-8"))
    if not isinstance(doc, dict) or not isinstance(doc.get("settings"), dict):
        raise ValueError("no Vital settings in the file")
    return (json.dumps(doc, separators=(",", ":"), ensure_ascii=False).encode("utf-8"),
            str(doc.get("preset_style") or ""))


def presets(src):
    """Yield (label, file name, bytes or error) for every preset under src."""
    for dirpath, dirs, files in os.walk(src):
        dirs.sort()
        for fn in sorted(files):
            path = os.path.join(dirpath, fn)
            low = fn.lower()
            if fn.startswith("._") or not low.endswith((".vital", ".vitalbank")):
                continue
            try:
                if low.endswith(".vital"):
                    with open(path, "rb") as f:
                        yield path, fn, f.read()
                    continue
                with zipfile.ZipFile(path) as z:  # read only, nothing is unpacked to disk
                    for m in sorted(z.namelist()):
                        base = m.rsplit("/", 1)[-1]
                        if base.lower().endswith(".vital") and not base.startswith("._"):
                            yield path + ":" + m, base, z.read(m)
            except (OSError, zipfile.BadZipFile) as e:
                yield path, fn, e


def convert(src, out_dir):
    made, skipped, used = [], [], set()
    os.makedirs(out_dir, exist_ok=True)
    for label, fn, data in presets(src):
        try:
            if isinstance(data, Exception):
                raise ValueError(str(data))
            text, style = parse(data)
        except ValueError as e:
            skipped.append((label, str(e)))
            continue
        base = surge.safe("%s - %s" % (style or "Other", os.path.splitext(fn)[0]))
        name, n = base, 1
        while name.lower() in used:
            n += 1
            name = "%s (%d)" % (base, n)
        used.add(name.lower())
        target = os.path.join(out_dir, name + ".vstpreset")
        with open(target, "wb") as f:
            f.write(surge.vstpreset(VITAL_CLASS_ID, comp_state(text), INFO_XML))
        made.append(target)
    return made, skipped


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("source", help="folder with .vital or .vitalbank files (searched recursively)")
    ap.add_argument("--out", default="out-vital", help="local output folder")
    ap.add_argument("--subdir", default="Vital Presets",
                    help="folder inside the User Library (default: %(default)s)")
    ap.add_argument("--install", metavar="HOST", help="copy the result to Push over ssh")
    a = ap.parse_args()
    made, skipped = convert(a.source, os.path.join(a.out, a.subdir))
    print("wrote %d presets to %s" % (len(made), a.out))
    for path, why in skipped:
        print("skipped %s: %s" % (path, why), file=sys.stderr)
    if a.install and made:
        surge.install(a.install, a.out, a.subdir)
        print("installed to %s/%s on %s" % (surge.USER_LIBRARY, a.subdir, a.install))


if __name__ == "__main__":
    main()
