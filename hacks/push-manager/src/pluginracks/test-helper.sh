#!/bin/sh
# Run the plugin_info.py "info" test in Ubuntu 22.04 (Push's glibc) against the plugin of
# crates/push-device/examples/devices.rs, which installs it there.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$HERE/../../../..
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
cp -R "$HERE/plugin_info.py" "$HERE/test_plugin_info.py" "$HERE/testdata" "$T/"
"$ROOT/scripts/rust-program.sh" push-device/devices "$T/devices"
# A copy of the files, never a mounted folder: scripts/box.sh
BOX_USER=root sh "$ROOT/scripts/box.sh" ubuntu:22.04 /t "$T" . \
  "--platform linux/amd64 -e PLUGIN_INFO_BUNDLE=/v/PushHackExample.vst3" \
  sh -c './devices -vst3 /v -racks /r -socket /s >/log 2>&1 & PID=$!
    apt-get update -qq >/dev/null && apt-get install -y -qq python3 >/dev/null
    kill $PID
    [ -f /v/PushHackExample.vst3/Contents/Resources/classes.json ] || { cat /log; echo "FAIL: no plugin"; exit 1; }
    python3 -B -m unittest test_plugin_info -v'
