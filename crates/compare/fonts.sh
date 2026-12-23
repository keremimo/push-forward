#!/bin/sh
# Writes the letters of the two screen fonts, as Go draws them, to crates/push-draw/src/fonts.bin.
#   fonts.sh           write new
#   fonts.sh --check   is the file still the same?
# Stops if a pixel is neither on nor off. Needs Go and Docker: only Go's amd64 build counts.
# Exit 0: same, or written. 1: differs. 2: could not run.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=$ROOT/crates/push-draw/src/fonts.bin
case "${1:-} $#" in
" 0" | "--check 1") ;;
*) sed -n '3,4s/^# *//p' "$0" >&2; exit 2 ;;
esac
TMP=$(mktemp -d)
trap 'rm -rf "$TMP" "$OUT.new"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# A copy, so that the program is inside the module. The repo does not change
cp -R "$ROOT/core" "$TMP/core" || exit 2
mkdir "$TMP/core/fonts"
cp "$HERE/go/fonts/main.go" "$TMP/core/fonts/"
cp "$ROOT/core/gfx/text/assets/Tamzen7x13r.ttf" "$TMP/tamzen.ttf"
(cd "$TMP/core" && GOTOOLCHAIN=go$(cat "$ROOT/.go-version") GOOS=linux GOARCH=amd64 GOAMD64=v1 CGO_ENABLED=0 \
    go build -o "$TMP/fonts" ./fonts) >&2 || exit 2
sh "$ROOT/scripts/box.sh" debian:bookworm-slim /work "$TMP" "fonts tamzen.ttf" \
    "--platform linux/amd64 --network none --name push-compare-fonts-$$" ./fonts tamzen.ttf >"$TMP/fonts.bin" || exit 2
if [ $# = 1 ]; then
    cmp "$OUT" "$TMP/fonts.bin" || exit 1
    echo "fonts.bin: same"
else
    cp "$TMP/fonts.bin" "$OUT.new"
    mv "$OUT.new" "$OUT"
    echo "written: $OUT"
fi
