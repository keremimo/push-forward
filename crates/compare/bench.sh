#!/bin/sh
# Time and memory of one list screen: draw, make a frame, write it to the framebuf. 10,000 times.
#   bench.sh [RUST_PROGRAM]
# RUST_PROGRAM (linux/amd64, static) runs after Go in the same container. Arguments: number of frames, a
# framebuf file that is ready. It must print the same lines: "N frames, X ms each", then VmRSS from
# /proc/self/status. FRAMES=n: another number. On a Mac with an M chip the container is emulated:
# compare the two with each other, not with the Push.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
[ $# -le 1 ] && [ -f "${1:-$0}" ] || { sed -n '2,8s/^# *//p' "$0" >&2; exit 2; }
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
python3 -B "$HERE/overlay.py" "$ROOT" "$TMP/src" bench
(cd "$TMP/src/hacks/push-manager/src" &&
    GOTOOLCHAIN=go$(cat "$ROOT/.go-version") GOOS=linux GOARCH=amd64 GOAMD64=v1 CGO_ENABLED=0 go test -c -o "$TMP/bench.test" .)
PROGRAMS=bench.test
if [ $# = 1 ]; then
    cp "$1" "$TMP/rust"
    PROGRAMS="bench.test rust"
fi
# shellcheck disable=SC2016
sh "$ROOT/scripts/box.sh" debian:bookworm-slim /work "$TMP" "$PROGRAMS" \
    "--platform linux/amd64 --network none --name push-compare-bench-$$" sh -euc '
    export HOME=/tmp TMPDIR=/tmp BENCH_FRAMES=$1
    echo "Go"
    timeout 500 ./bench.test -test.run "^TestBenchFrames$" | grep -v PASS
    [ -f rust ] || exit 0
    echo "Rust"
    { printf "HSUP\001\000\000\000\000\000\000\000\000\000\000\000"; head -c 655360 /dev/zero; } >/tmp/framebuf
    timeout 500 ./rust "$1" /tmp/framebuf' bench "${FRAMES:-10000}"
