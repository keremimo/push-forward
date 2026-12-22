#!/usr/bin/env python3
"""Turn u-he Diva .h2p patches into .vstpreset files for the Push 3 User Library.

Push's browser hides plugins, but the PLUGINS tab (push-manager) and Browser
Bridge list a plugin's .vstpreset files from the User Library. Diva ships its
patches as .h2p text files, so this converts them. No Live, no Diva needed.

    ./scripts/VST/diva-h2p-to-vstpreset.py /Library/Audio/Presets/u-he/Diva \\
        --out out-diva --install push.local

How the files are built (read from a .vstpreset that Live saved for Diva 1.4.8;
code in hacks/push-manager/src/plugins/helper/formats.py):

  Comp state   "#pgm=<file>.h2p\\n" + the patch text. Diva keeps its state as
               the .h2p text itself. Diva rewrites some lines when it saves
               (Rev, extra keys, Meta). It reads an old .h2p fine, so the
               file is copied as is.
  Cont         same bytes as Comp.
  Info         MetaInfo XML, same as Live writes for Diva.
  .vstpreset   'VST3', version 1, class ID as 32 ASCII hex digits, offset of
               the chunk list, the chunks, then the list.

Names are "<Folder> - <Patch>": PushHack finds a preset by name. The first
folder under SOURCE is the folder, without its leading number. A patch in SOURCE
itself keeps its plain name. A top-level file with the same name and the same
bytes as one in a folder is skipped. The third-party "Click on the
sub-directories!" note is skipped, as it is not a patch.
"""
import argparse
import hashlib
import importlib.util
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location(
    "formats", os.path.join(HERE, "../../hacks/push-manager/src/plugins/helper/formats.py"))
formats = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(formats)

USER_LIBRARY = "/data/Music/Ableton/User Library"
DEFAULT_SUBDIR = "Diva Factory"

def find_patches(src_root):
    """(path, folder, stem) for each Diva .h2p. Top-level copies go last."""
    found = []
    for dirpath, _, files in os.walk(src_root):
        rel = os.path.relpath(dirpath, src_root)
        folder = "" if rel == "." else rel.split(os.sep)[0]
        for fn in files:
            if fn.lower().endswith(".h2p"):
                found.append((os.path.join(dirpath, fn), folder, fn[:-4]))
    found.sort(key=lambda t: (t[1] == "", t[0]))
    return found


def convert(src_root, out_dir, class_id, subdir):
    made, skipped = [], []
    used = {}
    seen = set()  # (stem, sha1): a top-level copy of a patch we already made
    target_dir = os.path.join(out_dir, subdir) if subdir else out_dir
    os.makedirs(target_dir, exist_ok=True)
    for path, folder, stem in find_patches(src_root):
        with open(path, "rb") as f:
            data = f.read()
        if stem.startswith("Click on the sub-directories"):
            skipped.append((path, "note, not a patch"))
            continue
        if b"#AM=Diva" not in data:
            skipped.append((path, "no '#AM=Diva' line"))
            continue
        key = (stem, hashlib.sha1(data).hexdigest())
        if key in seen:
            continue  # same patch, same bytes, already made from a folder
        seen.add(key)
        base = formats.safe("%s - %s" % (re.sub(r"^\d+\s+", "", folder), stem) if folder else stem)
        n = used.get(base, 0)
        used[base] = n + 1
        if n:
            base = "%s (%d)" % (base, n + 1)
        target = os.path.join(target_dir, base + ".vstpreset")
        with open(target, "wb") as f:
            f.write(formats.vstpreset(formats.Preset(
                class_id, folder, stem, formats.diva_comp(stem + ".h2p", data), formats.DIVA_INFO)))
        made.append(target)
    return made, skipped


def install(host, out_dir, subdir):
    src = os.path.join(out_dir, subdir) if subdir else out_dir
    dst = "%s/%s" % (USER_LIBRARY, subdir) if subdir else USER_LIBRARY
    subprocess.run(["ssh", "root@" + host, "mkdir -p '%s'" % dst], check=True)
    tar = subprocess.Popen(["tar", "-C", src, "-cf", "-", "."],
                           stdout=subprocess.PIPE, env=dict(os.environ, COPYFILE_DISABLE="1"))
    subprocess.run(["ssh", "root@" + host, "tar -C '%s' -xf -" % dst], stdin=tar.stdout, check=True)
    tar.wait()
    subprocess.run(["ssh", "root@" + host, "chown -R ableton:users '%s'" % dst], check=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("source", help="folder with .h2p patches (searched recursively)")
    ap.add_argument("--out", default="out-diva", help="local output folder")
    ap.add_argument("--subdir", default=DEFAULT_SUBDIR,
                    help="folder inside the User Library (default: %(default)s); '' for none")
    ap.add_argument("--class-id", default=formats.DIVA_CLASS_ID,
                    help="plugin class ID, 32 hex digits (default: Diva)")
    ap.add_argument("--install", metavar="HOST", help="copy the result to Push over ssh")
    a = ap.parse_args()

    class_id = re.sub(r"[^0-9A-Fa-f]", "", a.class_id).upper()
    if len(class_id) != 32:
        ap.error("--class-id needs 32 hex digits")
    made, skipped = convert(a.source, a.out, class_id, a.subdir)
    print("wrote %d presets to %s" % (len(made), a.out))
    for path, why in skipped:
        print("skipped %s: %s" % (path, why), file=sys.stderr)
    if a.install and made:
        install(a.install, a.out, a.subdir)
        print("installed to %s on %s" % (USER_LIBRARY, a.install))


if __name__ == "__main__":
    main()
