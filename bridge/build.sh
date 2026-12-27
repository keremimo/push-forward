#!/usr/bin/env bash
# Build our yabridge for the Push. Needs Docker and git.
#
#   bridge/build.sh OUT           with our patches, into OUT/yabridge
#   bridge/build.sh --plain OUT   yabridge as it is, to compare
#
# Sources and scratch: BRIDGE_WORK, or bridge/.build (git ignores it).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
KIND=patched
if [ "${1-}" = --plain ]; then KIND=plain; shift; fi
[ $# -eq 1 ] || { sed -n '4,5s/^# *//p' "$0" >&2; exit 2; }
WORK=${BRIDGE_WORK:-$HERE/.build}
mkdir -p "$WORK/send" "$1"
OUT=$(cd "$1" && pwd)

docker build -q --platform linux/amd64 -t bridge-box - <"$HERE/Dockerfile" >&2
"$HERE/fetch.sh" "$WORK/sources"
SEND=$(mktemp -d "$WORK/send/XXXXXX")
trap 'rm -rf "$SEND"' EXIT
mkdir "$SEND/sources"
cp "$WORK"/sources/*.tar "$SEND/sources/"
# brand.env: its name goes into the version and the notes of the build
cp -R "$HERE/patches" "$HERE/inside.sh" "$HERE/sources.txt" "$HERE/../brand.env" "$SEND/"
BOX_USER=root sh "$HERE/../scripts/box.sh" bridge-box /w "$SEND" "sources patches inside.sh sources.txt brand.env" \
    "--platform linux/amd64 --name bridge-build-$KIND --network none" \
    sh inside.sh "$KIND" >"$SEND/out.tar"
rm -rf "$OUT/yabridge"
tar -xf "$SEND/out.tar" -C "$OUT"
