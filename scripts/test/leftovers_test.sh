#!/bin/bash
# restart-live.sh --leftovers against a made-up /proc and /dev/shm: only files of a Live that ended go.
# Needs python3. Run: bash scripts/test/leftovers_test.sh
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
C=$(mktemp -d)
trap 'chmod -R u+rwx "$C"; rm -rf "$C"' EXIT
BAD=0
bad() { echo "FAIL: $*"; BAD=1; }

ID=0000-0000-0000-00000000000
inode() { python3 -c 'import os,sys; print(os.stat(sys.argv[1]).st_ino)' "$1"; }
run() { PROC="$C/proc" SHM="$C/shm" sh "$ROOT/scripts/restart-live.sh" --leftovers; }
has() { for f in "$@"; do [ -e "$C/shm/$f" ] || bad "$f is gone"; done; }
no() { for f in "$@"; do [ ! -e "$C/shm/$f" ] || bad "$f is there still"; done; }

fresh() {
    chmod -R u+rwx "$C"; rm -rf "$C/proc" "$C/shm"
    mkdir -p "$C/shm" "$C/proc/10/fd" "$C/proc/11/fd" "$C/proc/self"
    for f in "RT_Client_0000000a-${ID}1" "RT_Client_0000000b-${ID}2" "RT_Client_0000000c-${ID}3" "RT_Client_0000000d-${ID}4" \
        RT_Client_mine yabridge-Synth-1-0 sem.ableton.live; do
        echo x >"$C/shm/$f"
        touch -t 202001010000 "$C/shm/$f"
    done
    MAPPED="RT_Client_0000000a-${ID}1" OPEN="RT_Client_0000000b-${ID}2" DEAD="RT_Client_0000000c-${ID}3" NEW="RT_Client_0000000d-${ID}4"
    echo "7f00-7f01 rw-s 00000000 00:06 $(inode "$C/shm/$MAPPED")    /dev/shm/$MAPPED" >"$C/proc/10/maps"
    : >"$C/proc/11/maps"
    ln -s "$C/shm/$OPEN" "$C/proc/11/fd/5"
    ln -s "$C/none" "$C/proc/11/fd/6" # closed meanwhile
    touch "$C/shm/$NEW"               # a Live that starts right now
}

fresh
OUT=$(run) || bad "exit $?"
has "$MAPPED" "$OPEN" "$NEW" RT_Client_mine yabridge-Synth-1-0 sem.ableton.live
no "$DEAD"
case $OUT in *"removed 1 file"*) ;; *) bad "it said: $OUT" ;; esac

# a program that cannot be looked at can have any of them
if [ "$(id -u)" != 0 ]; then
    fresh
    chmod 000 "$C/proc/10/maps"
    run >/dev/null
    has "$MAPPED" "$OPEN" "$DEAD"
fi

# a program that ended meanwhile has none
fresh
rm "$C/proc/11/maps"; rm -r "$C/proc/11/fd"
run >/dev/null
has "$MAPPED"
no "$OPEN" "$DEAD"

# nothing there
rm -rf "$C/shm"; mkdir "$C/shm"
[ -z "$(run)" ] || bad "it says something about nothing"

[ $BAD = 0 ] && echo "leftovers_test: ok"
exit $BAD
