#!/usr/bin/env bash
# Pack a build for Push Manager: one .tar.gz, the same bytes for the same files. Needs python3.
#
#   bridge/pack.sh FOLDER OUT     FOLDER: with the yabridge folder of build.sh in it. OUT: the new file
#
# Prints size and SHA-256. Both belong into hacks/push-manager/daemon/src/winplugins/host.rs.
set -euo pipefail
[ $# -eq 2 ] || { sed -n '4s/^# *//p' "$0" >&2; exit 2; }
python3 -I - "$1/yabridge" "$2" <<'PY'
import gzip, hashlib, io, os, sys, tarfile

folder, out = sys.argv[1:]
RUNS = {"yabridge-host.exe", "yabridge-host.exe.so", "libyabridge-vst3.so", "libyabridge-chainloader-vst3.so"}
# license, notices and changes go with the programs, always
WANT = sorted(RUNS | {"CHANGES", "COPYING", "NOTICES"})
have = sorted(os.listdir(folder))
if have != WANT:
    sys.exit(f"{folder} holds {have}, not {WANT}")
packed = io.BytesIO()
with tarfile.open(fileobj=packed, mode="w", format=tarfile.USTAR_FORMAT) as tar:
    top = tarfile.TarInfo("yabridge")
    top.type, top.mode = tarfile.DIRTYPE, 0o755
    tar.addfile(top)  # time 0, owner 0, no names
    for name in WANT:
        with open(os.path.join(folder, name), "rb") as f:
            data = f.read()
        one = tarfile.TarInfo("yabridge/" + name)
        one.size, one.mode = len(data), 0o755 if name in RUNS else 0o644
        tar.addfile(one, io.BytesIO(data))
data = gzip.compress(packed.getvalue(), 9, mtime=0)
with open(out, "wb") as f:
    f.write(data)
print(len(data), hashlib.sha256(data).hexdigest(), out)
PY
