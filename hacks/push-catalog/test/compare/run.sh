#!/bin/bash
# Compare two builds of Push Catalog. Run: run.sh [--only GROUP] OLD NEW [WANTED]
# Same cases for both, in containers, at most JOBS at the same time (default 8).
# Exit 0: differences are exactly those in WANTED (default: none). 1: they are not.
# 2: test could not run.
# Mac's own /data and /etc never used. KEEP=folder: keep what was recorded.
set -u
# Same image as hacks/push-display/Makefile
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
HERE=$(cd "$(dirname "$0")" && pwd)

usage() { echo "Usage: run.sh [--only GROUP] OLD NEW [WANTED]   (groups: web flags store hack install remove)"; exit 2; }
ASKED="web flags store hack install remove"
if [ "${1:-}" = --only ]; then
    case "${2:-}" in web|flags|store|hack|install|remove) ASKED=$2; shift 2 ;; *) usage ;; esac
fi
[ $# -eq 2 ] || [ $# -eq 3 ] || usage
for f in "$@"; do [ -f "$f" ] || { echo "no such file: $f"; exit 2; }; done

TMP=$(mktemp -d) || exit 2
NAME=catalog-compare-$$
PARTS=
for g in $ASKED; do   # group.part.parts: the long groups get more containers
    case $g in
        hack) PARTS="$PARTS $g.1.2 $g.2.2" ;;
        install) PARTS="$PARTS $g.1.4 $g.2.4 $g.3.4 $g.4.4" ;;
        *) PARTS="$PARTS $g.1.1" ;;
    esac
done
BOXES=$NAME-diff
for p in $PARTS; do BOXES="$BOXES $NAME-old-$p $NAME-new-$p"; done
trap 'docker rm -f $BOXES >/dev/null 2>&1; rm -rf "$TMP"' EXIT
trap 'exit 2' INT TERM
# Containers see copies only: file can change during the run
mkdir "$TMP/test" "$TMP/out"
cp "$HERE"/*.py "$TMP/test" && cp "$1" "$TMP/old" && cp "$2" "$TMP/new" && chmod 755 "$TMP/old" "$TMP/new" || exit 2
if [ $# -eq 3 ]; then cp "$3" "$TMP/out/wanted" || exit 2; else : >"$TMP/out/wanted"; fi
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
echo "OLD: $1  sha256 $(sum "$TMP/old")"
echo "NEW: $2  sha256 $(sum "$TMP/new")"
cmp -s "$TMP/old" "$TMP/new" && echo "SAME FILE: this only checks the test itself"
# Cases say what the reference does. Another OLD may do else.
CHECK=no
cmp -s "$TMP/old" "$HERE/reference/push-catalog" && CHECK=check

# Create first, start later: before anything runs, every container has a name to remove
box() { local n=$1; shift; docker create --name "$NAME-$n" --rm --init --network none --platform linux/amd64 -v "$TMP/test":/test:ro "$@"; }
make() {
    for p in $PARTS; do
        for n in old new; do
            box $n-$p --tmpfs /small:size=24m,exec -v "$TMP/$n":/program:ro $IMAGE timeout 900 python3 -B /test/drive.py run $p || return 1
        done
    done
    box diff -v "$TMP/out":/out:ro $IMAGE python3 -B /test/drive.py compare $CHECK $PARTS
}
make >/dev/null || { echo "no container"; exit 2; }

BAD=0
FIRST=   # long ones first: nothing long is left alone at the end
REST=
for p in $PARTS; do case $p in install*|hack*) FIRST="$FIRST $p" ;; *) REST="$REST $p" ;; esac; done
for p in $FIRST $REST; do echo old-$p; echo new-$p; done |
    xargs -P "${JOBS:-8}" -I{} sh -c 'docker start -a "$1-$2" >"$3/$2.json"' - $NAME {} "$TMP/out" &
wait $! || BAD=1
[ -z "${KEEP:-}" ] || { mkdir -p "$KEEP" && cp "$TMP/out/"*.json "$KEEP"; }
[ $BAD = 0 ] || { echo "test could not run"; exit 2; }
docker start -a $NAME-diff >"$TMP/result"
CODE=$?
cat "$TMP/result"
# Only an answer that is complete counts
case "$CODE $(tail -n 1 "$TMP/result")" in
    "0 PASS: "*|"1 FAIL: "*) exit $CODE ;;
    *) echo "comparison did not end"; exit 2 ;;
esac
