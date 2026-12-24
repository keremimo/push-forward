#!/usr/bin/env bash
# Kill Windows plugins' processes in every way we know, and look if the host lives on. Needs Docker.
#
#   bridge/test.sh BUILD [CASE...]    BUILD: a folder made by build.sh. All cases if none is given
#
# Prints one line per case, exit 0 only if all are ok. BRIDGE_PLUGINS: folder with more Windows
# plugins (<Name>.vst3 bundles) that get the short cases. They are copied in, never kept.
# BRIDGE_WORK: as in build.sh.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
[ $# -ge 1 ] || { sed -n '4,8s/^# *//p' "$0" >&2; exit 2; }
WORK=${BRIDGE_WORK:-$HERE/.build}
BUILD=$(cd "$1/yabridge" && pwd)
shift
mkdir -p "$WORK/send"
docker build -q --platform linux/amd64 -t bridge-box - <"$HERE/Dockerfile" >&2
"$HERE/fetch.sh" "$WORK/sources"
SEND=$(mktemp -d "$WORK/send/XXXXXX")
trap 'rm -rf "$SEND"' EXIT
cp -R "$HERE/test" "$BUILD" "$SEND/"
cp "$WORK/sources/vst3_pluginterfaces.tar" "$SEND/"
mkdir "$SEND/plugins"
[ -z "${BRIDGE_PLUGINS-}" ] || cp -R "$BRIDGE_PLUGINS"/*.vst3 "$SEND/plugins/"
# SYS_NICE: yabridge asks for realtime priority. fsize: a wild log must not fill the disk.
sh "$HERE/../scripts/box.sh" bridge-box /w "$SEND" "test yabridge plugins vst3_pluginterfaces.tar" \
    "--platform linux/amd64 --name bridge-test-$$ --network none --shm-size 256m --ulimit fsize=200000000 --ulimit core=0 -e VERBOSE" \
    sh test/run.sh "$@"
