#!/bin/sh
# Are the committed programs of this version, and no bench builds? install.sh puts them on the
# Push as they are. They are for Linux, so in a container. And is push-manager built from the sources of
# now? Run: make test-scripts
cd "$(dirname "$0")/../.." || exit 1
WANT=$(cat VERSION)
case $WANT in *-bench) echo "FAIL: VERSION is $WANT"; exit 1 ;; esac
for P in push-manager push-catalog; do
    HAS=$("hacks/$P/$P" -version) || { echo "FAIL: $P does not run"; exit 1; }
    [ "$HAS" = "$WANT" ] || { echo "FAIL: $P is $HAS, VERSION is $WANT. Build it again: make -C hacks/$P"; exit 1; }
done
# An update keeps two of them on the Push
size() { wc -c <"$1" | tr -d ' '; }
[ "$(size hacks/push-manager/push-manager)" -le 16000000 ] || { echo "FAIL: push-manager is over 16 MB"; exit 1; }
# Does the check see a change of what is built in? On a copy that is in order
COPY=$(mktemp -d)
trap 'rm -rf "$COPY"' EXIT
mkdir -p "$COPY/hacks/push-manager/src/plugins" "$COPY/hacks/push-display" "$COPY/hacks/push-catalog"
cp -R VERSION releasemeta.json LICENSE THIRD-PARTY.txt brand.env keys Cargo.toml Cargo.lock scripts crates core lib "$COPY/"
cp -R hacks/push-manager/daemon hacks/push-manager/window "$COPY/hacks/push-manager/"
cp hacks/push-manager/hack.json hacks/push-manager/push-manager "$COPY/hacks/push-manager/"
cp hacks/push-display/service.initd hacks/push-display/known-os hacks/push-display/hack.json "$COPY/hacks/push-display/"; cp hacks/push-catalog/hack.json "$COPY/hacks/push-catalog/"
for D in plugins/helper pluginracks ui; do cp -R "hacks/push-manager/src/$D" "$COPY/hacks/push-manager/src/$D"; done
SOURCES=$COPY/scripts/program-sources.sh
{ sh "$SOURCES" && sh "$SOURCES" program; } >"$COPY/hacks/push-manager/push-manager.sources"
sh "$SOURCES" check || { echo "FAIL: check says no to a copy that is in order"; exit 1; }
for F in hacks/push-manager/src/plugins/helper/formats.py hacks/push-manager/src/plugins/helper/unpack.py \
    hacks/push-manager/src/plugins/helper/plugin_job.py hacks/push-manager/src/pluginracks/plugin_info.py \
    core/livedevice/templates/vst3-instrument.adg.xml lib/service.initd.in VERSION THIRD-PARTY.txt brand.env hacks/push-manager/src/ui/index.html; do
    cp "$F" "$COPY/was"
    printf ' ' >>"$COPY/$F"
    ! sh "$SOURCES" check 2>/dev/null || { echo "FAIL: nobody sees a change in $F"; exit 1; }
    cp "$COPY/was" "$COPY/$F"
done
sh "$SOURCES" check || { echo "FAIL: check says no after all is back"; exit 1; }
sh scripts/program-sources.sh check || { echo "FAIL: old push-manager"; exit 1; }
echo "programs_test: ok"
