#!/bin/sh
# Builds the livedevice plugin (livedevice.so, committed next to this file)
# in Docker, then checks it against ../examples/devices.rs:
# Steinberg's validator, and a playtest of each example device (a note into
# the instrument, a tone through the effect, notes out of the MIDI device).
#
#   crates/push-device/plugin/build.sh          build and test
#   crates/push-device/plugin/build.sh test     test the committed livedevice.so
set -eu
cd "$(dirname "$0")"
IMAGE=push-hack-livedevice-builder
SDK_TAG=v3.8.1_build_84 # the VST3 SDK (MIT)

docker build -q --platform linux/amd64 -t "$IMAGE" . >/dev/null
if [ ! -d .sdk/pluginterfaces ]; then
  echo "== fetching the VST3 SDK $SDK_TAG"
  git clone --quiet --depth 1 --branch "$SDK_TAG" --recursive --shallow-submodules \
    https://github.com/steinbergmedia/vst3sdk.git .sdk
fi

# On a copy of the files, never a mounted folder (scripts/box.sh says why). From clean each time:
# an old object could stay after a change. The new plugin comes back on stdout, and only
# replaces the old one if all tests passed.
MODE=${1:-build}
NEW=livedevice.so.new
trap 'rm -f "$NEW" devices.new' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
(cd ../../.. && scripts/rust-program.sh push-device/devices "$OLDPWD/devices.new")
BOX_USER=root sh ../../../scripts/box.sh "$IMAGE" /plugin . "CMakeLists.txt source test livedevice.so .sdk devices.new" \
  "--platform linux/amd64 -e MODE=$MODE" sh -ec '
  exec 3>&1 1>&2
  cmake -S . -B .build -G Ninja -DCMAKE_BUILD_TYPE=Release >/dev/null
  if [ "$MODE" = build ]; then
    cmake --build .build > .build/log.txt 2>&1 || { grep -E "error|Error" -A3 .build/log.txt | head -40; exit 1; }
    cp .build/VST3/Release/livedevice.vst3/Contents/x86_64-linux/livedevice.so livedevice.so
    echo "== built livedevice.so ($(file -b livedevice.so | cut -d, -f1-2))"
  else
    cmake --build .build --target validator playtest > .build/log.txt 2>&1 || { tail -20 .build/log.txt; exit 1; }
  fi

  echo "== testing against examples/devices.rs"
  ./devices.new -vst3 /tmp/vst3 -socket /tmp/ld.sock -racks /tmp/racks -stats >/tmp/stats &
  for i in $(seq 1 50); do [ -S /tmp/ld.sock ] && break; sleep 0.1; done
  B=/tmp/vst3/PushHackExample.vst3
  # the example has the committed one built in, and this one can be new
  cp livedevice.so "$B/Contents/x86_64-linux/PushHackExample.so"
  .build/bin/Release/validator "$B" 2>&1 | grep -E "^Result|ERROR" | head -5
  .build/bin/Release/validator "$B" 2>&1 | grep -q ", 0 tests failed"
  for c in "Example Sine" "Example Gain" "Example Octave"; do
    .build/bin/Release/playtest "$B" "$c" 400
  done
  # a title with a character that JSON can escape reaches the host whole
  .build/bin/Release/playtest "$B" "Example Gain" 10 | grep -qx "param: In>Out" ||
    { echo "FAIL: the parameter title of Example Gain is not In>Out"; exit 1; }
  # all of them are gone with their host
  sleep 1.5
  [ "$(tail -n 1 /tmp/stats)" = "[]" ] || { echo "FAIL: devices stay:"; tail -n 1 /tmp/stats; exit 1; }
  [ "$MODE" != build ] || cat livedevice.so >&3
' >"$NEW"
if [ "$MODE" = build ]; then
  chmod 755 "$NEW"
  mv "$NEW" livedevice.so
fi
