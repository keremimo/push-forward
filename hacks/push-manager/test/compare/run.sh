#!/bin/bash
# Compare two builds of Push Manager. Run: run.sh [--only GROUP] [--rust SLICES] OLD NEW [WANTED]
# OLD, NEW: PROGRAM or PROGRAM:go (with a file go-parts that says "all": Go answers).
# NEW without :go must be answered by Rust: SLICES says which slices are ready, default
# files,picture,plugins. "-ROUTE" more (files,-roots): this route stays in Go. drive.py proves it with the
# Rust part stopped, so a Go answer cannot pass for a Rust one.
# Same cases for both, in containers, at most JOBS at the same time (default 4).
# Exit 0: differences are exactly those in WANTED (default: none). 1: they are not.
# 2: test could not run.
# CASES=text: only cases with this text in their name, to try one.
# Deletes, mounts and fills disks, so only in containers. KEEP=folder: keep what was recorded.
set -u
# Same image as hacks/push-display/Makefile
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../../.." && pwd)

GROUPS_ALL="web read write links full system picture plugins racks restart folders turns"
usage() { echo "Usage: run.sh [--only GROUP] [--rust SLICES] OLD[:go] NEW[:go] [WANTED]   (groups: $GROUPS_ALL)"; exit 2; }
ASKED=$GROUPS_ALL RUST=files,picture,plugins
while :; do
    case "${1:-} ${2:-}" in
        "--only "web|"--only "read|"--only "write|"--only "links|"--only "full|"--only "system|"--only "picture|"--only "plugins|"--only "racks|"--only "restart|"--only "folders|"--only "turns) ASKED=$2; shift 2 ;;
        "--rust files"|"--rust picture"|"--rust plugins"|"--rust files,"*|"--rust picture,"*|"--rust plugins,"*) RUST=$2; shift 2 ;;
        --*) usage ;;
        *) break ;;
    esac
done
[ $# -eq 2 ] || [ $# -eq 3 ] || usage
for f in "${1%:go}" "${2%:go}" ${3+"$3"}; do [ -f "$f" ] || { echo "no such file: $f"; exit 2; }; done
go() { case $1 in *:go) echo go ;; *) echo no ;; esac; }
OLD_GO=$(go "$1") NEW_GO=$(go "$2")

TMP=$(mktemp -d) || exit 2
NAME=manager-compare-$$
PARTS=
for g in $ASKED; do   # group.part.parts: the long groups get more containers
    case $g in
        plugins|restart|turns) PARTS="$PARTS $g.1.4 $g.2.4 $g.3.4 $g.4.4" ;;
        picture|write) PARTS="$PARTS $g.1.3 $g.2.3 $g.3.3" ;;
        web|links|system|racks) PARTS="$PARTS $g.1.2 $g.2.2" ;;
        *) PARTS="$PARTS $g.1.1" ;;
    esac
done
# All jobs end before the containers go: else one could start after its removal
end() {
    touch "$TMP/stop"
    for p in $PARTS; do docker rm -f "$NAME-old-$p" "$NAME-new-$p"; done >/dev/null 2>&1
    [ -z "${WORK:-}" ] || wait "$WORK" 2>/dev/null
    for p in $PARTS; do docker rm -f "$NAME-old-$p" "$NAME-new-$p"; done >/dev/null 2>&1
    docker rm -f "$NAME-diff" "$NAME-libc" >/dev/null 2>&1
    rm -rf "$TMP"
}
trap end EXIT
trap 'exit 2' INT TERM
# Containers see copies only: file can change during the run
mkdir "$TMP/test" "$TMP/out" "$TMP/old" "$TMP/new"
cp "$HERE"/*.py "$HERE/recipes.json" "$TMP/test" && cp "${1%:go}" "$TMP/old/push-manager" && cp "${2%:go}" "$TMP/new/push-manager" &&
    cp "$REPO/scripts/box.sh" "$TMP/box.sh" && chmod 755 "$TMP"/*/push-manager || exit 2
if [ $# -eq 3 ]; then cp "$3" "$TMP/out/wanted" || exit 2; else : >"$TMP/out/wanted"; fi
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
echo "OLD: $1  sha256 $(sum "$TMP/old/push-manager")"
echo "NEW: $2  sha256 $(sum "$TMP/new/push-manager")"
[ "$OLD_GO" = "$NEW_GO" ] && cmp -s "$TMP/old/push-manager" "$TMP/new/push-manager" && echo "SAME PROGRAM: this only checks the test itself"
[ -z "${CASES:-}" ] || echo "ONLY cases with: $CASES"
docker image inspect "$IMAGE" >/dev/null 2>&1 || docker pull -q --platform linux/amd64 "$IMAGE" >/dev/null || { echo "no image"; exit 2; }
. "$HERE/push.sh"
push_files "$REPO" "$TMP/push" "$NAME-libc" || { echo "no files for the made-up Push"; exit 2; }

cat >"$TMP/one" <<'EOF'
# one SIDE GO RUST PART long|short: all cases of a part, in a container that may mount
[ ! -e "$TMP/stop" ] || exit 1
BOX=$NAME-$1-$(echo "$4" | tr . -)
BOX_USER=root sh "$TMP/box.sh" "$IMAGE" /box "$TMP" "test $1 -C $TMP/push libc testdata livedevice.so recipes-real.json" \
    "--ulimit fsize=3489660928:-1 --name $NAME-$1-$4 --hostname $BOX -e MANAGER_COMPARE_BOX=$BOX -e CASES=$(printf %s "${CASES:-}" | tr ' ' '?') --memory 3g --network none --platform linux/amd64 --cap-add SYS_ADMIN --cap-add NET_ADMIN --security-opt apparmor=unconfined" \
    timeout 900 python3 -B /box/test/drive.py run "$1" "$2" "$3" "$4" "${5:-short}" >"$TMP/out/$1-$4.json"
EOF
export TMP NAME IMAGE
LONG=long   # one container waits longer than all limits of the frame: does Go answer late?
for p in $PARTS; do echo "old $OLD_GO $RUST $p"; echo "new $NEW_GO $RUST $p $LONG"; LONG=short; done |
    xargs -P "${JOBS:-4}" -L 1 sh "$TMP/one" &
WORK=$!
BAD=0
wait $WORK || BAD=1
WORK=
[ -z "${KEEP:-}" ] || { mkdir -p "$KEEP" && cp "$TMP/out/"*.json "$KEEP"; }
[ $BAD = 0 ] || { echo "test could not run"; exit 2; }
# shellcheck disable=SC2086
sh "$TMP/box.sh" "$IMAGE" /box "$TMP" "test out" "--name $NAME-diff --network none --platform linux/amd64" \
    python3 -B /box/test/drive.py compare $PARTS >"$TMP/result"
CODE=$?
cat "$TMP/result"
# Only an answer that is complete counts
case "$CODE $(tail -n 1 "$TMP/result")" in
    "0 PASS: "*|"1 FAIL: "*) exit $CODE ;;
    *) echo "comparison did not end"; exit 2 ;;
esac
