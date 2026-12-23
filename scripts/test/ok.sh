#!/bin/sh
# ok.sh NAME COMMAND...: run a test script, and want exit 0 and its last line "NAME: ok".
# Exit 0 alone is not enough: with a mounted folder, sh can see an empty file and do nothing.
NAME=$1
shift
OUT=$("$@" 2>&1)
CODE=$?
printf '%s\n' "$OUT"
[ $CODE = 0 ] || { echo "FAIL: $NAME: exit $CODE"; exit 1; }
[ "$(printf '%s\n' "$OUT" | tail -n 1)" = "$NAME: ok" ] || { echo "FAIL: $NAME: no line '$NAME: ok' at the end"; exit 1; }
