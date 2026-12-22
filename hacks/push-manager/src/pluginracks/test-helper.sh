#!/bin/sh
# Run the plugin_info.py "info" test in Ubuntu 22.04 (Push's glibc) against
# the ldexample bundle (mounted at its build path: livedevice.json has absolute paths), built from the committed core/livedevice/vst3/livedevice.so.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
LD=$HERE/../../../../core/livedevice
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir "$T/vst3"
# ldexample installs the bundle and writes classes.json; then it is stopped
(cd "$LD" && go build -o "$T/ldexample" ./cmd/ldexample)
"$T/ldexample" -so "$LD/vst3/livedevice.so" -vst3 "$T/vst3" -socket "$T/ld.sock" >"$T/log" 2>&1 &
PID=$!
i=0
while [ ! -f "$T/vst3/PushHackExample.vst3/Contents/Resources/classes.json" ] && [ $i -lt 50 ]; do
  sleep 0.1; i=$((i+1))
done
kill $PID 2>/dev/null || true
wait $PID 2>/dev/null || true
docker run --rm --platform linux/amd64 \
  -v "$HERE":/t:ro -v "$T/vst3":"$T/vst3":ro \
  -e PLUGIN_INFO_BUNDLE="$T/vst3/PushHackExample.vst3" \
  ubuntu:22.04 sh -c 'apt-get update -qq >/dev/null && apt-get install -y -qq python3 >/dev/null && cd /t && python3 -B -m unittest test_plugin_info -v'
