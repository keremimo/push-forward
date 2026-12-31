#!/bin/sh
# Hook file from outside: right names out, nothing needed that the C hook of 2026-12 did not need.
# exports_test.sh [file, relative to push-display]. Look inside a container: Mac has no readelf.
IMAGE=gcc:12-bullseye@sha256:5e1768ffd3230192358cfbde63443750f8f78f160a449d25007de9828c41976d
SO=${1:-push_hook.so}
ALLOWED="libc.so.6 libdl.so.2 libpthread.so.0"

if [ "${INSIDE:-}" != 1 ]; then
    cd "$(dirname "$0")/.." || exit 1
    [ -f "$SO" ] || { echo "FAIL: no file $SO"; exit 1; }
    # copies: a shared folder can show an old state for a moment
    TMP=$(mktemp -d) || exit 1
    trap 'rm -rf "$TMP"' EXIT
    cp "$SO" "$TMP/hook.so" && cp test/exports_test.sh "$TMP/test.sh" || exit 1
    docker run --rm --network none --platform linux/amd64 -e INSIDE=1 -v "$TMP":/t:ro -w /t "$IMAGE" sh test.sh "$SO"
    exit
fi

NAME=$SO SO=hook.so
bad=0
fail() { echo "FAIL: $*"; bad=1; }
needed() { readelf -dW "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | LC_ALL=C sort; }

readelf -hW "$SO" | grep -q 'Advanced Micro Devices X86-64' || fail "not an x86-64 file"

want="libusb_bulk_transfer libusb_submit_transfer open open64 snd_seq_event_input write"
got=$(nm -D --defined-only "$SO" | awk '{ print $NF }' | LC_ALL=C sort | xargs)
[ "$got" = "$want" ] || fail "exports: $got"

libs=$(needed "$SO")
[ -n "$libs" ] || fail "no needed library read"
for l in $libs; do
    case " $ALLOWED " in *" $l "*) ;; *) fail "needs $l" ;; esac
done

newest=$(readelf -VW "$SO" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -1)
[ -n "$newest" ] || fail "no GLIBC version read"
[ "$(printf '%s\n2.31\n' "$newest" | sort -V | tail -1)" = 2.31 ] || fail "needs GLIBC_$newest"

# A name nobody has = every program with LD_PRELOAD dies at start. A version names the library that has it.
# __tls_get_addr: from the loader itself, always there.
lost=$(nm -D --undefined-only "$SO" | awk '$1 == "U" && $2 !~ /@/ && $2 != "__tls_get_addr" { print $2 }' | xargs)
[ -z "$lost" ] || fail "nobody has: $lost"

grep -q panic-test "$SO" && fail "test build: panics in every function"

# push-manager reads this text in the file that the running Push3 has loaded, see push_shm::CAN_REGION
grep -q 'push_hook can: pad region' "$SO" || fail "no mark that this hook knows a region of pads"

[ $bad = 0 ] && echo "ok: $NAME: 6 exports, needs $(echo $libs), newest GLIBC_$newest"
exit $bad
