#!/bin/bash
# What community hacks rely on (docs/contract.md), against the finished programs. Needs Docker and Go;
# the first run gets core v0.3.0 and v0.6.0 from Go's module server, as hacks do. About a minute.
# Run: bash scripts/test/contract_test.sh [PUSH_MANAGER [PUSH_CATALOG]]
#   ONLY=TestLive: only tests whose name has it. LIMIT: seconds for all of it, default 120.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
MANAGER=$(realpath "${1:-$ROOT/hacks/push-manager/push-manager}")
CATALOG=$(realpath "${2:-$ROOT/hacks/push-catalog/push-catalog}")
# Same image as hacks/push-display/Makefile
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
HERE=$ROOT/hacks/push-manager/test/contract
fail() { echo "FAIL: $*"; exit 1; }

# --- what does not need a container ---

# Hacks fetch core by this path, and one that wants ours writes one `replace` line: same path
head -n 1 "$ROOT/core/go.mod" | grep -qx 'module github.com/federico-pepe/ableton-push-hack/core' ||
    fail "core/go.mod has another module path: no hack finds it"
grep -q '^replace' "$HERE"/*.mod && fail "the test must use core as hacks do, without replace"
# Each hack with Live devices has a copy of this plugin, and Sets have its number. A wanted change: try
# an old Set on a Push (docs/live-devices.md), then write the new number here
WANT=4c1312b066daedfde5ec1ac16bea1b096b6c4050c7d4388c8ef87a5b46b671ad
GOT=$(openssl dgst -sha256 -r "$ROOT/core/livedevice/vst3/livedevice.so" | cut -d' ' -f1)
[ "$GOT" = "$WANT" ] || fail "livedevice.so is another one: $GOT"

# --- the programs ---

TMP=$(mktemp -d)
BOX=contract-$$
trap 'rm -rf "$TMP"; docker rm -f "$BOX" >/dev/null 2>&1 || true' EXIT
trap 'exit 130' INT TERM
export GOTOOLCHAIN=go$(cat "$ROOT/.go-version")
ARCH=$(docker version --format '{{.Server.Arch}}')
build() { # OUT, more options
    local out=$1
    shift
    (cd "$HERE" && CGO_ENABLED=0 GOOS=linux GOARCH=$ARCH go test -c -trimpath -ldflags "-s -w" "$@" -o "$TMP/$out" .)
}
build core-0.3.0
build core-newest -modfile=new.mod -tags newer
cp "$MANAGER" "$TMP/push-manager"
cp "$CATALOG" "$TMP/push-catalog"
cp -R "$HERE" "$TMP/contract"
cp -R "$ROOT/remote-script" "$ROOT/lib" "$TMP"
cp "$ROOT/brand.env" "$ROOT/releasemeta.json" "$TMP"
for H in push-manager push-catalog push-display; do
    mkdir -p "$TMP/hacks/$H"
    cp "$ROOT/hacks/$H/hack.json" "$TMP/hacks/$H"
done
cat >"$TMP/run" <<'EOF'
set -euo pipefail
. /box/lib/common.sh
mkdir /box/made
for H in push-manager push-catalog; do # as install.sh calls it
    D=/data/push-hack/hacks/$H
    cp "$(generate_initd_script "$H" "$D/$H" "$D/hack.json" "/data/push-hack/logs/$H.log")" "/box/made/$(service_name "$H")"
done
cd /box
for T in core-0.3.0 core-newest; do
    echo "== $T"
    ./$T -test.v ${ONLY:+-test.run "$ONLY"} -test.timeout 100s
done
EOF
BOX_USER=root sh "$ROOT/scripts/box.sh" "$IMAGE" /box "$TMP" . \
    "--name $BOX --network none --memory 4g -e CONTRACT_BOX=1 -e ONLY=${ONLY:-}" timeout "${LIMIT:-120}" bash run ||
    fail "exit $? (124: more than ${LIMIT:-120} s)"
echo "contract_test: ok"
