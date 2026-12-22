#!/usr/bin/env python3
"""Turn Surge XT .fxp patches into .vstpreset files for the Push 3 User Library.

Push's browser hides plugins, but the PLUGINS tab (push-manager) and Browser
Bridge list a plugin's .vstpreset files from the User Library. Surge ships its
factory patches as .fxp, so this converts them. No Live, no Surge needed.

    ./scripts/VST/surge-fxp-to-vstpreset.py \\
        "/Library/Application Support/Surge XT/patches_factory" \\
        --out out-surge --install push.local

How the files are built (read from a .vstpreset that Live saved for Surge XT;
code in hacks/push-manager/src/plugins/helper/formats.py):

  .fxp           'CcnK' header, 60 bytes, then the patch chunk.
  patch chunk    'sub3' + xml size + ... + XML + 4108 bytes of tail data.
  Comp state     the same patch chunk, then 16 zero bytes and 'JUCEPrivateData'
                 (the JUCE VST3 wrapper's end mark). Surge loads both with the
                 same code, so the chunk needs no conversion.
  .vstpreset     'VST3', version 1, the plugin class ID as 32 ASCII hex digits,
                 the offset of the chunk list, then the chunks 'Comp' (state),
                 'Cont' (empty) and 'Info' (MetaInfo XML), then the list.

With --folders the files keep the source's category folders (Basses/, Pads/ ...).
Names are "<Category> - <Patch>" so two patches with the same name in
different folders stay apart: PushHack finds a preset by name.
"""
import argparse
import importlib.util
import os
import re
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location(
    "formats", os.path.join(HERE, "../../hacks/push-manager/src/plugins/helper/formats.py"))
formats = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(formats)

USER_LIBRARY = "/data/Music/Ableton/User Library"
DEFAULT_SUBDIR = "Surge XT Factory"


def convert(src_root, out_dir, class_id, subdir, folders=False):
    made, skipped = [], []
    used = {}
    for dirpath, _, files in sorted(os.walk(src_root)):
        for fn in sorted(files):
            if not fn.lower().endswith(".fxp"):
                continue
            path = os.path.join(dirpath, fn)
            rel = os.path.relpath(dirpath, src_root)
            category = "Patches" if rel == "." else rel.split(os.sep)[0]
            try:
                with open(path, "rb") as f:
                    chunk = formats.fxp_chunk(f.read())
            except (ValueError, struct.error) as e:
                skipped.append((path, str(e)))
                continue
            name = formats.patch_name(chunk, os.path.splitext(fn)[0])
            base = formats.safe("%s - %s" % (category, name))
            n = used.get(base, 0)
            used[base] = n + 1
            if n:
                base = "%s (%d)" % (base, n + 1)
            target_dir = os.path.join(out_dir, subdir) if subdir else out_dir
            if folders and rel != ".":
                target_dir = os.path.join(target_dir, rel)  # same folders as the source
            os.makedirs(target_dir, exist_ok=True)
            target = os.path.join(target_dir, base + ".vstpreset")
            with open(target, "wb") as f:
                f.write(formats.vstpreset(formats.Preset(
                    class_id, category, name, formats.surge_comp(chunk), formats.SURGE_XT_INFO)))
            made.append(target)
    return made, skipped


def install(host, out_dir, subdir):
    src = os.path.join(out_dir, subdir) if subdir else out_dir
    dst = "%s/%s" % (USER_LIBRARY, subdir) if subdir else USER_LIBRARY
    subprocess.run(["ssh", "root@" + host, "mkdir -p '%s'" % dst], check=True)
    subprocess.run(["rsync", "-a", src + "/", "root@%s:%s/" % (host, dst)], check=True)
    subprocess.run(["ssh", "root@" + host, "chown -R ableton:users '%s'" % dst], check=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("source", help="folder with .fxp patches (searched recursively)")
    ap.add_argument("--out", default="out-surge", help="local output folder")
    ap.add_argument("--subdir", default=DEFAULT_SUBDIR,
                    help="folder inside the User Library (default: %(default)s); '' for none")
    ap.add_argument("--folders", action="store_true",
                    help="keep the source's category folders (names stay '<Category> - <Patch>')")
    ap.add_argument("--class-id", default=formats.SURGE_XT_CLASS_ID,
                    help="plugin class ID, 32 hex digits (default: Surge XT)")
    ap.add_argument("--install", metavar="HOST", help="copy the result to Push over ssh")
    a = ap.parse_args()

    class_id = re.sub(r"[^0-9A-Fa-f]", "", a.class_id).upper()
    if len(class_id) != 32:
        ap.error("--class-id needs 32 hex digits")
    made, skipped = convert(a.source, a.out, class_id, a.subdir, a.folders)
    print("wrote %d presets to %s" % (len(made), a.out))
    for path, why in skipped:
        print("skipped %s: %s" % (path, why), file=sys.stderr)
    if a.install and made:
        install(a.install, a.out, a.subdir)
        print("installed to %s on %s" % (USER_LIBRARY, a.install))


if __name__ == "__main__":
    main()
