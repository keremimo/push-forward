#!/bin/bash
# Which keys does the Makefile put into push-manager? Builds a copy for this computer, only
# the part that is needed: a normal build never takes the test keys. Needs Go and make.
# Run: make test-scripts
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
R=$(mktemp -d)
trap 'rm -rf "$R"' EXIT
unset PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL
fail() { echo "FAIL: $CASE: $*"; cat "$R/out" 2>/dev/null; exit 1; }

mkdir -p "$R/hacks/push-manager" "$R/keys"
cp "$REPO/VERSION" "$REPO/brand.env" "$REPO/.go-version" "$R/"
sed -i.bak 's|^UPDATE_URL=.*|UPDATE_URL="https://normal.invalid/list"|' "$R/brand.env"
cp "$REPO/hacks/push-manager/Makefile" "$R/hacks/push-manager/"
S=$REPO/hacks/push-manager/src
mkdir "$R/hacks/push-manager/src"
cp -R "$S/update" "$S/brand" "$S/semver" "$S/go.mod" "$S/go.sum" "$R/hacks/push-manager/src/"
cat >"$R/hacks/push-manager/src/main.go" <<'END'
package main

import (
	"fmt"

	"push-manager/brand"
	"push-manager/update"
)

var buildVersion string

func main() {
	keys, err := update.BuiltInKeys(buildVersion)
	fmt.Print(brand.UpdateURL)
	for _, k := range keys {
		fmt.Print(" ", update.KeyNumber(k))
	}
	if err != nil {
		fmt.Print(" ", err)
	}
	fmt.Println()
}
END
# build VAR=value...: make, then what the program has
build() {
    env "$@" make -C "$R/hacks/push-manager" build-local >"$R/out" 2>&1 || return 1
    HAS=$("$R/hacks/push-manager/build/push-manager-local")
}
eq() { [ "$HAS" = "$1" ] || fail "has '$HAS', want '$1'"; }
T=$S/update/testdata/sign
TEST=$(sed -n 2p "$T/test-only-release.pub")
SPARE=$(sed -n 2p "$T/test-only-spare.pub")
OWN=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3 # minisign's own: not a test key
HERE=http://127.0.0.1:8099/list

CASE="no keys"
build A= || fail "make"
eq "https://normal.invalid/list"

CASE="keys folder"
printf 'untrusted comment: x\n%s\n' "$OWN" >"$R/keys/release.pub"
build A= || fail "make"
eq "https://normal.invalid/list E7620F1842B4E81F"

CASE="bench build: only what the environment says"
build PUSH_HACK_VERSION=0.2.1-bench "PUSH_HACK_RELEASE_KEYS=$TEST $SPARE" PUSH_HACK_UPDATE_URL=$HERE || fail "make"
eq "$HERE B633F52318D5418D 9FAF775677B140F5"
build PUSH_HACK_VERSION=0.2.1-bench || fail "make"
eq ""

CASE="bench variables without a bench version"
build "PUSH_HACK_RELEASE_KEYS=$TEST" && fail "key accepted"
build PUSH_HACK_UPDATE_URL=$HERE && fail "address accepted"
build PUSH_HACK_VERSION=0.2.1-bench.1 "PUSH_HACK_RELEASE_KEYS=$TEST" && fail "key accepted for -bench.1"
grep -q 'ends in -bench' "$R/out" || fail "text"

CASE="test key in the keys folder"
cp "$T/test-only-spare.pub" "$R/keys/"
build A= || fail "make"
eq "https://normal.invalid/list key 9FAF775677B140F5 is for tests only"
rm "$R/keys/test-only-spare.pub"

CASE="bad files in the keys folder"
cp "$T/test-only-slhdsa.pub" "$R/keys/"
build A= && fail "SLH-DSA key accepted"
echo "$OWN" >"$R/keys/test-only-slhdsa.pub"
build A= && fail "file with one line accepted"

echo "release_keys_test: ok"
