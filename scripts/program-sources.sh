#!/bin/sh
# program-sources.sh: SHA-256 over all that push-manager's part in Rust is built from: its package, the window program,
# the crates it uses, the helpers in Python and the rack that it has built in, the workspace's Cargo
# files and the build script.
# program-sources.sh program: SHA-256 of the built program, src/rustpart/program.
# program-sources.sh link: both for plugin-link.so, which is built into that part and committed too.
# make -C hacks/push-manager plugin-link writes them into plugin-link.sources beside it.
# make -C hacks/push-manager rust writes the first two into src/rustpart/program.sources, one line each.
# program-sources.sh check: are they still the same? Says so and gives 1 if not. Also after a change
# in the Cargo files for another program: the bytes may be the same then, make rust brings it up to date.
set -eu
cd "$(dirname "$0")/.."
P=hacks/push-manager
# The .py and .xml are built into it, see daemon/src/helpers.rs
FILES="Cargo.toml Cargo.lock scripts/rust-program.sh $P/src/plugins/helper/formats.py
    $P/src/plugins/helper/unpack.py $P/src/plugins/helper/plugin_job.py $P/src/pluginracks/plugin_info.py
    core/livedevice/templates/vst3-instrument.adg.xml"
FOLDERS="crates/push-draw crates/push-midi crates/push-screen crates/push-shm $P/daemon $P/window"
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
sources() {
    for F in $FILES; do [ -f "$F" ] || { echo "$F is missing" >&2; return 1; }; done
    for D in $FOLDERS; do [ -f "$D/Cargo.toml" ] || { echo "$D is missing" >&2; return 1; }; done
    # Order by bytes, on every computer. No files with a dot in front: Mac makes them. No build output
    # shellcheck disable=SC2086
    find $FILES $FOLDERS -type f ! -name '.*' ! -path '*/build/*' ! -path '*/target/*' |
        LC_ALL=C sort | while IFS= read -r F; do sha256 "$F"; done | sha256 | cut -d' ' -f1
}
link() {
    find crates/plugin-link -type f ! -name '.*' ! -path '*/build/*' ! -path '*/target/*' |
        LC_ALL=C sort | while IFS= read -r F; do sha256 "$F"; done | sha256 | cut -d' ' -f1
    sha256 <$P/daemon/src/plugins/plugin-link.so | cut -d' ' -f1
}
program() { sha256 <$P/src/rustpart/program | cut -d' ' -f1; }
case ${1:-} in
'') sources ;;
program) program ;;
link) link ;;
check)
    [ "$(link)" = "$(cat $P/daemon/src/plugins/plugin-link.sources)" ] || {
        echo "WARNING: plugin-link.so is not the one built from the sources of now. Run: make -C $P plugin-link rust" >&2
        exit 1
    }
    S=$(sources)
    [ "$S
$(program)" = "$(cat $P/src/rustpart/program.sources)" ] || {
        echo "WARNING: src/rustpart/program is not the one built from the sources of now. Run: make -C $P rust" >&2
        exit 1
    } ;;
*) sed -n '2,10s/^# *//p' "$0" >&2; exit 2 ;;
esac
