#!/bin/sh
# program-sources.sh: SHA-256 over the sources of push-manager's part in Rust: its package and the
# crates it uses. make -C hacks/push-manager rust writes it into src/rustpart/program.sources.
# program-sources.sh check: is that still the number? Says so and gives 1 if not. A new version of
# a package in Cargo.lock is not seen here, only by the build in release.yml.
set -eu
cd "$(dirname "$0")/.."
P=hacks/push-manager
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
now() {
    for D in crates/push-draw crates/push-screen crates/push-shm $P/daemon; do
        [ -f $D/Cargo.toml ] || { echo "$D is missing" >&2; return 1; }
    done
    # Order by bytes, on every computer. No files with a dot in front: Mac makes them
    find crates/push-draw crates/push-screen crates/push-shm $P/daemon -type f ! -name '.*' |
        LC_ALL=C sort | while IFS= read -r F; do sha256 "$F"; done | sha256 | cut -d' ' -f1
}
NOW=$(now)
if [ "${1:-}" != check ]; then
    echo "$NOW"
elif [ "$NOW" != "$(cat $P/src/rustpart/program.sources)" ]; then
    echo "WARNING: src/rustpart/program is not built from the sources of now. Run: make -C $P rust" >&2
    exit 1
fi
