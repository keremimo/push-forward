#!/bin/sh
# program-sources.sh: SHA-256 over all that push-manager is built from: its package, the window program, the
# crates it uses, the web page, the helpers in Python and the rack that it has built in, version, name and
# keys, the workspace's Cargo files and the build script.
# program-sources.sh program: SHA-256 of the built program, hacks/push-manager/push-manager.
# program-sources.sh link: both for plugin-link.so, which is built into that program and committed too.
# make -C hacks/push-manager plugin-link writes them into plugin-link.sources beside it.
# program-sources.sh view: the same for web-view.dll, with make -C hacks/push-manager web-view.
# make -C hacks/push-manager writes the first two into push-manager.sources, one line each.
# program-sources.sh check: are they still the same? Says so and gives 1 if not. Also after a change
# in the Cargo files for another program: the bytes may be the same then, make brings it up to date.
set -eu
cd "$(dirname "$0")/.."
P=hacks/push-manager
# The .py and .xml are built into it, see daemon/src/helpers.rs
FILES="VERSION brand.env $(ls keys/*.pub 2>/dev/null || true) $P/hack.json Cargo.toml Cargo.lock scripts/rust-program.sh $P/src/plugins/helper/formats.py
    $P/src/plugins/helper/unpack.py $P/src/plugins/helper/plugin_job.py $P/src/pluginracks/plugin_info.py
    scripts/VST/templates/vst3-instrument.adg.xml LICENSE THIRD-PARTY.txt
    lib/service.initd.in lib/links-out.sh lib/originals-out.sh releasemeta.json hacks/push-display/service.initd hacks/push-display/known-os hacks/push-display/hack.json hacks/push-catalog/hack.json"
FOLDERS="crates/push-draw crates/push-map crates/push-midi crates/push-rack crates/push-screen crates/push-shm $P/daemon $P/window"
PAGE="$P/src/ui"
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
sources() {
    for F in $FILES; do [ -f "$F" ] || { echo "$F is missing" >&2; return 1; }; done
    for D in $FOLDERS; do [ -f "$D/Cargo.toml" ] || { echo "$D is missing" >&2; return 1; }; done
    # Order by bytes, on every computer. No files with a dot in front: Mac makes them. No build output
    # shellcheck disable=SC2086
    find $FILES $FOLDERS $PAGE -type f ! -name '.*' ! -path '*/build/*' ! -path '*/target/*' |
        LC_ALL=C sort | while IFS= read -r F; do sha256 "$F"; done | sha256 | cut -d' ' -f1
}
both() {
    find "$1" -type f ! -name '.*' ! -path '*/build/*' ! -path '*/target/*' |
        LC_ALL=C sort | while IFS= read -r F; do sha256 "$F"; done | sha256 | cut -d' ' -f1
    sha256 <"$2" | cut -d' ' -f1
}
link() { both crates/plugin-link $P/daemon/src/plugins/plugin-link.so; }
view() { both crates/web-view $P/daemon/src/plugins/window/web-view.dll; }
program() { sha256 <$P/push-manager | cut -d' ' -f1; }
case ${1:-} in
'') sources ;;
program) program ;;
link) link ;;
view) view ;;
check)
    [ "$(link)" = "$(cat $P/daemon/src/plugins/plugin-link.sources)" ] || {
        echo "WARNING: plugin-link.so is not the one built from the sources of now. Run: make -C $P plugin-link build" >&2
        exit 1
    }
    [ "$(view)" = "$(cat $P/daemon/src/plugins/window/web-view.sources)" ] || {
        echo "WARNING: web-view.dll is not the one built from the sources of now. Run: make -C $P web-view build" >&2
        exit 1
    }
    S=$(sources)
    [ "$S
$(program)" = "$(cat $P/push-manager.sources)" ] || {
        echo "WARNING: push-manager is not the one built from the sources of now. Run: make -C $P" >&2
        exit 1
    } ;;
*) sed -n '2,12s/^# *//p' "$0" >&2; exit 2 ;;
esac
