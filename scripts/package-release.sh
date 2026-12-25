#!/usr/bin/env bash
# scripts/package-release.sh -- build the Push Hack release files into dist/.
#
# Makes, from VERSION, brand.env and the Makefiles:
#   dist/<SLUG>-<version>.tar.gz      push-manager, push-catalog, push_hook.so, the start check
#                                     of push-display (known-os, guard-watch, start-guard), the
#                                     PushHack Remote Script (remote-script/PushHack/),
#                                     manifest.json
#   dist/manifest.json                the manifest plus the tarball's name, size and
#                                     SHA-256, readable without the tarball
#
# Last line: one number for the files in it, the SHA-256 of the sorted lines
# "<sha256>  <path>". The same source gives the same number on every computer. Not of
# the archive, that has times in it.
#
# push_hook.so is taken from the commit as it is: it builds through Docker
# and is not rebuilt here. Nothing is signed here: scripts/sign-release.sh does that,
# and Push Manager refuses a release without it.
#
# Usage: scripts/package-release.sh [expected-tag]
#   expected-tag  e.g. v0.1.10-alpha. The script stops if it differs from VERSION.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
source ./brand.env

# PUSH_HACK_VERSION overrides VERSION for a bench build only (never for a release).
VERSION="${PUSH_HACK_VERSION:-$(tr -d '[:space:]' < VERSION)}"
export PUSH_HACK_VERSION="$VERSION"
if [[ -n "${1:-}" && "$1" != "v${VERSION}" ]]; then
    echo "error: tag $1 does not match VERSION $VERSION" >&2
    exit 1
fi

# Number that the service scripts on the Push must have (install.sh writes it). The update
# from the Push refuses a release without it.
# install.sh has no JSON reader, it wants the number on its own line. Both must read the same.
LAYOUT="$(source lib/common.sh && layout_number)" || exit 1
python3 -c '
import json, sys
n = json.load(open("releasemeta.json")).get("layout")
sys.exit(type(n) is not int or n < 1 or str(n) != sys.argv[1])' "$LAYOUT" || {
    echo "error: layout in releasemeta.json is not good, or install.sh reads another one: $LAYOUT" >&2
    exit 1
}

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

make -C hacks/push-manager
make -C hacks/push-catalog
HOOK=hacks/push-display/push_hook.so
[[ -f "$HOOK" ]] || { echo "error: $HOOK missing" >&2; exit 1; }
# Start check of push-display. start-guard last: it needs the other two.
GUARD=(known-os guard-watch start-guard)
for f in "${GUARD[@]}"; do
    [[ -s "hacks/push-display/$f" ]] || { echo "error: hacks/push-display/$f missing" >&2; exit 1; }
done

PKG="${SLUG}-${VERSION}"
rm -rf dist
mkdir -p "dist/${PKG}/push-manager" "dist/${PKG}/push-catalog" "dist/${PKG}/push-display"
cp hacks/push-manager/build/push-manager "dist/${PKG}/push-manager/push-manager"
cp hacks/push-catalog/build/push-catalog "dist/${PKG}/push-catalog/push-catalog"
cp "$HOOK" "dist/${PKG}/push-display/push_hook.so"
for f in "${GUARD[@]}"; do cp "hacks/push-display/$f" "dist/${PKG}/push-display/$f"; done
# Modes as push_guard_files (lib/common.sh) sets them
chmod 644 "dist/${PKG}/push-display/known-os"
chmod 755 "dist/${PKG}/push-display/guard-watch" "dist/${PKG}/push-display/start-guard"
chmod +x "dist/${PKG}/push-manager/push-manager" "dist/${PKG}/push-catalog/push-catalog"

# The PushHack Remote Script, without Python caches and Mac metadata. The
# on-device update swaps this whole folder. releasemeta.json
# "include_remote_script": false leaves it out of the release (0.1.16: the
# 0.1.15 updater cannot install a folder it does not know).
INCLUDE_SCRIPT="$(python3 -c 'import json; print(str(json.load(open("releasemeta.json")).get("include_remote_script", True)).lower())')"
SCRIPT_VERSION=""
if [[ "$INCLUDE_SCRIPT" == "true" ]]; then
    mkdir -p "dist/${PKG}/remote-script"
    (cd remote-script && tar -cf - --exclude='__pycache__' --exclude='*.pyc' --exclude='.DS_Store' --exclude='._*' PushHack) | tar -xf - -C "dist/${PKG}/remote-script"
    [[ -f "dist/${PKG}/remote-script/PushHack/__init__.py" ]] || { echo "error: remote-script/PushHack/__init__.py missing" >&2; exit 1; }
    SCRIPT_VERSION="$(sed -n 's/^SCRIPT_VERSION = "\(.*\)"/\1/p' remote-script/PushHack/protocol.py)"
    [[ -n "$SCRIPT_VERSION" ]] || { echo "error: SCRIPT_VERSION not found in protocol.py" >&2; exit 1; }
fi

# The hook's shared-memory version. push-manager compares it with the hook
# already loaded in Push3 and refuses an update that would not match.
SHM_PROTOCOL="$(sed -n 's/^pub const SHM_VERSION: u32 = \([0-9]*\);.*/\1/p' crates/push-shm/src/lib.rs)"
[[ -n "$SHM_PROTOCOL" ]] || { echo "error: SHM_VERSION not found in crates/push-shm/src/lib.rs" >&2; exit 1; }

# One line per file: "<sha256>  <path>". Python turns them into JSON.
(cd "dist/${PKG}" && sha256 push-manager/push-manager push-catalog/push-catalog push-display/push_hook.so \
    "${GUARD[@]/#/push-display/}" \
    $([[ -d remote-script ]] && find remote-script -type f | LC_ALL=C sort)) > dist/files.txt
python3 - "$VERSION" "$SHM_PROTOCOL" "dist/${PKG}" "$SCRIPT_VERSION" <<'PY'
import json, os, sys, datetime
version, shm, root, script = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
meta = json.load(open("releasemeta.json"))
files = []
for line in open("dist/files.txt"):
    digest, path = line.split(None, 1)
    path = path.strip()
    files.append({"path": path, "sha256": digest, "size": os.path.getsize(os.path.join(root, path))})
manifest = {
    "version": version,
    "built_at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "shm_protocol": shm,
    "layout": meta["layout"],
    **({"remote_script_version": script} if script else {}),
    "files": files,
}
json.dump(manifest, open(os.path.join(root, "manifest.json"), "w"), indent=2)
PY
NUMBER="$(LC_ALL=C sort dist/files.txt | sha256 | cut -d' ' -f1)"
rm dist/files.txt
cp "dist/${PKG}/manifest.json" dist/manifest.json

# Not who built it, no Mac attributes. Mac's tar and GNU tar say it differently.
if tar --version | grep -q bsdtar; then
    PLAIN=(--no-xattrs --uid 0 --gid 0 --uname "" --gname "")
else
    PLAIN=(--owner=0 --group=0 --numeric-owner)
fi
COPYFILE_DISABLE=1 tar "${PLAIN[@]}" -czf "dist/${PKG}.tar.gz" -C dist "${PKG}"
rm -rf "dist/${PKG}"

# The manifest in the tarball cannot hold the tarball's own hash, so the loose
# copy gets it added.
TAR_SHA="$(cd dist && sha256 "${PKG}.tar.gz" | cut -d' ' -f1)"
python3 - "${PKG}.tar.gz" "$TAR_SHA" <<'PY'
import json, os, sys
name, digest = sys.argv[1], sys.argv[2]
m = json.load(open("dist/manifest.json"))
m["tarball"] = {"name": name, "sha256": digest, "size": os.path.getsize(os.path.join("dist", name))}
json.dump(m, open("dist/manifest.json", "w"), indent=2)
PY

echo "Built:"
ls -l dist
echo "Number of the files (the same for every build of this source):"
echo "$NUMBER"
