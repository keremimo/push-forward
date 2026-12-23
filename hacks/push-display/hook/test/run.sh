#!/bin/bash
# Tests of the Rust hook that test/compare cannot do. All in containers, no network.
#   run.sh panic FILE   FILE = build with feature panic-test: Push3 sees what it sees without a hook
#   run.sh extra FILE   errno, cancelled threads, 3 GiB without a header
#   run.sh bench A B    speed of two hooks, one after the other in the same container
set -eu
IMAGE=gcc:12-bullseye@sha256:5e1768ffd3230192358cfbde63443750f8f78f160a449d25007de9828c41976d
HERE=$(cd "$(dirname "$0")" && pwd)
DISPLAY_DIR=$(cd "$HERE/../.." && pwd)

if [ "${1:-}" = --inside ]; then
    mkdir -p /data/push-hack/hacks/push-display /data/push-hack/logs /p
    gcc -O1 -Wall -Wextra -DLIB -shared -fPIC -o /p/libfake.so /src/extra.c
    gcc -O1 -Wall -Wextra -o /p/Push3 /src/extra.c -Wl,--no-as-needed -L/p -lfake -Wl,-rpath,/p -lpthread
    what=$2
    case $what in
    bench) for _ in 1 2; do for h in a b; do echo "-- $h"; LD_PRELOAD=/$h.so /p/Push3 bench; done; done ;;
    extra)
        bad=0
        for t in errno cancel long; do
            LD_PRELOAD=/a.so /p/Push3 $t || { echo "FAIL: $t: exit $?"; bad=1; }
        done
        exit $bad ;;
    esac
    exit
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
cp "$HERE"/*.c "$HERE/run.sh" "$TMP"
what=$1; shift
box() { docker run --rm --init --network none --platform linux/amd64 -v "$TMP":/src:ro "$@"; }

case $what in
bench | extra)
    cp "$1" "$TMP/a.so"; cp "${2:-$1}" "$TMP/b.so"
    box -v "$TMP/a.so":/a.so:ro -v "$TMP/b.so":/b.so:ro $IMAGE bash /src/run.sh --inside "$what"
    ;;
panic)
    cp "$DISPLAY_DIR/src/push_hook.c" "$DISPLAY_DIR/src/splash_data.h" "$TMP"
    box $IMAGE sh -c 'gcc -D_GNU_SOURCE -O1 -shared -fPIC -o /tmp/t.so /src/through.c -ldl -lpthread && cat /tmp/t.so' >"$TMP/through.so"
    mkdir "$TMP/keep"
    # Its own verdict does not count: logs differ, they must.
    rc=0
    KEEP="$TMP/keep" "$DISPLAY_DIR/test/compare/run.sh" "$TMP/through.so" "$1" >"$TMP/verdict" || rc=$?
    [ $rc -le 1 ] && [ -s "$TMP/keep/a/scenes" ] || { cat "$TMP/verdict"; echo "FAIL: compare did not run"; exit 1; }
    bad=0 n=0
    while read -r s; do
        [ "$s" != exports ] || continue
        n=$((n + 1))
        for f in rec status; do cmp "$TMP/keep/a/$s/$f" "$TMP/keep/b/$s/$f" || { echo "FAIL: $s: $f differs"; bad=1; }; done
        grep -qx 'exit 0' "$TMP/keep/b/$s/status" || { echo "FAIL: $s: $(cat "$TMP/keep/b/$s/status")"; bad=1; }
    done <"$TMP/keep/a/scenes"
    # Did it panic at all?
    for p in usb:libusb_bulk_transfer midi-in:snd_seq_event_input write:write open:open; do
        grep -q "^panic in ${p#*:}: caught" "$TMP/keep/b/${p%%:*}/data/push-hack/logs/push-hook.log" || { echo "FAIL: no panic seen in ${p#*:}"; bad=1; }
    done
    [ $bad = 0 ] || exit 1
    echo "PASS: $n scenes, a hook that panics everywhere is like no hook"
    ;;
esac
