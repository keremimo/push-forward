#!/bin/bash
# Which keys and address does the Makefile put into push-manager? With a stand-in for the build. That a
# normal program refuses the test keys: daemon/src/update/sign.rs has the test. Needs make.
# Run: make test-scripts
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
R=$(mktemp -d)
trap 'rm -rf "$R"' EXIT
unset PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL
fail() { echo "FAIL: $CASE: $*"; cat "$R/out" 2>/dev/null; exit 1; }

mkdir -p "$R/hacks/push-manager" "$R/keys" "$R/scripts"
cp "$REPO/VERSION" "$REPO/brand.env" "$REPO/.go-version" "$R/"
sed -i.bak 's|^UPDATE_URL=.*|UPDATE_URL="https://normal.invalid/list"|' "$R/brand.env"
cp "$REPO/hacks/push-manager/Makefile" "$R/hacks/push-manager/"
cp "$REPO/scripts/test/rust_standin.sh" "$R/scripts/rust-program.sh"
printf '#!/bin/sh\n' >"$R/scripts/program-sources.sh"
chmod +x "$R/scripts/"*.sh
S=$REPO/hacks/push-manager/daemon/src
# build VAR=value...: make, then what the program has
build() {
    env "$@" make -C "$R/hacks/push-manager" >"$R/out" 2>&1 || return 1
    HAS=$(sed -n 2p "$R/hacks/push-manager/push-manager")
}
eq() { [ "$HAS" = "$1" ] || fail "has '$HAS', want '$1'"; }
T=$S/update/tests/sign
TEST=$(sed -n 2p "$T/test-only-release.pub")
SPARE=$(sed -n 2p "$T/test-only-spare.pub")
OWN=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3 # minisign's own: not a test key
HERE=http://127.0.0.1:8099/list

CASE="no keys"
build A= || fail "make"
eq "https://normal.invalid/list "

CASE="keys folder"
printf 'untrusted comment: x\n%s\n' "$OWN" >"$R/keys/release.pub"
build A= || fail "make"
eq "https://normal.invalid/list $OWN"

CASE="bench build: only what the environment says"
build PUSH_HACK_VERSION=0.2.1-bench "PUSH_HACK_RELEASE_KEYS=$TEST $SPARE" PUSH_HACK_UPDATE_URL=$HERE || fail "make"
eq "$HERE $TEST $SPARE"
build PUSH_HACK_VERSION=0.2.1-bench || fail "make"
eq " "

CASE="bench variables without a bench version"
build "PUSH_HACK_RELEASE_KEYS=$TEST" && fail "key accepted"
build PUSH_HACK_UPDATE_URL=$HERE && fail "address accepted"
build PUSH_HACK_VERSION=0.2.1-bench.1 "PUSH_HACK_RELEASE_KEYS=$TEST" && fail "key accepted for -bench.1"
grep -q 'ends in -bench' "$R/out" || fail "text"

CASE="bad files in the keys folder"
cp "$T/test-only-slhdsa.pub" "$R/keys/"
build A= && fail "SLH-DSA key accepted"
echo "$OWN" >"$R/keys/test-only-slhdsa.pub"
build A= && fail "file with one line accepted"

echo "release_keys_test: ok"
