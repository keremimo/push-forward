#!/bin/bash
# Tests of the Rust hook that test/compare cannot do. All in containers, no network.
#   run.sh panic FILE   FILE = build with feature panic-test: Push3 sees what it sees without a hook
#   run.sh extra FILE   errno, cancelled threads, Plugins category, full disk, 3 GiB without a header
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
        D=/data/push-hack/hacks/push-display L=/data/push-hack/logs/push-hook.log
        t() { rm -f $L; LD_PRELOAD=/a.so timeout -k 1 30 /p/Push3 $1 ${3:-} || { echo "FAIL: $1 ${2:-}: exit $?"; bad=1; }; }
        t errno; t cancel; t long; t pending "log line" log
        rm -rf $D/*; mkdir -p $D/midiflt /tmp/products/push3/python/Push2 /tmp/cpython/Lib/logging /dev/snd
        mknod /dev/snd/seq c 116 1
        # From here as user nobody, like Push3 not root: for root every folder is writable.
        chown -R 65534:65534 /data /tmp/products /tmp/cpython
        nobody() { setpriv --reuid 65534 --regid 65534 --clear-groups env LD_PRELOAD=/a.so "$@"; }
        tn() { rm -f $L; nobody timeout -k 1 30 /p/Push3 $1 || { echo "FAIL: $1: exit $?"; bad=1; }; }
        tn pending; tn plugins; tn unseen
        # A real Python in the place of Push3, all the way: hook, logging, script, value.
        # 3.9 is what this image has. 3.11: test/plugins_test.py.
        rm -rf /tmp/cpython; mkdir -p /tmp/cpython /p/py; rm -f $L
        cp -R /usr/lib/python3.9 /tmp/cpython/Lib; cp /usr/bin/python3.9 /p/py/Push3
        python() {
            rm -f $L; find /tmp/cpython -name __pycache__ -prune -exec rm -r {} +
            nobody env PYTHONPATH=/tmp/cpython/Lib timeout -k 1 30 /p/py/Push3 -S /src/through_python.py "$1" \
                || { echo "FAIL: Python, $1: exit $?"; bad=1; }
            ! grep -rl push_hack /tmp/cpython || { echo "FAIL: Python, $1: our text is on the disk"; bad=1; }
        }
        touch $D/show-plugins; python flag
        chown -R 65534 /tmp/cpython; python writable
        rm $D/show-plugins; python none
        chown -R 0 /data
        # Existing files of full size: no byte changes. Then a small disk: new files, and files with holes.
        rm -rf $D/*
        { printf 'RRIM\1\0\0\0\2\0\0\0\0\0\0\0'; head -c 327680 /dev/urandom; } >$D/mirror
        { printf 'TLFM\1'; head -c 11 /dev/urandom; } >$D/midiflt
        cp $D/mirror $D/midiflt /p/
        t load
        for f in mirror midiflt; do cmp $D/$f /p/$f && echo "ok: old $f unchanged" || { echo "FAIL: $f changed"; bad=1; }; done
        for f in framebuf mirror; do
            [ $(($(stat -c %b $D/$f) * 512)) -ge "$(stat -c %s $D/$f)" ] || { echo "FAIL: $f has holes"; bad=1; }
        done
        rm -rf ${D:?}; ln -s /small $D
        # Every file full size, also without room: push-manager maps it, a short one kills it.
        sizes() {
            for f in framebuf:655376 mirror:327696 midiflt:16; do
                n=$(stat -c %s /small/${f%:*} 2>/dev/null || echo none)
                [ "$n" = ${f#*:} ] || { echo "FAIL: $1: ${f%:*} has size $n"; bad=1; }
            done
        }
        fill() { head -c 4M /dev/zero >/small/fill 2>/dev/null || true; truncate -s "-$1" /small/fill; }
        fill 64K; t full "64 KiB free"; sizes "64 KiB free"
        t full "64 KiB free, second start"; sizes "second start"
        rm -f /small/*; fill 0; t full "nothing free"; sizes "nothing free"
        rm /small/fill; t load "room again"; sizes "room again"
        rm -f /small/*; export EINTR=3; t load "EINTR 3 times"; sizes "EINTR 3 times"
        rm -f /small/*; export EINTR=100000; t full "EINTR for ever"; sizes "EINTR for ever"
        unset EINTR
        exit $bad ;;
    panic)
        L=/data/push-hack/logs/push-hook.log
        LD_PRELOAD=/a.so /p/Push3 submit
        grep -q '^panic in libusb_submit_transfer: caught' $L || { echo "FAIL: no panic seen in libusb_submit_transfer"; exit 1; }
        LD_PRELOAD=/a.so timeout -k 1 30 /p/Push3 cancel || { echo "FAIL: cancel: exit $?"; exit 1; } ;;
    esac
    exit
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
cp "$HERE"/*.c "$HERE"/*.py "$HERE/run.sh" "$HERE/../src/plugins.py" "$TMP"
what=$1; shift
box() { docker run --rm --init --network none --platform linux/amd64 -v "$TMP":/src:ro "$@"; }

case $what in
bench | extra)
    cp "$1" "$TMP/a.so"; cp "${2:-$1}" "$TMP/b.so"
    box --tmpfs /small:size=2m -v "$TMP/a.so":/a.so:ro -v "$TMP/b.so":/b.so:ro $IMAGE bash /src/run.sh --inside "$what"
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
    cp "$1" "$TMP/a.so"
    box -v "$TMP/a.so":/a.so:ro $IMAGE bash /src/run.sh --inside panic || bad=1
    [ $bad = 0 ] || exit 1
    echo "PASS: $n scenes, a hook that panics everywhere is like no hook"
    ;;
esac
