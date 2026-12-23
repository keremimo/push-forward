#!/bin/sh
# Writes down what today's Go code draws, sends over MIDI and stores in the shared files, to rec/.
# The Rust version must do the same. README.md says what is in there and how to read it.
#   record.sh                 record new
#   record.sh --check         record to a temporary folder, name each case that differs from rec/
#   record.sh --show CASE     the lines of the case, and its pictures in target/compare: the one from Go, and
#                             next to it the one the Rust test left there (CASE.rgba). Names the first pixel
#   --from FOLDER, before the others: Go code from there. --show then compares it with the repo's
# Needs Go and Docker. No Push, no internet, no real MIDI device: the kernel is a stand-in (go/seq).
# Exit 0: same, or recorded. 1: something differs, or a line of Go that no case reaches. 2: could not run.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
FROM=$ROOT DO=record CASE=
usage() { sed -n '4,8s/^# *//p' "$0" >&2; exit 2; }
if [ "${1:-}" = --from ]; then
    [ $# -ge 2 ] || usage
    FROM=$(cd "$2" && pwd)
    shift 2
fi
case "${1:-} $#" in
" 0") [ "$FROM" = "$ROOT" ] || usage ;; # rec/ is only for the code of the repo
"--check 1") DO=check ;;
"--show 2") DO=show CASE=$2 ;;
*) usage ;;
esac

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export GOOS=linux GOARCH=amd64 GOAMD64=v1 CGO_ENABLED=0
GOTOOLCHAIN=go$(cat "$ROOT/.go-version")
export GOTOOLCHAIN
CORE=github.com/federico-pepe/ableton-push-hack/core

# run SOURCES OUT: OUT gets the recordings
run() {
    W=$2.work
    mkdir -p "$W" "$2"
    python3 -B "$HERE/overlay.py" "$1" "$W/src" || exit 2
    (cd "$W/src/core" && go test -c -covermode=set -coverpkg=./gfx/...,./display,./alsaseq,./push3 -o "$W/core.test" ./rec/cases) >&2 || exit 2
    (cd "$W/src/hacks/push-manager/src" && go test -c -covermode=set -coverpkg=".,$CORE/gfx/...,$CORE/display,$CORE/alsaseq" -o "$W/manager.test" .) >&2 || exit 2
    # As root: Push Manager is root, and the made-up icons go to /opt/push3. /small: the full disk
    # shellcheck disable=SC2016
    BOX_USER=root sh "$ROOT/scripts/box.sh" debian:bookworm-slim /work "$W" "core.test manager.test src/core/alsaseq/testdata" \
        "--platform linux/amd64 --network none --name push-compare-$$ --tmpfs /small:size=64k --env REC_SHOW" sh -euc '
        mkdir out
        export REC_OUT=/work/out REC_DATA=/work/src/core/alsaseq/testdata REC_SMALL=/small
        timeout 120 ./core.test -test.coverprofile=out/core.cover >&2
        timeout 240 ./manager.test -test.run "^(TestScreens|TestMonitor|TestSends|TestManagerFiles|TestSurface)$" -test.coverprofile=out/manager.cover >&2
        tar -cf - out' >"$W/out.tar" 2>"$W/log" || { tail -40 "$W/log" >&2; exit 2; }
    tar -C "$W" -xf "$W/out.tar"
    mv "$W/out/"* "$2/"
}

REC_SHOW=$CASE
export REC_SHOW
run "$FROM" "$TMP/new"
if [ $DO = show ]; then
    python3 -B "$HERE/compare.py" case "$TMP/new" "$CASE" || exit 2
    [ -f "$TMP/new/show.rgba" ] || { echo "This case has no picture"; exit 0; }
    PICTURES=$ROOT/target/compare
    FILE=$PICTURES/$(printf %s "$CASE" | tr '/ ' '__')
    mkdir -p "$PICTURES"
    if [ "$FROM" = "$ROOT" ]; then
        OTHER=$FILE.rgba
    else
        run "$ROOT" "$TMP/repo"
        mv "$TMP/new/show.rgba" "$TMP/other.rgba"
        mv "$TMP/repo/show.rgba" "$TMP/new/show.rgba"
        OTHER=$TMP/other.rgba
    fi
    python3 -B "$HERE/compare.py" png "$TMP/new/show.rgba" "$FILE.go.png"
    echo "$FILE.go.png"
    [ -f "$OTHER" ] || { echo "No other picture: the Rust test leaves $OTHER when this case differs"; exit 0; }
    python3 -B "$HERE/compare.py" png "$OTHER" "$FILE.other.png"
    echo "$FILE.other.png"
    python3 -B "$HERE/compare.py" pixel "$TMP/new/show.rgba" "$OTHER"
    exit
fi

BAD=0
python3 -B "$HERE/compare.py" coverage "$TMP/new.work/src" "$TMP/new" || BAD=1
rm -f "$TMP/new/"*.cover
SIZE=$(cat "$TMP/new/"*.txt | wc -c | tr -d ' ')
[ "$SIZE" -lt 7000000 ] || { echo "$SIZE bytes: more than 7 MB"; BAD=1; }
# The letters, for crates/push-draw. Not for other Go code: the file is only for the repo's
# shellcheck disable=SC2046
[ "$FROM" != "$ROOT" ] || sh "$HERE/fonts.sh" $([ $DO = record ] || echo --check) || BAD=1
if [ $DO = check ]; then
    python3 -B "$HERE/compare.py" diff "$HERE/rec" "$TMP/new" || BAD=1
    [ $BAD = 1 ] || cmp "$HERE/rec/coverage.txt" "$TMP/new/coverage.txt" || BAD=1
    [ $BAD = 1 ] || echo "same as rec/: $(cat "$TMP/new/"*.txt | grep -c '^\["case"') cases, $SIZE bytes"
elif [ $BAD = 0 ]; then
    mkdir -p "$HERE/rec"
    rm -f "$HERE/rec/"*.txt
    mv "$TMP/new/"*.txt "$HERE/rec/"
    echo "recorded: $(cat "$HERE/rec/"*.txt | grep -c '^\["case"') cases, $SIZE bytes"
fi
exit $BAD
