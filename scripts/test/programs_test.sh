#!/bin/sh
# Are the committed programs of this version, and no bench builds? install.sh puts them on the
# Push as they are. They are for Linux, so in a container. Run: make test-scripts
cd "$(dirname "$0")/../.." || exit 1
WANT=$(cat VERSION)
case $WANT in *-bench) echo "FAIL: VERSION is $WANT"; exit 1 ;; esac
for P in push-manager push-catalog; do
    HAS=$("hacks/$P/$P" -version) || { echo "FAIL: $P does not run"; exit 1; }
    [ "$HAS" = "$WANT" ] || { echo "FAIL: $P is $HAS, VERSION is $WANT. Build it again: make -C hacks/$P"; exit 1; }
done
echo "programs_test: ok"
